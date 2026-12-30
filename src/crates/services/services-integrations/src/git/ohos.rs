//! Read-only repository operations for a Stage host without a Git executable.
//! Use the same repository ownership checks as status. Keep mutations, hooks
//! and transport on Git itself.
use super::*;
use git2::{Delta, DiffFindOptions, DiffFormat, DiffOptions, DiffStatsFormat, Repository};
use std::path::Path;
use tokio::task;

pub(super) fn needs_embedded_git() -> bool {
    use std::os::unix::fs::PermissionsExt;
    let path = openbitfun_services_core::process_manager::platform_path_env().unwrap_or_default();
    !std::env::split_paths(&path).any(|dir| {
        dir.join("git")
            .metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

pub(super) async fn file(path: &Path, spec: String) -> Result<String, GitError> {
    let path = path.to_owned();
    task::spawn_blocking(move || {
        let repo = discover_repository(&path)?;
        let object = repo.revparse_single(&spec)?;
        let blob = object.peel_to_blob()?;
        Ok(String::from_utf8_lossy(blob.content()).into_owned())
    })
    .await
    .map_err(|e| GitError::CommandFailed(e.to_string()))?
}

pub(super) async fn diff<T: Send + 'static>(
    root: &Path,
    params: GitDiffParams,
    render: fn(&git2::Diff<'_>, &GitDiffParams) -> Result<T, GitError>,
) -> Result<T, GitError> {
    let root = root.to_owned();
    let review = params.review_safe.unwrap_or(false);
    let work = task::spawn_blocking(move || {
        let repo = discover_repository(&root)?;
        let mut options = DiffOptions::new();
        options.disable_pathspec_match(review);
        if let Some(files) = &params.files {
            let prefix = root
                .strip_prefix(repo.workdir().unwrap_or(&root))
                .unwrap_or(Path::new(""));
            for file in files {
                if file.contains('\0') || file.is_empty() {
                    return Err(GitError::InvalidPath(file.clone()));
                }
                options.pathspec(prefix.join(file));
            }
        }
        let mut diff = match (
            params.source.as_deref(),
            params.target.as_deref(),
            params.staged.unwrap_or(false),
        ) {
            (Some(from), Some(to), false) => {
                let base = tree(&repo, from)?;
                let head = tree(&repo, to)?;
                repo.diff_tree_to_tree(Some(&base), Some(&head), Some(&mut options))?
            }
            (Some(_), Some(_), true) => {
                return Err(GitError::CommandFailed(
                    "Cannot compare two commits with --cached".into(),
                ))
            }
            (source, _, true) => {
                let base = match source {
                    Some(rev) => Some(tree(&repo, rev)?),
                    None => match repo.head() {
                        Ok(head) => Some(head.peel_to_tree()?),
                        Err(e) if e.code() == git2::ErrorCode::UnbornBranch => None,
                        Err(e) => return Err(e.into()),
                    },
                };
                repo.diff_tree_to_index(base.as_ref(), None, Some(&mut options))?
            }
            (Some(from), _, false) => {
                let base = tree(&repo, from)?;
                repo.diff_tree_to_workdir_with_index(Some(&base), Some(&mut options))?
            }
            (None, _, false) => repo.diff_index_to_workdir(None, Some(&mut options))?,
        };
        if review {
            diff.find_similar(Some(DiffFindOptions::new().renames(true)))?;
        } else {
            diff.find_similar(None)?;
        }
        render(&diff, &params)
    });
    let result = if review {
        tokio::time::timeout(utils::REVIEW_GIT_TIMEOUT, work)
            .await
            .map_err(|_| GitError::CommandFailed("Git inspection timed out".into()))?
    } else {
        work.await
    };
    result.map_err(|e| GitError::CommandFailed(e.to_string()))?
}

fn tree<'a>(repo: &'a Repository, rev: &str) -> Result<git2::Tree<'a>, GitError> {
    Ok(repo.revparse_single(rev)?.peel_to_tree()?)
}

pub(super) fn patch(diff: &git2::Diff<'_>, params: &GitDiffParams) -> Result<String, GitError> {
    let limit = if params.review_safe.unwrap_or(false) {
        utils::REVIEW_GIT_OUTPUT_LIMIT
    } else {
        usize::MAX
    };
    if params.stat.unwrap_or(false) {
        let buf = diff.stats()?.to_buf(DiffStatsFormat::FULL, 0)?;
        if buf.len() > limit {
            return Err(GitError::CommandFailed(
                "Git inspection output exceeded limit".into(),
            ));
        }
        return Ok(String::from_utf8_lossy(&buf).into_owned());
    }
    let mut out = Vec::new();
    let mut overflow = false;
    let printed = diff.print(DiffFormat::Patch, |_, _, line| {
        let prefix = matches!(line.origin(), ' ' | '+' | '-');
        if line.content().len() + usize::from(prefix) > limit - out.len() {
            overflow = true;
            return false;
        }
        if prefix {
            out.push(line.origin() as u8);
        }
        out.extend_from_slice(line.content());
        true
    });
    if overflow {
        return Err(GitError::CommandFailed(
            "Git inspection output exceeded limit".into(),
        ));
    }
    printed?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

pub(super) fn changed(
    diff: &git2::Diff<'_>,
    params: &GitDiffParams,
) -> Result<Vec<GitChangedFile>, GitError> {
    let mut bytes = 0;
    diff.deltas()
        .map(|delta| {
            let status = match delta.status() {
                Delta::Added => GitChangedFileStatus::Added,
                Delta::Modified => GitChangedFileStatus::Modified,
                Delta::Deleted => GitChangedFileStatus::Deleted,
                Delta::Renamed => GitChangedFileStatus::Renamed,
                Delta::Copied => GitChangedFileStatus::Copied,
                _ => GitChangedFileStatus::Unknown,
            };
            let rename = matches!(
                status,
                GitChangedFileStatus::Renamed | GitChangedFileStatus::Copied
            );
            let file = if delta.status() == Delta::Deleted {
                delta.old_file()
            } else {
                delta.new_file()
            };
            let path = file
                .path()
                .ok_or_else(|| GitError::ParseError("Missing diff path".into()))?
                .to_string_lossy()
                .into_owned();
            let old_path = if rename {
                delta
                    .old_file()
                    .path()
                    .map(|p| p.to_string_lossy().into_owned())
            } else {
                None
            };
            bytes += path.len() + 3 + old_path.as_ref().map_or(0, |old| old.len() + 4);
            if params.review_safe.unwrap_or(false) && bytes > utils::REVIEW_GIT_OUTPUT_LIMIT {
                return Err(GitError::CommandFailed(
                    "Git inspection output exceeded limit".into(),
                ));
            }
            Ok(GitChangedFile {
                path,
                old_path,
                status,
            })
        })
        .collect()
}
