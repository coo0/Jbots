use super::{RemoteFileService, RemoteWorkspaceEntry};
use openbitfun_services_core::filesystem::{
    FileSearchOutcome, FileSearchProgressSink, FileSearchResult, FileSearchResultGroup,
    SearchMatchType,
};
use regex::Regex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// One remote filename search routed to an already-resolved workspace.
///
/// Target resolution remains with the caller because a POSIX path alone does
/// not identify a remote workspace when multiple SSH connections expose the
/// same root. This service owns only the reusable remote filesystem traversal.
pub struct RemoteFileNameSearch {
    pub remote_fs: RemoteFileService,
    pub workspace: RemoteWorkspaceEntry,
    pub root_path: String,
    pub pattern: String,
    pub case_sensitive: bool,
    pub use_regex: bool,
    pub whole_word: bool,
    pub include_directories: bool,
    pub limit: usize,
    pub cancel_flag: Option<Arc<AtomicBool>>,
    pub progress_sink: Option<Arc<dyn FileSearchProgressSink>>,
}

fn compile_file_name_search_regex(
    pattern: &str,
    case_sensitive: bool,
    use_regex: bool,
    whole_word: bool,
) -> Result<Regex, String> {
    let mut pattern = if use_regex {
        pattern.to_string()
    } else {
        regex::escape(pattern)
    };

    if whole_word {
        pattern = format!(r"\b(?:{})\b", pattern);
    }

    if !case_sensitive {
        pattern = format!("(?i){}", pattern);
    }

    Regex::new(&pattern).map_err(|error| format!("Invalid search pattern: {}", error))
}

const SKIP_DIRECTORIES: &[&str] = &[
    ".git",
    ".svn",
    ".hg",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".nuxt",
    ".cache",
    ".turbo",
];

fn should_skip_directory(name: &str) -> bool {
    SKIP_DIRECTORIES.contains(&name)
}

fn should_skip_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.rsplit_once('.').map(|(_, ext)| ext),
        Some(
            "png"
                | "jpg"
                | "jpeg"
                | "gif"
                | "webp"
                | "ico"
                | "pdf"
                | "zip"
                | "tar"
                | "gz"
                | "rar"
                | "7z"
                | "exe"
                | "dll"
                | "so"
                | "dylib"
        )
    )
}

fn search_result(path: String, name: String, is_directory: bool) -> FileSearchResult {
    FileSearchResult {
        path,
        name,
        is_directory,
        match_type: SearchMatchType::FileName,
        line_number: None,
        matched_content: None,
        preview_before: None,
        preview_inside: None,
        preview_after: None,
    }
}

/// Avoid one SFTP round trip per directory for interactive filename queries.
/// Only the root and static exclusions go to the shell. The Rust matcher is
/// shared with SFTP, and a failed or unsupported find never returns partial rows.
#[cfg(feature = "remote-ssh-concrete")]
async fn search_name_stream(
    search: &RemoteFileNameSearch,
    matcher: &Regex,
) -> anyhow::Result<FileSearchOutcome> {
    use super::shell::quote_arg;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let id = &search.workspace.connection_id;
    let manager = search.remote_fs.get_manager(id).await?;
    let root = manager.resolve_sftp_path(id, &search.root_path).await?;
    anyhow::ensure!(root.starts_with('/'), "Expected an absolute search root");
    let exclusions = SKIP_DIRECTORIES
        .iter()
        .map(|name| format!("-name {}", quote_arg(name)))
        .collect::<Vec<_>>()
        .join(" -o ");
    let command = format!(
        r#"cd {dir} && exec find . -mindepth 1 -type d \( {exclusions} \) -prune -o \( -type f -o -type d \) -printf '%y%P\0'"#,
        dir = quote_arg(&root)
    );
    let (mut stdin, stdout, mut stderr, _control, completion) = manager
        .open_workspace_stdio(id, &command)
        .await?
        .into_parts();
    stdin.shutdown().await?;
    let read = async {
        let mut reader = BufReader::new(stdout);
        let mut row = Vec::new();
        let mut results = Vec::new();
        loop {
            if search
                .cancel_flag
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Relaxed))
            {
                return Ok(FileSearchOutcome {
                    results,
                    truncated: false,
                });
            }
            row.clear();
            let n = (&mut reader)
                .take(64 * 1024)
                .read_until(0, &mut row)
                .await?;
            if n == 0 {
                break;
            }
            anyhow::ensure!(row.pop() == Some(0), "Truncated find record");
            let (directory, relative) = parse_name_record(&row)?;
            let name = relative.rsplit('/').next().unwrap_or_default();
            let skip = if directory {
                !search.include_directories
            } else {
                should_skip_file(name)
            };
            if skip || !matcher.is_match(name) {
                continue;
            }
            let path = format!("{}/{relative}", root.trim_end_matches('/'));
            results.push(search_result(path, name.to_owned(), directory));
            if results.len() >= search.limit {
                return Ok(FileSearchOutcome {
                    results,
                    truncated: true,
                });
            }
        }
        anyhow::ensure!(
            completion.wait().await.exit_code == Some(0),
            "Remote find failed"
        );
        Ok::<_, anyhow::Error>(FileSearchOutcome {
            results,
            truncated: false,
        })
    };
    // Drain diagnostics concurrently. The transport lease shuts the command
    // down on cancellation, an early limit, or a malformed record.
    tokio::pin!(read);
    let mut diagnostics = tokio::io::sink();
    tokio::select! {
        result = &mut read => result,
        _ = tokio::io::copy(&mut stderr, &mut diagnostics) => read.await,
    }
}

#[cfg(feature = "remote-ssh-concrete")]
fn parse_name_record(row: &[u8]) -> anyhow::Result<(bool, &str)> {
    let (kind, path) = row
        .split_first()
        .ok_or_else(|| anyhow::anyhow!("Empty find record"))?;
    let path = std::str::from_utf8(path)?;
    anyhow::ensure!(
        matches!(*kind, b'f' | b'd') && path.split('/').all(|p| !matches!(p, "" | "." | "..")),
        "Invalid find record"
    );
    Ok((*kind == b'd', path))
}

/// Searches a remote workspace through its file provider and reports matches
/// as soon as they are discovered. The progress contract is important for
/// high-latency workspaces: callers must not wait for the entire recursive walk
/// before showing an early match.
pub async fn search_remote_file_names(
    search: RemoteFileNameSearch,
) -> Result<FileSearchOutcome, String> {
    if search.progress_sink.is_some() {
        return search_names(search).await;
    }
    // Interactive callers get a single answer. Bound the entire query, including
    // the SFTP fallback on servers without find, and drop any stalled channel.
    tokio::time::timeout(std::time::Duration::from_secs(30), search_names(search))
        .await
        .map_err(|_| "FILE_SEARCH_TIMEOUT: remote filename search timed out".to_owned())?
}

async fn search_names(search: RemoteFileNameSearch) -> Result<FileSearchOutcome, String> {
    let matcher = compile_file_name_search_regex(
        &search.pattern,
        search.case_sensitive,
        search.use_regex,
        search.whole_word,
    )?;
    #[cfg(feature = "remote-ssh-concrete")]
    if search.progress_sink.is_none() {
        if let Ok(outcome) = search_name_stream(&search, &matcher).await {
            return Ok(outcome);
        }
        // SFTP-only accounts and hosts without GNU find retain provider traversal.
    }
    let RemoteFileNameSearch {
        remote_fs,
        workspace,
        root_path,
        include_directories,
        limit,
        cancel_flag,
        progress_sink,
        ..
    } = search;
    let mut stack = vec![root_path];
    let mut results = Vec::new();
    let mut truncated = false;

    while let Some(directory) = stack.pop() {
        if cancel_flag
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
        {
            break;
        }

        let mut entries = match remote_fs
            .read_dir(&workspace.connection_id, &directory)
            .await
        {
            Ok(entries) => entries,
            Err(error) => {
                if let Some(sink) = progress_sink.as_ref() {
                    sink.flush();
                }
                return Err(format!("Failed to read remote directory: {}", error));
            }
        };
        entries.sort_by(|a, b| match (a.is_dir, b.is_dir) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            _ => a.name.cmp(&b.name),
        });

        for child in entries {
            if cancel_flag
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Relaxed))
            {
                break;
            }

            if child.is_dir {
                if should_skip_directory(&child.name) {
                    continue;
                }

                if include_directories && matcher.is_match(&child.name) {
                    let result =
                        search_result(child.path.clone(), child.name.clone(), child.is_dir);
                    if let Some(sink) = progress_sink.as_ref() {
                        sink.report(FileSearchResultGroup {
                            path: result.path.clone(),
                            name: result.name.clone(),
                            is_directory: result.is_directory,
                            file_name_match: Some(result.clone()),
                            content_matches: Vec::new(),
                        });
                    }
                    results.push(result);
                    if results.len() >= limit {
                        truncated = true;
                        break;
                    }
                }

                stack.push(child.path);
                continue;
            }

            if !child.is_file || should_skip_file(&child.name) {
                continue;
            }

            if matcher.is_match(&child.name) {
                let result = search_result(child.path.clone(), child.name.clone(), child.is_dir);
                if let Some(sink) = progress_sink.as_ref() {
                    sink.report(FileSearchResultGroup {
                        path: result.path.clone(),
                        name: result.name.clone(),
                        is_directory: result.is_directory,
                        file_name_match: Some(result.clone()),
                        content_matches: Vec::new(),
                    });
                }
                results.push(result);
                if results.len() >= limit {
                    truncated = true;
                    break;
                }
            }
        }

        if truncated {
            break;
        }
    }

    if let Some(sink) = progress_sink.as_ref() {
        sink.flush();
    }

    Ok(FileSearchOutcome { results, truncated })
}

#[cfg(test)]
mod tests {
    use super::{compile_file_name_search_regex, should_skip_directory, should_skip_file};

    #[cfg(feature = "remote-ssh-concrete")]
    #[test]
    fn search_records_preserve_newlines_and_refuse_unscoped_paths() {
        assert_eq!(
            super::parse_name_record(b"fdir/a\nb.txt").unwrap(),
            (false, "dir/a\nb.txt")
        );
        assert_eq!(super::parse_name_record(b"ddir").unwrap(), (true, "dir"));
        for invalid in ["f../file", "fdir/../../file", "f/etc/file", "d", "xfoo"] {
            assert!(super::parse_name_record(invalid.as_bytes()).is_err());
        }
    }

    #[test]
    fn literal_search_matches_unicode_directory_names() {
        let matcher = compile_file_name_search_regex("手写", false, false, false)
            .expect("compile literal matcher");
        assert!(matcher.is_match("手写笔画标注项目"));
        assert!(!matcher.is_match("框球项目"));
    }

    #[test]
    fn traversal_filters_keep_existing_search_contract() {
        assert!(should_skip_directory("node_modules"));
        assert!(should_skip_directory(".git"));
        assert!(!should_skip_directory("src"));
        assert!(should_skip_file("archive.zip"));
        assert!(!should_skip_file("README.md"));
    }
}
