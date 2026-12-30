//! Backend-owned Git status liveness.
//!
//! Clients used to poll `git_get_status` on a timer (every 2 s locally, 30 s
//! over SSH) for every open Git view. The backend now watches the repository
//! once and publishes [`GIT_STATUS_CHANGED_EVENT`] with the new status and a
//! per-repository revision whenever the status actually changed, so every
//! client (local window, browser, phone, peer controller) re-renders from the
//! same read instead of each one polling.
//!
//! Sources of change:
//! - working-tree edits arrive as the file-watch service's debounced batches
//!   for the workspace root the explorer registered (`start_file_watch`);
//! - Git metadata (`HEAD`, `index`, `packed-refs`, `refs/**`) is watched here
//!   directly, because the file-watch service deliberately skips `.git`;
//! - a local root that no file-watch registration covers is re-read on a slow
//!   timer, and a repository on another machine (SSH workspace) is polled by
//!   the backend, one poll for all clients;
//! - mutating Git commands [`GitStatusMonitor::poke`] the repository so the
//!   status after an operation is published at once.
//!
//! Interest is leased per watcher id (`git_watch_status` / `git_unwatch_status`):
//! a repository nobody watches costs nothing.

use async_trait::async_trait;
use log::{debug, warn};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use openbitfun_events::EventEmitter;
use serde::Serialize;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, OnceLock, RwLock as StdRwLock};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc};

use super::types::GitStatus;
use crate::file_watch::{get_global_file_watch_service, FileWatchEvent, FileWatchEventKind};

/// Event carrying [`GitStatusChanged`].
pub const GIT_STATUS_CHANGED_EVENT: &str = "git://status-changed";

/// Content can change without changing porcelain status (M -> M). Keep that
/// notification small and separate so old clients never receive a partial status.
const GIT_DIFF_INVALIDATED_EVENT: &str = "git://diff-invalidated";

/// Quiet period after the last change before the status is re-read.
const DEBOUNCE: Duration = Duration::from_millis(300);
/// Upper bound on how long a continuous stream of changes delays a read.
const MAX_DEBOUNCE: Duration = Duration::from_secs(2);
/// Re-read interval for a repository on another machine.
pub const REMOTE_POLL_INTERVAL: Duration = Duration::from_secs(30);
/// Re-read interval for a local root no file-watch registration covers.
pub const UNWATCHED_LOCAL_POLL_INTERVAL: Duration = Duration::from_secs(10);

/// Reads the current status of one repository (locally or over SSH).
#[async_trait]
pub trait GitStatusReader: Send + Sync {
    async fn read_status(&self) -> Result<GitStatus, String>;
}

/// The repository a watcher is interested in.
#[derive(Debug, Clone)]
pub struct GitStatusWatchTarget {
    pub workspace_id: String,
    pub repository_path: String,
    /// The local working tree; `None` for a repository on another machine.
    pub local_root: Option<PathBuf>,
}

/// Payload of [`GIT_STATUS_CHANGED_EVENT`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStatusChanged {
    pub workspace_id: String,
    pub repository_path: String,
    /// Monotonic across both status and diff notifications for this repository.
    pub revision: u64,
    pub status: GitStatus,
    /// `watch`, `poll` or `operation`.
    pub cause: &'static str,
}

/// Answer of a watch registration: the status now and how it stays live.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStatusWatchSnapshot {
    pub workspace_id: String,
    pub repository_path: String,
    pub revision: u64,
    pub status: Option<GitStatus>,
    /// The read error, when the first read failed (the watch stays active).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// `watch` (filesystem events) or `poll` (backend timer, SSH workspaces).
    pub mode: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poll_interval_ms: Option<u64>,
    /// The event clients listen to.
    pub event: &'static str,
}

#[derive(Default)]
struct RepoState {
    revision: u64,
    /// [`GitStatus::fingerprint_u64`] of the last published status.
    last: Option<u64>,
}

struct RepoEntry {
    watchers: HashSet<String>,
    trigger: mpsc::UnboundedSender<&'static str>,
    state: Arc<tokio::sync::Mutex<RepoState>>,
    reader: Arc<dyn GitStatusReader>,
    task: tokio::task::JoinHandle<()>,
    local: bool,
}

fn repo_key(workspace_id: &str, repository_path: &str) -> String {
    format!("{workspace_id}\n{repository_path}")
}

type Emitter = Arc<StdRwLock<Option<Arc<dyn EventEmitter>>>>;

/// Process-wide Git status monitor.
pub struct GitStatusMonitor {
    emitter: Emitter,
    repos: StdMutex<HashMap<String, RepoEntry>>,
}

impl Default for GitStatusMonitor {
    fn default() -> Self {
        Self {
            emitter: Arc::new(StdRwLock::new(None)),
            repos: StdMutex::new(HashMap::new()),
        }
    }
}

static GLOBAL: OnceLock<Arc<GitStatusMonitor>> = OnceLock::new();

pub fn get_global_git_status_monitor() -> Arc<GitStatusMonitor> {
    GLOBAL
        .get_or_init(|| Arc::new(GitStatusMonitor::default()))
        .clone()
}

fn lock<T>(mutex: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl GitStatusMonitor {
    pub fn set_emitter(&self, emitter: Arc<dyn EventEmitter>) {
        *self
            .emitter
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(emitter);
    }

    /// Registers `watcher_id`'s interest in a repository (idempotent per
    /// watcher) and returns the current status with its revision.
    pub async fn watch(
        &self,
        target: GitStatusWatchTarget,
        watcher_id: &str,
        reader: Arc<dyn GitStatusReader>,
    ) -> GitStatusWatchSnapshot {
        let key = repo_key(&target.workspace_id, &target.repository_path);
        let (state, reader, local) = {
            let mut repos = lock(&self.repos);
            let entry = repos.entry(key).or_insert_with(|| {
                let (trigger, receiver) = mpsc::unbounded_channel();
                let state = Arc::new(tokio::sync::Mutex::new(RepoState::default()));
                let task = tokio::spawn(run_repo(
                    target.clone(),
                    reader.clone(),
                    state.clone(),
                    self.emitter.clone(),
                    receiver,
                ));
                RepoEntry {
                    watchers: HashSet::new(),
                    trigger,
                    state,
                    reader: reader.clone(),
                    task,
                    local: target.local_root.is_some(),
                }
            });
            entry.watchers.insert(watcher_id.to_string());
            (entry.state.clone(), entry.reader.clone(), entry.local)
        };
        let read = reader.read_status().await;
        let mut state = state.lock().await;
        let (status, error) = match read {
            Ok(status) => {
                let fingerprint = Some(status.fingerprint_u64());
                if state.last.is_some() && state.last != fingerprint {
                    state.revision += 1;
                }
                state.last = fingerprint;
                (Some(status), None)
            }
            Err(error) => (None, Some(error)),
        };
        GitStatusWatchSnapshot {
            workspace_id: target.workspace_id,
            repository_path: target.repository_path,
            revision: state.revision,
            status,
            error,
            mode: if local { "watch" } else { "poll" },
            poll_interval_ms: (!local).then(|| REMOTE_POLL_INTERVAL.as_millis() as u64),
            event: GIT_STATUS_CHANGED_EVENT,
        }
    }

    /// Drops `watcher_id`'s interest; the last one stops the repository watch.
    pub fn unwatch(&self, workspace_id: &str, repository_path: &str, watcher_id: &str) -> bool {
        let key = repo_key(workspace_id, repository_path);
        let mut repos = lock(&self.repos);
        let Some(entry) = repos.get_mut(&key) else {
            return false;
        };
        let removed = entry.watchers.remove(watcher_id);
        if entry.watchers.is_empty() {
            if let Some(entry) = repos.remove(&key) {
                entry.task.abort();
            }
        }
        removed
    }

    /// Re-reads (and publishes, when changed) every watched repository of
    /// `workspace_id`, or at `repository_path`, right away.
    pub fn poke(&self, workspace_id: Option<&str>, repository_path: &str) {
        let repos = lock(&self.repos);
        for (key, entry) in repos.iter() {
            let (id, path) = key.split_once('\n').unwrap_or((key.as_str(), ""));
            if workspace_id == Some(id) || (!repository_path.is_empty() && path == repository_path)
            {
                let _ = entry.trigger.send("operation");
            }
        }
    }

    /// Number of repositories currently watched (diagnostics and tests).
    pub fn watched_repository_count(&self) -> usize {
        lock(&self.repos).len()
    }
}

/// Collect repository-relative paths across the whole debounce window. A
/// checkout, missed batches or a poll may require invalidating any selection.
/// Never walk the worktree or read blobs to compute a content fingerprint.
#[derive(Default)]
struct DiffImpact {
    paths: BTreeSet<String>,
    all: bool,
}

impl DiffImpact {
    fn record(&mut self, root: &Path, events: &[FileWatchEvent]) -> bool {
        let mut matched = false;
        let mut add = |path: &str| {
            let Ok(relative) = Path::new(path).strip_prefix(root) else {
                return;
            };
            matched = true;
            if self.all {
                return;
            }
            if relative.as_os_str().is_empty() || self.paths.len() >= 128 {
                self.all = true;
                return;
            }
            let path = relative.to_string_lossy();
            #[cfg(windows)]
            let path = path.replace('\\', "/");
            self.paths.insert(path.to_string());
        };
        for event in events {
            add(&event.path);
            if let FileWatchEventKind::Rename { from, to } = &event.kind {
                add(from);
                add(to);
            }
        }
        matched
    }

    /// Forward only names already visible in Git status. In particular,
    /// ignored files and edits in another nested checkout stay private.
    fn affected(&self, status: &GitStatus) -> Vec<&str> {
        let mut result = Vec::new();
        if !self.all && !self.paths.is_empty() {
            for path in status
                .unstaged
                .iter()
                .map(|file| &file.path)
                .chain(&status.untracked)
                .chain(&status.conflicts)
            {
                if let Some(name) = self.paths.get(path) {
                    result.push(name.as_str());
                }
            }
        }
        result
    }
}

/// Whether a change under the Git directory can affect `git status`.
pub fn affects_git_metadata(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if name.ends_with(".lock") {
        return false;
    }
    let text = path.to_string_lossy().replace('\\', "/");
    if text.contains("/objects/") || text.contains("/logs/") {
        return false;
    }
    matches!(
        name,
        "HEAD"
            | "index"
            | "packed-refs"
            | "MERGE_HEAD"
            | "ORIG_HEAD"
            | "FETCH_HEAD"
            | "CHERRY_PICK_HEAD"
    ) || text.contains("/refs/")
}

async fn root_is_watched(root: &Path) -> bool {
    get_global_file_watch_service()
        .get_watched_paths()
        .await
        .iter()
        .any(|watched| root.starts_with(Path::new(watched)))
}

/// Watches the Git directory (non-recursive) and its refs (recursive).
fn watch_git_metadata(
    root: &Path,
    changes: mpsc::UnboundedSender<&'static str>,
) -> Option<RecommendedWatcher> {
    let repo = git2::Repository::open(root).ok()?;
    let git_dir = std::fs::canonicalize(repo.path()).unwrap_or_else(|_| repo.path().to_path_buf());
    let common_dir =
        std::fs::canonicalize(repo.commondir()).unwrap_or_else(|_| repo.commondir().to_path_buf());
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if let Ok(event) = event {
            if !event.kind.is_access() && event.paths.iter().any(|path| affects_git_metadata(path))
            {
                let _ = changes.send("watch");
            }
        }
    })
    .map_err(|error| warn!("Git metadata watch unavailable: {error}"))
    .ok()?;
    // One recursive registration per directory: some backends restart their
    // stream per added path. Objects, logs and lock files are filtered above.
    let mut targets = vec![(git_dir.clone(), RecursiveMode::Recursive)];
    if !git_dir.starts_with(&common_dir) {
        targets.push((common_dir, RecursiveMode::Recursive));
    }
    for (path, mode) in targets {
        if let Err(error) = watcher.watch(&path, mode) {
            debug!(
                "Git metadata watch skipped: path={} error={}",
                path.display(),
                error
            );
        }
    }
    Some(watcher)
}

async fn publish(
    target: &GitStatusWatchTarget,
    reader: &Arc<dyn GitStatusReader>,
    state: &Arc<tokio::sync::Mutex<RepoState>>,
    emitter: &Emitter,
    cause: &'static str,
    impact: DiffImpact,
) {
    let status = match reader.read_status().await {
        Ok(status) => status,
        Err(error) => {
            debug!(
                "Git status re-read failed: repository={} error={}",
                target.repository_path, error
            );
            return;
        }
    };
    let fingerprint = Some(status.fingerprint_u64());
    let paths = impact.affected(&status);
    let invalidate = !paths.is_empty()
        || (impact.all
            && !(status.staged.is_empty()
                && status.unstaged.is_empty()
                && status.untracked.is_empty()
                && status.conflicts.is_empty()));
    let (revision, status_changed) = {
        let mut state = state.lock().await;
        let changed = state.last != fingerprint;
        if !changed && !invalidate {
            return;
        }
        state.last = fingerprint;
        state.revision += 1;
        (state.revision, changed)
    };
    let emitter = emitter
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let Some(emitter) = emitter else {
        return;
    };
    if !status_changed {
        let payload = serde_json::json!({
            "workspaceId": target.workspace_id,
            "repositoryPath": target.repository_path,
            "revision": revision,
            "paths": (!impact.all).then_some(paths),
        });
        if let Err(error) = emitter.emit(GIT_DIFF_INVALIDATED_EVENT, payload).await {
            warn!("Failed to emit {GIT_DIFF_INVALIDATED_EVENT}: {error}");
        }
        return;
    }
    let payload = GitStatusChanged {
        workspace_id: target.workspace_id.clone(),
        repository_path: target.repository_path.clone(),
        revision,
        status,
        cause,
    };
    match serde_json::to_value(payload) {
        Ok(payload) => {
            if let Err(error) = emitter.emit(GIT_STATUS_CHANGED_EVENT, payload).await {
                warn!("Failed to emit {GIT_STATUS_CHANGED_EVENT}: {error}");
            }
        }
        Err(error) => warn!("Failed to encode {GIT_STATUS_CHANGED_EVENT}: {error}"),
    }
}

async fn run_repo(
    target: GitStatusWatchTarget,
    reader: Arc<dyn GitStatusReader>,
    state: Arc<tokio::sync::Mutex<RepoState>>,
    emitter: Emitter,
    mut triggers: mpsc::UnboundedReceiver<&'static str>,
) {
    let (metadata_sender, mut metadata) = mpsc::unbounded_channel();
    let root = target.local_root.clone();
    let _metadata_watcher = match &root {
        Some(root) => {
            let root = root.clone();
            let sender = metadata_sender.clone();
            tokio::task::spawn_blocking(move || watch_git_metadata(&root, sender))
                .await
                .ok()
                .flatten()
        }
        None => None,
    };
    drop(metadata_sender);
    let mut file_batches = root
        .as_ref()
        .map(|_| get_global_file_watch_service().subscribe());
    if root.is_some() {
        publish(
            &target,
            &reader,
            &state,
            &emitter,
            "watch",
            DiffImpact::default(),
        )
        .await;
    }

    loop {
        let mut impact = DiffImpact::default();
        let poll_interval = match &root {
            None => REMOTE_POLL_INTERVAL,
            Some(root) if root_is_watched(root).await => Duration::from_secs(3600),
            Some(_) => UNWATCHED_LOCAL_POLL_INTERVAL,
        };
        let mut cause = "watch";
        // Unrelated changes elsewhere must not postpone this repo's poll.
        let mut deadline = tokio::time::Instant::now() + poll_interval;
        let mut max_deadline = None;
        loop {
            tokio::select! {
                trigger = triggers.recv() => {
                    let Some(next) = trigger else { return; };
                    cause = next;
                    impact.all = true;
                }
                Some(_) = metadata.recv() => impact.all = true,
                batch = async {
                    match file_batches.as_mut() {
                        Some(receiver) => receiver.recv().await,
                        None => std::future::pending().await,
                    }
                } => match batch {
                    Ok(events) => {
                        if !root.as_deref().is_some_and(|root| impact.record(root, &events)) {
                            continue;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => impact.all = true,
                    Err(broadcast::error::RecvError::Closed) => {
                        file_batches = None;
                        continue;
                    }
                },
                _ = tokio::time::sleep_until(deadline) => {
                    if max_deadline.is_none() {
                        cause = "poll";
                        impact.all = true;
                    }
                    break;
                }
            }
            let now = tokio::time::Instant::now();
            deadline = (now + DEBOUNCE).min(*max_deadline.get_or_insert(now + MAX_DEBOUNCE));
            if deadline <= now {
                break;
            }
        }
        publish(&target, &reader, &state, &emitter, cause, impact).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Counter {
        reads: AtomicUsize,
        branch: StdMutex<String>,
        untracked: Vec<String>,
    }

    #[async_trait]
    impl GitStatusReader for Counter {
        async fn read_status(&self) -> Result<GitStatus, String> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            Ok(GitStatus {
                staged: Vec::new(),
                unstaged: Vec::new(),
                untracked: self.untracked.clone(),
                conflicts: Vec::new(),
                current_branch: lock(&self.branch).clone(),
                ahead: 0,
                behind: 0,
            })
        }
    }

    struct Recorder(StdMutex<Vec<serde_json::Value>>);

    #[async_trait]
    impl EventEmitter for Recorder {
        async fn emit(&self, event: &str, payload: serde_json::Value) -> anyhow::Result<()> {
            if payload.get("paths").is_some() {
                assert_eq!(event, GIT_DIFF_INVALIDATED_EVENT);
                assert!(payload.get("status").is_none());
            } else {
                assert_eq!(event, GIT_STATUS_CHANGED_EVENT);
            }
            lock(&self.0).push(payload);
            Ok(())
        }
    }

    #[test]
    fn metadata_filter_ignores_locks_objects_and_logs() {
        assert!(affects_git_metadata(Path::new("/r/.git/HEAD")));
        assert!(affects_git_metadata(Path::new("/r/.git/index")));
        assert!(affects_git_metadata(Path::new("/r/.git/refs/heads/main")));
        assert!(!affects_git_metadata(Path::new("/r/.git/index.lock")));
        assert!(!affects_git_metadata(Path::new("/r/.git/objects/ab/cd")));
        assert!(!affects_git_metadata(Path::new(
            "/r/.git/logs/refs/heads/main"
        )));
        assert!(!affects_git_metadata(Path::new("/r/.git/config")));
    }

    struct LocalReader(PathBuf);

    #[async_trait]
    impl GitStatusReader for LocalReader {
        async fn read_status(&self) -> Result<GitStatus, String> {
            crate::git::GitService::get_status(&self.0)
                .await
                .map_err(|error| error.to_string())
        }
    }

    #[tokio::test]
    async fn unchanged_status_invalidates_only_affected_paths_or_a_polled_selection() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("app");
        git2::Repository::init(&root).unwrap();
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.txt"), "first").unwrap();
        let reader: Arc<dyn GitStatusReader> = Arc::new(LocalReader(root.clone()));
        let target = GitStatusWatchTarget {
            workspace_id: "ws".into(),
            repository_path: root.to_string_lossy().into_owned(),
            local_root: Some(root.clone()),
        };
        let monitor = GitStatusMonitor::default();
        let recorder = Arc::new(Recorder(StdMutex::new(Vec::new())));
        monitor.set_emitter(recorder.clone());
        let state = Arc::new(tokio::sync::Mutex::new(RepoState::default()));
        let send = |impact| publish(&target, &reader, &state, &monitor.emitter, "watch", impact);
        send(DiffImpact::default()).await;
        let event = |name: &str| FileWatchEvent {
            path: root.join(name).to_string_lossy().into_owned(),
            kind: FileWatchEventKind::Modify,
            timestamp: 1,
        };
        let mut ignored = DiffImpact::default();
        assert!(ignored.record(&root, &[event("ignored.tmp")]));
        send(ignored).await;
        assert_eq!(lock(&recorder.0).len(), 1);
        std::fs::write(root.join("src/a.txt"), "second").unwrap();
        let mut impact = DiffImpact::default();
        assert!(!impact.record(&dir.path().join("app-2"), &[event("src/a.txt")]));
        assert!(impact.record(&root, &[event("src/a.txt"), event("ignored.tmp")]));
        assert!(impact.record(&root, &[event("src/a.txt")]));
        send(impact).await;
        send(DiffImpact {
            all: true,
            ..Default::default()
        })
        .await;
        let events = lock(&recorder.0);
        assert_eq!(events.len(), 3);
        assert_eq!(events[1]["revision"], 2);
        assert_eq!(events[1]["paths"], serde_json::json!(["src/a.txt"]));
        assert_eq!(events[2]["paths"], serde_json::Value::Null);
        assert_eq!(events[2]["revision"], 3);
    }

    #[tokio::test]
    async fn a_commit_made_outside_the_backend_is_published() {
        use crate::git::compound::{GitCommandRunner, LocalGitRunner};
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let runner = LocalGitRunner::new(root.to_string_lossy());
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["config", "user.email", "t@example.com"],
            vec!["config", "user.name", "t"],
            vec!["commit", "-q", "--allow-empty", "-m", "init"],
        ] {
            let args: Vec<String> = args.into_iter().map(String::from).collect();
            assert_eq!(runner.run(&args).await.unwrap().exit_code, 0);
        }
        let monitor = GitStatusMonitor::default();
        let recorder = Arc::new(Recorder(StdMutex::new(Vec::new())));
        monitor.set_emitter(recorder.clone());
        let target = GitStatusWatchTarget {
            workspace_id: "ws".into(),
            repository_path: root.to_string_lossy().into_owned(),
            local_root: Some(root.clone()),
        };
        let snapshot = monitor
            .watch(target, "a", Arc::new(LocalReader(root.clone())))
            .await;
        assert_eq!(snapshot.mode, "watch");
        tokio::time::sleep(Duration::from_millis(300)).await;
        // `.git` only: staging a file touches the index, nothing the explorer watch sees.
        std::fs::write(root.join("f.txt"), "x").unwrap();
        let add: Vec<String> = ["add", "f.txt"].into_iter().map(String::from).collect();
        assert_eq!(runner.run(&add).await.unwrap().exit_code, 0);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        loop {
            if let Some(event) = lock(&recorder.0).last().cloned() {
                if event["status"]["staged"]
                    .as_array()
                    .is_some_and(|staged| !staged.is_empty())
                {
                    assert_eq!(event["cause"], "watch");
                    break;
                }
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "no git://status-changed after git add"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        monitor.unwatch("ws", &root.to_string_lossy(), "a");
    }

    #[tokio::test(start_paused = true)]
    async fn remote_clients_share_one_poll_and_release_the_last_lease() {
        let monitor = GitStatusMonitor::default();
        let recorder = Arc::new(Recorder(StdMutex::new(Vec::new())));
        monitor.set_emitter(recorder.clone());
        let reader = Arc::new(Counter {
            reads: AtomicUsize::new(0),
            branch: StdMutex::new("main".into()),
            untracked: vec!["same.txt".into()],
        });
        let target = GitStatusWatchTarget {
            workspace_id: "ws".into(),
            repository_path: "/srv/repo".into(),
            local_root: None,
        };
        for id in ["a", "b"] {
            let lease = monitor.watch(target.clone(), id, reader.clone()).await;
            assert_eq!(lease.mode, "poll");
            assert_eq!(lease.poll_interval_ms, Some(30_000));
        }
        assert_eq!(monitor.watched_repository_count(), 1);
        let initial = reader.reads.load(Ordering::SeqCst);
        tokio::time::sleep(REMOTE_POLL_INTERVAL + DEBOUNCE).await;
        assert_eq!(reader.reads.load(Ordering::SeqCst), initial + 1);
        let events = lock(&recorder.0).clone();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["repositoryPath"], "/srv/repo");
        assert_eq!(events[0].get("paths"), Some(&serde_json::Value::Null));
        assert!(monitor.unwatch("ws", "/srv/repo", "a"));
        assert_eq!(monitor.watched_repository_count(), 1);
        assert!(monitor.unwatch("ws", "/srv/repo", "b"));
        tokio::time::sleep(REMOTE_POLL_INTERVAL * 2).await;
        assert_eq!(reader.reads.load(Ordering::SeqCst), initial + 1);
    }

    #[tokio::test]
    async fn operation_poke_publishes_only_real_changes_with_a_revision() {
        let monitor = GitStatusMonitor::default();
        let recorder = Arc::new(Recorder(StdMutex::new(Vec::new())));
        monitor.set_emitter(recorder.clone());
        let reader = Arc::new(Counter {
            reads: AtomicUsize::new(0),
            branch: StdMutex::new("main".into()),
            untracked: vec![],
        });
        let target = GitStatusWatchTarget {
            workspace_id: "ws".into(),
            repository_path: "/remote/repo".into(),
            local_root: None,
        };
        let first = monitor.watch(target.clone(), "a", reader.clone()).await;
        assert_eq!(first.revision, 0);
        assert_eq!(first.mode, "poll");
        // Same watcher twice is one lease.
        monitor.watch(target.clone(), "a", reader.clone()).await;
        monitor.watch(target.clone(), "b", reader.clone()).await;

        monitor.poke(Some("ws"), "");
        tokio::time::sleep(DEBOUNCE * 2).await;
        assert!(
            lock(&recorder.0).is_empty(),
            "unchanged status is not published"
        );

        *lock(&reader.branch) = "feat".into();
        monitor.poke(None, "/remote/repo");
        tokio::time::sleep(DEBOUNCE * 3).await;
        let events = lock(&recorder.0).clone();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["revision"], 1);
        assert_eq!(events[0]["cause"], "operation");
        assert_eq!(events[0]["status"]["current_branch"], "feat");
        // The pushed status carries its fingerprint, and it moved with the change.
        let pushed = events[0]["status"]["fingerprint"].as_str().unwrap();
        let snapshot = serde_json::to_value(&first).unwrap();
        let initial = snapshot["status"]["fingerprint"].as_str().unwrap();
        assert_eq!(pushed.len(), 16);
        assert_ne!(pushed, initial);

        assert!(monitor.unwatch("ws", "/remote/repo", "a"));
        assert_eq!(monitor.watched_repository_count(), 1);
        assert!(monitor.unwatch("ws", "/remote/repo", "b"));
        assert_eq!(monitor.watched_repository_count(), 0);
    }
}
