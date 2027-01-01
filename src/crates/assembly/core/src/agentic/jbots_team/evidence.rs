//! Team review reads immutable objects, never paths in the checkout or the member's live tree.
use super::super::{TaskKind, TaskState, TeamError, TeamResult, TeamView};
use super::{adapter, git, source_digest, NativeGit};
use crate::service::git::GitService;
use openbitfun_services_integrations::git::execute_git_readonly_command;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
#[path = "evidence/tests.rs"]
mod tests;

// A candidate is the common base overlaid with each immutable, disjoint delta.
// Do not check out files, allocate refs, run hooks, or advance an index for review.
struct CandidateView<'a> {
    base: &'a str,
    files: BTreeMap<&'a str, &'a git::Change>,
    digest: String,
}

fn candidate(sources: &[git::Delivery]) -> TeamResult<CandidateView<'_>> {
    let first = sources
        .first()
        .ok_or(TeamError::Invalid("empty candidate"))?;
    let plan = &first.tree.plan;
    let mut files = BTreeMap::new();
    let mut names = std::collections::BTreeSet::new();
    let mut digest = Sha256::new();
    for source in sources {
        let current = &source.tree.plan;
        if current.base != plan.base
            || current.branch != plan.branch
            || current.repository != plan.repository
            || current.team_id != plan.team_id
        {
            return Err(TeamError::Conflict("team candidate baseline changed"));
        }
        if source.changes.is_empty() || !oid(&source.source_commit) || !oid(&plan.base) {
            return Err(TeamError::Invalid("invalid sealed Git snapshot"));
        }
        digest.update(source_digest(source)?.as_bytes());
        for change in &source.changes {
            let name = change.path.to_lowercase();
            if !names.insert(name) {
                return Err(TeamError::Conflict("overlapping candidate files"));
            }
            files.insert(change.path.as_str(), change);
        }
    }
    for name in &names {
        if name
            .match_indices('/')
            .any(|(i, _)| names.contains(&name[..i]))
        {
            return Err(TeamError::Conflict("candidate file/directory conflict"));
        }
    }
    Ok(CandidateView {
        base: &plan.base,
        files,
        digest: format!("{:x}", digest.finalize()),
    })
}

fn oid(value: &str) -> bool {
    value.len() == 40
        && value.bytes().all(|b| b.is_ascii_hexdigit())
        && value.bytes().any(|b| b != b'0')
}

fn page(text: &str, offset: usize) -> TeamResult<(&str, Option<usize>)> {
    if !text.is_char_boundary(offset) || (offset > 0 && offset == text.len()) {
        return Err(TeamError::Invalid("invalid evidence offset"));
    }
    let mut end = offset.saturating_add(16 * 1024).min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    Ok((&text[offset..end], (end < text.len()).then_some(end)))
}

impl NativeGit {
    /// Caller must resolve an authorized team projection. For members pass only
    /// their explicit, reviewed dependency IDs, never all the team's tasks.
    /// `path=None` pages through the combined diff; `Some` reads only that
    /// changed file. Null nextOffset means the last page was delivered.
    pub(crate) async fn inspect_evidence(
        &self,
        view: &TeamView,
        targets: &[(String, u64)],
        path: Option<&str>,
        offset: usize,
    ) -> TeamResult<Value> {
        if view.dissolved || targets.is_empty() || targets.len() > view.tasks.len() {
            return Err(TeamError::Invalid("invalid evidence selection"));
        }
        let _guard = self.serial.lock().await;
        let project = self.project(&view.project)?;
        let repo = GitService::resolve_worktree_repository(&project.checkout)
            .await
            .map_err(adapter)?;
        if repo.query_path != project.checkout || repo.common_git_dir != project.common_git_dir {
            return Err(TeamError::Denied("team repository identity changed"));
        }
        let sources = self.read(|journal| {
            let mut selected = Vec::with_capacity(targets.len());
            for (id, version) in targets {
                let key = format!("{}:{id}", view.id);
                let task = view.tasks.get(id).ok_or(TeamError::NotFound("team task"))?;
                let current = task
                    .deliveries
                    .last()
                    .filter(|d| {
                        d.version == *version
                            && d.attempt == task.attempt
                            && d.feedback.is_none()
                            && (task.state == TaskState::TechnicalReview
                                || d.review.as_ref().is_some_and(|review| review.passed))
                            && matches!(
                                task.state,
                                TaskState::TechnicalReview
                                    | TaskState::AwaitingUser
                                    | TaskState::Integrating
                                    | TaskState::Cleaning
                                    | TaskState::Completed
                            )
                    })
                    .ok_or(TeamError::Conflict("delivery is no longer current"))?;
                let owner = journal
                    .tasks
                    .get(&key)
                    .ok_or(TeamError::NotFound("sealed task"))?;
                let sealed = owner
                    .deliveries
                    .get(version)
                    .ok_or(TeamError::NotFound("sealed version"))?;
                if task.id != *id
                    || task.spec.kind != TaskKind::Code
                    || owner.project != view.project
                    || owner.plan.team_id != view.id
                    || owner.plan.task_id != *id
                    || owner.plan.repository.checkout != project.checkout
                    || owner.plan.repository.common_git_dir != project.common_git_dir
                    || owner.plan.repository.owner_runtime != view.project.owner_runtime_id
                    || owner.source.as_ref() != Some(&sealed.tree)
                    || owner.plan != sealed.tree.plan
                    || task.worktree.as_ref() != Some(&super::tree_ref(&sealed.tree)?)
                    || sealed.attempt != current.attempt
                    || sealed.version != *version
                    || current.evidence.source_digest.as_deref()
                        != Some(source_digest(sealed)?.as_str())
                    || current.evidence.change_ref.as_deref()
                        != Some(format!("team-git:{key}:{version}").as_str())
                    || sealed
                        .changes
                        .iter()
                        .any(|c| !task.spec.scope.contains(&c.path))
                {
                    return Err(TeamError::Denied("delivery and sealed Git manifest differ"));
                }
                selected.push(sealed.clone());
            }
            Ok(selected)
        })?;
        drop(_guard);
        let overlay = candidate(&sources)?;
        let root = project
            .checkout
            .to_str()
            .ok_or(TeamError::Invalid("checkout encoding"))?;
        let content = if let Some(name) = path {
            let file = overlay
                .files
                .get(name)
                .ok_or(TeamError::Denied("file outside sealed delivery"))?;
            if !oid(&file.after_oid) {
                return Err(TeamError::NotFound("file deleted in candidate"));
            }
            read(root, &["cat-file", "blob", &file.after_oid]).await?
        } else {
            let mut diff = String::new();
            for source in &sources {
                let mut args = vec![
                    "diff-tree",
                    "--no-commit-id",
                    "-r",
                    "-p",
                    "--no-color",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-renames",
                    overlay.base,
                    &source.source_commit,
                    "--",
                ];
                args.extend(source.changes.iter().map(|c| c.path.as_str()));
                let patch = read(root, &args).await?;
                if patch.is_empty() || patch.lines().any(|line| line.starts_with("Binary files ")) {
                    return Err(TeamError::Unavailable(
                        "empty or binary delivery needs manual inspection",
                    ));
                }
                if diff.len() + patch.len() > 4 * 1024 * 1024 {
                    return Err(TeamError::Unavailable(
                        "combined review too large; inspect deliveries separately",
                    ));
                }
                diff.push_str(&patch);
            }
            diff
        };
        let (text, next_offset) = page(&content, offset)?;
        let inputs: Vec<_> = sources
            .iter()
            .map(|s| {
                json!({
                    "taskId": s.tree.plan.task_id, "version": s.version, "commit": s.source_commit,
                    "sourceDigest": view.tasks[&s.tree.plan.task_id].deliveries.last().and_then(|d| d.evidence.source_digest.as_ref())
                })
            })
            .collect();
        Ok(json!({
            "baseline": overlay.base, "candidateDigest": overlay.digest, "inputs": inputs,
            "files": overlay.files.keys().collect::<Vec<_>>(), "path": path,
            "kind": if path.is_some() {"file"} else {"diff"}, "content": text,
            "offset": offset, "nextOffset": next_offset, "totalBytes": content.len(),
            "verification": "sealed_static_only", "runtimeTestsRun": false
        }))
    }
}

async fn read(root: &str, args: &[&str]) -> TeamResult<String> {
    if [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
    ]
    .iter()
    .any(|k| std::env::var_os(k).is_some())
    {
        return Err(TeamError::Denied(
            "Git environment overrides team repository",
        ));
    }
    let mut fixed = vec![
        "--no-replace-objects",
        "--literal-pathspecs",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "protocol.allow=never",
    ];
    fixed.extend_from_slice(args);
    let text = execute_git_readonly_command(root, &fixed)
        .await
        .map_err(|_| TeamError::Unavailable("cannot read sealed Git objects"))?;
    if text.contains(['\0', '\u{fffd}']) {
        return Err(TeamError::Unavailable("binary or non-UTF8 evidence"));
    }
    Ok(text)
}
