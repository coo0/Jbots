//! Workspace path resolution for agent tools.
//!
//! When OpenBitFun runs on Windows but the open workspace is a **remote SSH** (POSIX) tree,
//! `std::path::Path` treats paths like `/home/user/proj` as non-absolute and joins them
//! incorrectly. Remote sessions must use POSIX path semantics for tool arguments.

use crate::util::errors::{OpenBitFunError, OpenBitFunResult};
pub use openbitfun_agent_tools::{
    build_openbitfun_current_session_uri, is_openbitfun_current_session_uri,
    is_openbitfun_runtime_uri, is_openbitfun_tool_uri, ParsedOpenBitFunCurrentSessionUri,
    ParsedOpenBitFunRuntimeUri, OPENBITFUN_CURRENT_SESSION_URI_PREFIX,
    OPENBITFUN_RUNTIME_URI_PREFIX,
};
use std::path::Path;

pub fn normalize_path(path: &str) -> String {
    openbitfun_agent_tools::normalize_host_path(path)
}

pub fn resolve_path_with_workspace(
    path: &str,
    workspace_root: Option<&Path>,
) -> OpenBitFunResult<String> {
    openbitfun_agent_tools::resolve_host_path_with_workspace(path, workspace_root)
        .map_err(|error| OpenBitFunError::tool(error.to_string()))
}

pub fn resolve_path(path: &str) -> OpenBitFunResult<String> {
    openbitfun_agent_tools::resolve_host_path(path)
        .map_err(|error| OpenBitFunError::tool(error.to_string()))
}

pub fn normalize_runtime_relative_path(path: &str) -> OpenBitFunResult<String> {
    openbitfun_agent_tools::normalize_runtime_relative_path(path)
        .map_err(|error| OpenBitFunError::tool(error.to_string()))
}

pub fn parse_openbitfun_runtime_uri(path: &str) -> OpenBitFunResult<ParsedOpenBitFunRuntimeUri> {
    openbitfun_agent_tools::parse_openbitfun_runtime_uri(path)
        .map_err(|error| OpenBitFunError::tool(error.to_string()))
}

pub fn build_openbitfun_runtime_uri(
    workspace_scope: &str,
    relative_path: &str,
) -> OpenBitFunResult<String> {
    openbitfun_agent_tools::build_openbitfun_runtime_uri(workspace_scope, relative_path)
        .map_err(|error| OpenBitFunError::tool(error.to_string()))
}

/// POSIX absolute: after normalizing backslashes, path starts with `/`.
pub fn posix_style_path_is_absolute(path: &str) -> bool {
    openbitfun_agent_tools::posix_style_path_is_absolute(path)
}

/// Resolve a path using POSIX rules (for remote SSH workspaces).
pub fn posix_resolve_path_with_workspace(
    path: &str,
    workspace_root: Option<&str>,
) -> OpenBitFunResult<String> {
    openbitfun_agent_tools::posix_resolve_path_with_workspace(path, workspace_root)
        .map_err(|error| OpenBitFunError::tool(error.to_string()))
}

/// Unified resolver: POSIX semantics when the workspace is remote SSH; otherwise host `Path`.
pub fn resolve_workspace_tool_path(
    path: &str,
    workspace_root: Option<&str>,
    workspace_is_remote: bool,
) -> OpenBitFunResult<String> {
    openbitfun_agent_tools::resolve_workspace_tool_path(path, workspace_root, workspace_is_remote)
        .map_err(|error| OpenBitFunError::tool(error.to_string()))
}

/// Filesystem capability for a single Team attempt. Never pass the ordinary
/// local filesystem to Team tools. The descriptor backend is available only
/// on Linux x86-64, whose O_PATH/O_NOFOLLOW ABI is used below.
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
pub(crate) struct TeamWorkspace;

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(crate) use team_workspace::TeamWorkspace;

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod team_workspace {
    use anyhow::{ensure, Context, Result};
    use openbitfun_runtime_ports::{
        WorkspaceDirEntry, WorkspaceFileSystem, WorkspaceMetadata, WorkspacePathKind, WorkspaceReader,
    };
    use std::{
        fs::{self, File, OpenOptions},
        io::{ErrorKind, Write},
        os::{
            fd::AsRawFd,
            unix::fs::{MetadataExt, OpenOptionsExt},
        },
        path::{Component, Path, PathBuf},
    };
    use tokio::io::AsyncReadExt;

    pub(crate) struct TeamWorkspace {
        pub root: PathBuf,
        root_dir: File,
        write_scope: Vec<PathBuf>,
    }

    impl TeamWorkspace {
        pub(crate) fn open(root: PathBuf, write_scope: Vec<PathBuf>) -> Result<Self> {
            ensure!(
                root.is_absolute() && root.to_str().is_some(),
                "Team root must be an absolute UTF-8 path"
            );
            for path in &write_scope {
                Self::check_relative(path)?;
            }
            // Anchor every component, including the root itself. Opening the
            // final component without following links is not sufficient.
            let mut root_dir = Self::pin(Path::new("/"))?;
            for component in root.components().skip(1) {
                let Component::Normal(name) = component else {
                    anyhow::bail!("Invalid Team root")
                };
                root_dir = Self::pin(&Self::fd_path(&root_dir).join(name))?;
                ensure!(
                    root_dir.metadata()?.is_dir(),
                    "Team root traverses a non-directory"
                );
            }
            ensure!(
                Self::fd_path(&root_dir).is_dir(),
                "Team descriptor filesystem is unavailable"
            );
            Ok(Self {
                root,
                root_dir,
                write_scope,
            })
        }

        fn fd_path(file: &File) -> PathBuf {
            Path::new("/proc/self/fd").join(file.as_raw_fd().to_string())
        }

        fn pin(path: &Path) -> std::io::Result<File> {
            const O_PATH: i32 = 0o10000000;
            const O_NOFOLLOW: i32 = 0o400000;
            OpenOptions::new()
                .read(true)
                .custom_flags(O_PATH | O_NOFOLLOW)
                .open(path)
        }

        fn check_relative(path: &Path) -> Result<()> {
            ensure!(path.file_name().is_some(), "A Team file path is required");
            ensure!(
                !path.starts_with("artifacts/visualizations"),
                "Team files cannot target session artifacts"
            );
            ensure!(path.components().all(|part| matches!(part, Component::Normal(name)
                if !name.eq_ignore_ascii_case(".git") && !name.eq_ignore_ascii_case(".openbitfun"))),
                "Team paths cannot traverse parents, Git metadata, or runtime directories");
            Ok(())
        }

        fn relative<'a>(&self, path: &'a str, write: bool) -> Result<&'a Path> {
            ensure!(
                !path.contains(['\\', ':']),
                "Team paths must use local filesystem syntax"
            );
            let path = Path::new(path);
            let relative = if path.is_absolute() {
                path.strip_prefix(&self.root)
                    .context("Path lies outside the Team workspace")?
            } else {
                path
            };
            Self::check_relative(relative)?;
            ensure!(
                !write
                    || self
                        .write_scope
                        .iter()
                        .any(|scope| relative.starts_with(scope)),
                "Writing outside the Team task scope is forbidden"
            );
            Ok(relative)
        }

        pub(crate) fn absolute_path(&self, path: &str, write: bool) -> Result<String> {
            Ok(self
                .root
                .join(self.relative(path, write)?)
                .to_str()
                .context("Invalid Team path")?
                .to_owned())
        }

        fn parent(&self, relative: &Path) -> Result<(File, PathBuf)> {
            let (name, parents) = relative
                .file_name()
                .zip(relative.parent())
                .context("Missing Team file name")?;
            let mut directory = self.root_dir.try_clone()?;
            for component in parents.components() {
                directory = Self::pin(&Self::fd_path(&directory).join(component.as_os_str()))?;
                let info = directory.metadata()?;
                ensure!(
                    info.is_dir() && info.dev() == self.root_dir.metadata()?.dev(),
                    "Team path crosses a link or filesystem boundary"
                );
            }
            Ok((directory, PathBuf::from(name)))
        }

        pub(crate) fn search_path(&self, path: &str) -> Result<String> {
            if Path::new(path) == Path::new(".") || Path::new(path) == self.root {
                return Ok(self.root.to_string_lossy().into_owned());
            }
            self.absolute_path(path, false)
        }

        fn entry(&self, path: &str) -> Result<Option<File>> {
            if Path::new(path) == Path::new(".") || Path::new(path) == self.root {
                return Ok(Some(self.root_dir.try_clone()?));
            }
            let (dir, name) = self.parent(self.relative(path, false)?)?;
            self.pin_checked(&Self::fd_path(&dir).join(name), true)
        }

        fn regular(&self, path: &Path) -> Result<Option<File>> {
            self.pin_checked(path, false)
        }

        fn pin_checked(&self, path: &Path, allow_dir: bool) -> Result<Option<File>> {
            let file = match Self::pin(path) {
                Ok(file) => file,
                Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error.into()),
            };
            let info = file.metadata()?;
            ensure!(
                ((allow_dir && info.is_dir()) || (info.is_file() && info.nlink() == 1))
                    && info.dev() == self.root_dir.metadata()?.dev(),
                "Team file must be a regular file without symbolic or hard links"
            );
            Ok(Some(file))
        }
    }

    #[async_trait::async_trait]
    impl openbitfun_runtime_ports::WorkspaceShell for TeamWorkspace {
        async fn exec_with_options(
            &self,
            _command: &str,
            _options: openbitfun_runtime_ports::WorkspaceCommandOptions,
        ) -> Result<openbitfun_runtime_ports::WorkspaceCommandResult> {
            anyhow::bail!("Team turns cannot run shell commands")
        }
    }

    #[async_trait::async_trait]
    impl WorkspaceFileSystem for TeamWorkspace {
        async fn open_read(&self, path: &str) -> Result<WorkspaceReader> {
            let (dir, name) = self.parent(self.relative(path, false)?)?;
            let pinned = self
                .regular(&Self::fd_path(&dir).join(name))?
                .context("Team file not found")?;
            Ok(Box::new(tokio::fs::File::from_std(File::open(
                Self::fd_path(&pinned),
            )?)))
        }

        async fn metadata(
            &self,
            path: &str,
            _follow_symlinks: bool,
        ) -> Result<Option<WorkspaceMetadata>> {
            self.entry(path)?
                .map(|file| {
                    let info = file.metadata()?;
                    Ok(WorkspaceMetadata {
                        kind: if info.is_dir() { WorkspacePathKind::Directory } else { WorkspacePathKind::File },
                        size: Some(info.len()),
                        modified: info.modified().ok(),
                        permissions: Some(info.mode()),
                    })
                })
                .transpose()
        }

        async fn read_file(&self, path: &str) -> Result<Vec<u8>> {
            self.read_file_bounded(path, 8 * 1024 * 1024)
                .await?
                .context("Team file exceeds the read limit")
        }

        async fn read_file_bounded(&self, path: &str, max_bytes: usize) -> Result<Option<Vec<u8>>> {
            let mut bytes = Vec::new();
            self.open_read(path)
                .await?
                .take(max_bytes.saturating_add(1) as u64)
                .read_to_end(&mut bytes)
                .await?;
            Ok((bytes.len() <= max_bytes).then_some(bytes))
        }

        async fn read_file_text(&self, path: &str) -> Result<String> {
            Ok(String::from_utf8(self.read_file(path).await?)?)
        }

        async fn write_file(&self, path: &str, contents: &[u8]) -> Result<()> {
            let (dir, name) = self.parent(self.relative(path, true)?)?;
            let dir_path = Self::fd_path(&dir);
            let target = dir_path.join(name);
            let former = self.regular(&target)?;
            let stage = dir_path.join(format!(".jbots-write-{}", uuid::Uuid::new_v4()));
            // No awaited I/O once a write begins, so cancellation can't leave
            // a detached write behind the scheduler's settlement fence.
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&stage)?;
            let result = (|| -> Result<()> {
                if let Some(previous) = former {
                    file.set_permissions(previous.metadata()?.permissions())?;
                }
                file.write_all(contents)?;
                fs::rename(&stage, &target)?;
                Ok(())
            })();
            if result.is_err() {
                let _ = fs::remove_file(&stage);
            }
            result
        }

        async fn exists(&self, path: &str) -> Result<bool> {
            Ok(self.entry(path)?.is_some())
        }
        async fn is_file(&self, path: &str) -> Result<bool> {
            Ok(self.path_kind_no_follow(path).await? == Some(WorkspacePathKind::File))
        }
        async fn is_dir(&self, path: &str) -> Result<bool> {
            Ok(self.path_kind_no_follow(path).await? == Some(WorkspacePathKind::Directory))
        }
        async fn path_kind_no_follow(&self, path: &str) -> Result<Option<WorkspacePathKind>> {
            Ok(self.metadata(path, false).await?.map(|info| info.kind))
        }
        async fn read_dir(&self, path: &str) -> Result<Vec<WorkspaceDirEntry>> {
            self.read_dir_bounded(path, usize::MAX).await
        }
        async fn read_dir_bounded(&self, path: &str, limit: usize) -> Result<Vec<WorkspaceDirEntry>> {
            let base = PathBuf::from(self.search_path(path)?);
            let directory = self.entry(path)?.context("Team directory not found")?;
            ensure!(directory.metadata()?.is_dir(), "Expected a Team directory");
            let pinned = Self::fd_path(&directory);
            let mut entries = Vec::new();
            for (index, child) in fs::read_dir(&pinned)?.enumerate() {
                if entries.len() == limit {
                    break;
                }
                if index % 128 == 127 {
                    tokio::task::yield_now().await;
                }
                let Ok(name) = child?.file_name().into_string() else { continue };
                let path = base.join(&name).to_string_lossy().into_owned();
                if self.relative(&path, false).is_err() {
                    continue;
                }
                // Never follow a directory entry, even if replaced during enumeration.
                let Ok(Some(file)) = self.pin_checked(&pinned.join(&name), true) else { continue };
                let info = file.metadata()?;
                entries.push(WorkspaceDirEntry {
                    name,
                    path,
                    is_dir: info.is_dir(),
                    is_symlink: false,
                    modified: info.modified().ok(),
                });
            }
            Ok(entries)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::fs::symlink;

        #[tokio::test]
        async fn team_workspace_reads_only_regular_files_under_its_root() {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("project");
            let outside = temp.path().join("outside.txt");
            fs::create_dir(&root).unwrap();
            fs::write(&outside, "private").unwrap();
            fs::write(root.join("notes.txt"), "notes").unwrap();
            symlink(&outside, root.join("link.txt")).unwrap();
            fs::hard_link(&outside, root.join("hard.txt")).unwrap();
            symlink(temp.path(), root.join("parent")).unwrap();
            let workspace = TeamWorkspace::open(root, vec![]).unwrap();
            assert_eq!(
                workspace.read_file_text("notes.txt").await.unwrap(),
                "notes"
            );
            for path in [
                "../outside.txt",
                "link.txt",
                "hard.txt",
                "parent/outside.txt",
                ".git/config",
                "openbitfun://current-session/notes.txt",
            ] {
                assert!(workspace.read_file_text(path).await.is_err(), "{path}");
            }
            assert!(workspace.write_file("notes.txt", b"changed").await.is_err());
            assert_eq!(
                workspace.read_file_text("notes.txt").await.unwrap(),
                "notes"
            );
        }

        #[tokio::test]
        async fn team_member_skills_only_use_pinned_project() {
            use crate::agentic::tools::implementations::skills::get_skill_registry;
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("project");
            let skills = root.join(".claude/skills");
            fs::create_dir_all(skills.join("local")).unwrap();
            let doc = "---\nname: local\ndescription: Test project instructions\n---\nHello";
            fs::write(skills.join("local/SKILL.md"), doc).unwrap();
            fs::write(temp.path().join("SKILL.md"), doc.replace("local", "outside")).unwrap();
            symlink(temp.path(), skills.join("outside")).unwrap();
            let ws = TeamWorkspace::open(root, vec![]).unwrap();
            let found = get_skill_registry().team_project_skills(&ws, &ws.search_path(".").unwrap(), None).await;
            assert_eq!(found.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["local"]);
        }

        #[tokio::test]
        async fn team_member_search_uses_only_pinned_workspace_entries() {
            use tool_runtime::search::{
                glob_search::collect_workspace_glob,
                grep_search::{grep_search_workspace, GrepOptions},
            };
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("project");
            let outside = temp.path().join("outside.txt");
            fs::create_dir_all(root.join("src")).unwrap();
            fs::write(&outside, "needle").unwrap();
            fs::write(root.join("src/data.txt"), "needle").unwrap();
            for private in [".git", ".openbitfun"] {
                fs::create_dir(root.join(private)).unwrap();
                fs::write(root.join(private).join("secret.txt"), "needle").unwrap();
            }
            symlink(temp.path(), root.join("escape")).unwrap();
            fs::hard_link(&outside, root.join("alias.txt")).unwrap();
            let ws = TeamWorkspace::open(root, vec![]).unwrap();
            assert_eq!(ws.read_dir(".").await.unwrap().len(), 1);
            for path in ["..", "escape", ".git", "openbitfun://current-session"] {
                assert!(ws.read_dir(path).await.is_err(), "{path}");
            }
            let base = ws.search_path(".").unwrap();
            let glob = collect_workspace_glob(&ws, &base, "**/*.txt", 100).await.unwrap();
            assert_eq!(glob.matches.len(), 1);
            assert!(glob.matches[0].ends_with("src/data.txt"));
            let search = grep_search_workspace(GrepOptions::new("needle", base), &ws, None).await.unwrap();
            assert_eq!(search.result.file_count, 1);
            assert!(search.result.result_text.contains("data.txt"));
            assert!(ws.write_file("src/data.txt", b"changed").await.is_err());
        }

        #[tokio::test]
        async fn team_workspace_writes_only_the_task_scope() {
            let temp = tempfile::tempdir().unwrap();
            fs::create_dir(temp.path().join("src")).unwrap();
            fs::create_dir(temp.path().join("src-other")).unwrap();
            let workspace =
                TeamWorkspace::open(temp.path().to_owned(), vec!["src".into()]).unwrap();
            workspace
                .write_file("src/task.txt", b"patch")
                .await
                .unwrap();
            assert_eq!(
                workspace.read_file_text("src/task.txt").await.unwrap(),
                "patch"
            );
            assert!(workspace
                .write_file("src-other/task.txt", b"denied")
                .await
                .is_err());
            assert!(workspace
                .write_file("src/../task.txt", b"denied")
                .await
                .is_err());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn resolves_relative_paths_from_workspace_root() {
        let resolved = resolve_path_with_workspace("src/main.rs", Some(Path::new("/repo")))
            .expect("path should resolve");

        assert_eq!(
            PathBuf::from(resolved),
            Path::new("/repo").join("src/main.rs")
        );
    }

    #[test]
    fn posix_absolute_starts_with_slash() {
        let r =
            posix_resolve_path_with_workspace("/home/user/file.txt", Some("/should/not/matter"))
                .unwrap();
        assert_eq!(r, "/home/user/file.txt");
    }

    #[test]
    fn posix_relative_joins_workspace() {
        let r = posix_resolve_path_with_workspace("src/main.rs", Some("/home/proj")).unwrap();
        assert_eq!(r, "/home/proj/src/main.rs");
    }

    #[test]
    fn runtime_uri_round_trips_and_normalizes_separators() {
        let uri = build_openbitfun_runtime_uri("workspace-123", r"plans\demo.plan.md").unwrap();
        assert_eq!(uri, "openbitfun://runtime/workspace-123/plans/demo.plan.md");

        let parsed = parse_openbitfun_runtime_uri(&uri).unwrap();
        assert_eq!(parsed.workspace_scope, "workspace-123");
        assert_eq!(parsed.relative_path, "plans/demo.plan.md");
    }

    #[test]
    fn runtime_uri_rejects_parent_directory_escape() {
        let err = build_openbitfun_runtime_uri("workspace-123", "../secret.txt")
            .expect_err("runtime URI should reject parent directory escape");

        assert!(err.to_string().contains("cannot escape"));
    }
}
