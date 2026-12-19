//! Durable JBots task snapshots. Loading the index never dispatches work.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Create,
    Revise,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum State {
    Running,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Snapshot {
    owner: String,
    pub worker_id: String,
    pub workspace_id: String,
    pub turn_id: String,
    pub title: String,
    task: String,
    version: u64,
    status: State,
    updated_at: i64,
}

type Key = (String, String);

struct Registry {
    path: PathBuf,
    tasks: HashMap<Key, Snapshot>,
    pending: HashMap<Key, Action>,
}

static TASKS: LazyLock<Mutex<Option<Registry>>> = LazyLock::new(Default::default);

fn registry() -> Result<LoadedRegistry, String> {
    let mut guard = TASKS.lock().map_err(|_| "后台任务索引不可用")?;
    if guard.is_none() {
        let paths = crate::infrastructure::try_get_path_manager_arc().map_err(|e| e.to_string())?;
        *guard = Some(
            Registry::load(paths.user_data_dir().join("jbots").join("tasks.json"))
                .map_err(|e| format!("无法加载后台任务：{e}"))?,
        );
    }
    Ok(LoadedRegistry(guard))
}

struct LoadedRegistry(MutexGuard<'static, Option<Registry>>);
impl std::ops::Deref for LoadedRegistry {
    type Target = Registry;
    fn deref(&self) -> &Registry {
        self.0.as_ref().unwrap()
    }
}
impl std::ops::DerefMut for LoadedRegistry {
    fn deref_mut(&mut self) -> &mut Registry {
        self.0.as_mut().unwrap()
    }
}

fn save(path: &Path, snapshots: impl Iterator<Item = Snapshot>) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(".tasks-{}.tmp", uuid::Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(&tmp)?;
    let result = (|| {
        serde_json::to_writer(&file, &snapshots.collect::<Vec<_>>())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn publish(snapshot: &Snapshot) {
    let task = serde_json::to_value(snapshot).expect("JBots snapshots are JSON values");
    crate::agentic::publish_jbots_task(task);
}

impl Registry {
    fn load(path: PathBuf) -> io::Result<Self> {
        let mut snapshots: Vec<Snapshot> = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        let mut interrupted = Vec::new();
        for item in &mut snapshots {
            if item.status == State::Running {
                item.status = State::Interrupted;
                item.updated_at = chrono::Utc::now().timestamp_millis();
                interrupted.push(item.clone());
            }
        }
        if !interrupted.is_empty() {
            save(&path, snapshots.iter().cloned())?;
            for item in &interrupted {
                publish(item);
            }
        }
        Ok(Self {
            path,
            tasks: snapshots
                .into_iter()
                .map(|s| ((s.owner.clone(), s.task.clone()), s))
                .collect(),
            pending: HashMap::new(),
        })
    }

    fn put(&mut self, key: Key, snapshot: Snapshot) -> io::Result<()> {
        save(
            &self.path,
            self.tasks
                .iter()
                .filter(|(k, _)| *k != &key)
                .map(|(_, s)| s.clone())
                .chain(std::iter::once(snapshot.clone())),
        )?;
        let snapshot = self.tasks.entry(key).insert_entry(snapshot);
        // The publisher is a nonblocking broadcast; keep event order aligned
        // with the persisted updates under the registry lock.
        publish(snapshot.get());
        Ok(())
    }

    fn reserve(&mut self, key: Key, action: Action, version: u64) -> Result<Option<Snapshot>, String> {
        if self.pending.contains_key(&key) {
            return Err("任务正在处理另一项操作".into());
        }
        let current = self.tasks.get(&key);
        match (action, current) {
            (Action::Create, None) if version == 0 => {}
            (Action::Create, _) => return Err("任务名已登记，未重复创建".into()),
            (_, Some(s)) if s.version == version && s.status == State::Running => {}
            _ => return Err("任务不存在、版本已变化或已停止".into()),
        }
        self.pending.insert(key, action);
        Ok(current.cloned())
    }

    fn finish(&mut self, worker: &str, turn: &str, state: State) -> io::Result<Option<Snapshot>> {
        let Some((key, item)) = self.tasks.iter().find(|(_, s)| {
            s.worker_id == worker && s.turn_id == turn && s.status == State::Running
        }) else {
            return Ok(None);
        };
        let key = key.clone();
        let mut item = item.clone();
        item.status = state;
        if state == State::Cancelled && self.pending.get(&key) == Some(&Action::Cancel) {
            item.version = item.version.saturating_add(1);
        }
        item.updated_at = chrono::Utc::now().timestamp_millis();
        self.put(key, item.clone())?;
        Ok(Some(item))
    }
}

pub(super) struct Reservation {
    key: Key,
    pub version: u64,
    previous: Option<Snapshot>,
}

impl Reservation {
    pub fn new(owner: &str, task: &str, action: Action, version: u64) -> Result<Self, String> {
        let key = (owner.to_owned(), task.to_owned());
        let next = version.checked_add(1).ok_or("任务版本已达上限")?;
        let previous = registry()?.reserve(key.clone(), action, version)?;
        Ok(Self {
            key,
            version: next,
            previous,
        })
    }

    pub fn previous_for_owner(&self, owner: &str) -> Result<&Snapshot, String> {
        let item = self
            .previous
            .as_ref()
            .filter(|item| item.owner == owner)
            .ok_or("未找到当前助理创建的 Worker")?;
        openbitfun_core_types::validate_session_id(&item.worker_id)?;
        Ok(item)
    }

    pub fn register(
        &self,
        worker_id: String,
        workspace_id: String,
        turn_id: String,
        title: String,
    ) -> Result<(), String> {
        let snapshot = Snapshot {
            owner: self.key.0.clone(),
            task: self.key.1.clone(),
            worker_id,
            workspace_id,
            turn_id,
            title,
            version: self.version,
            status: State::Running,
            updated_at: chrono::Utc::now().timestamp_millis(),
        };
        registry()?
            .put(self.key.clone(), snapshot)
            .map_err(|e| format!("无法登记后台任务：{e}"))
    }

    pub fn confirm_cancel(&self, worker: &str, turn: &str) -> Result<(), String> {
        let mut db = registry()?;
        if db
            .finish(worker, turn, State::Cancelled)
            .map_err(|e| format!("无法保存取消状态：{e}"))?
            .is_some()
            || db.tasks.get(&self.key).is_some_and(|s| {
                s.worker_id == worker && s.turn_id == turn && s.status == State::Cancelled
            })
        {
            Ok(())
        } else {
            Err("Worker 原轮次已经结束，未覆盖其状态".into())
        }
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Ok(mut guard) = TASKS.lock() {
            if let Some(db) = guard.as_mut() {
                db.pending.remove(&self.key);
            }
        }
    }
}

pub(super) fn worker_for_task(owner: &str, task: &str) -> Result<Option<String>, String> {
    Ok(registry()?
        .tasks
        .get(&(owner.into(), task.into()))
        .map(|s| s.worker_id.clone()))
}

pub fn jbots_tasks_for_owner(owner: &str) -> Vec<Value> {
    let db = match registry() {
        Ok(db) => db,
        Err(error) => {
            log::error!("Failed to read JBots tasks: {error}");
            return Vec::new();
        }
    };
    let mut tasks: Vec<_> = db.tasks.values().filter(|s| s.owner == owner).collect();
    tasks.sort_unstable_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.task.cmp(&b.task))
    });
    tasks
        .into_iter()
        .filter_map(|s| serde_json::to_value(s).ok())
        .collect()
}

/// Persists a terminal state only for the matching current, running turn.
pub fn jbots_finish_task(worker: &str, turn: &str, status: &str) -> Option<Value> {
    let state = match status {
        "completed" => State::Completed,
        "failed" => State::Failed,
        "cancelled" => State::Cancelled,
        "interrupted" => State::Interrupted,
        _ => return None,
    };
    match registry().and_then(|mut db| db.finish(worker, turn, state).map_err(|e| e.to_string())) {
        Ok(item) => item.and_then(|s| serde_json::to_value(s).ok()),
        Err(error) => {
            log::error!("Failed to settle JBots task: {error}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(owner: &str, worker: &str, turn: &str, version: u64) -> Snapshot {
        Snapshot {
            owner: owner.into(),
            worker_id: worker.into(),
            workspace_id: "workspace".into(),
            turn_id: turn.into(),
            title: format!("title {version}"),
            task: "task".into(),
            version,
            status: State::Running,
            updated_at: 0,
        }
    }

    #[test]
    fn restart_interrupts_running_without_changing_terminal_tasks() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("tasks.json");
        let mut db = Registry::load(path.clone()).unwrap();
        let alice = ("alice".into(), "task".into());
        let bob = ("bob".into(), "task".into());
        db.put(alice.clone(), snapshot("alice", "a", "first", 1)).unwrap();
        db.put(bob.clone(), snapshot("bob", "b", "second", 1)).unwrap();
        db.finish("b", "second", State::Completed).unwrap();
        let restarted = Registry::load(path.clone()).unwrap();
        assert_eq!(restarted.tasks[&alice].status, State::Interrupted);
        assert_eq!(restarted.tasks[&bob].status, State::Completed);
        let json = serde_json::to_value(&restarted.tasks[&alice]).unwrap();
        assert_eq!(json["owner"], "alice");
        assert_eq!(json["workerId"], "a");
        assert_eq!(json["workspaceId"], "workspace");
        assert_eq!(json["turnId"], "first");
        assert_eq!(json["title"], "title 1");
        assert_eq!(json["task"], "task");
        assert_eq!(json["version"], 1);
        assert_eq!(json["status"], "interrupted");
        assert!(json["updatedAt"].as_i64().unwrap() > 0);
        let persisted: Vec<Snapshot> = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert!(persisted.iter().any(|s| s.status == State::Interrupted));
    }

    #[test]
    fn reservations_scope_by_owner_and_stale_completions_do_not_touch_revision() {
        let root = tempfile::tempdir().unwrap();
        let mut db = Registry::load(root.path().join("tasks.json")).unwrap();
        let key = ("alice".into(), "task".into());
        assert!(db.reserve(key.clone(), Action::Create, 0).is_ok());
        assert!(db.reserve(key.clone(), Action::Create, 0).is_err());
        assert!(db.reserve(("bob".into(), "task".into()), Action::Create, 0).is_ok());
        db.put(key.clone(), snapshot("alice", "a", "old", 1)).unwrap();
        db.pending.remove(&key);
        assert!(db.reserve(key.clone(), Action::Revise, 1).is_ok());
        db.put(key.clone(), snapshot("alice", "a", "new", 2)).unwrap();
        assert!(db.finish("a", "old", State::Failed).unwrap().is_none());
        let item = db.finish("a", "new", State::Completed).unwrap().unwrap();
        assert_eq!(item.title, "title 2");
        assert_eq!(item.version, 2);
        assert!(db.finish("a", "new", State::Cancelled).unwrap().is_none());
        assert_eq!(db.tasks[&key].status, State::Completed);
    }

    #[test]
    fn publishes_saved_transitions_but_not_stale_completions() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("tasks.json");
        let mut db = Registry::load(path.clone()).unwrap();
        let worker = uuid::Uuid::new_v4().to_string();
        let key = ("alice".into(), "task".into());
        let mut events = crate::agentic::subscribe_jbots_tasks();
        db.put(key, snapshot("alice", &worker, "current", 1)).unwrap();
        assert!(db.finish(&worker, "stale", State::Failed).unwrap().is_none());
        Registry::load(path).unwrap();

        let mut statuses = Vec::new();
        while let Ok(event) = events.try_recv() {
            if event["workerId"].as_str() == Some(worker.as_str()) {
                statuses.push(event["status"].as_str().unwrap().to_owned());
            }
        }
        assert_eq!(statuses, ["running", "interrupted"]);
    }

    #[test]
    fn cancellation_advances_the_version_only_when_confirmed() {
        let root = tempfile::tempdir().unwrap();
        let mut db = Registry::load(root.path().join("tasks.json")).unwrap();
        let key = ("alice".into(), "task".into());
        db.put(key.clone(), snapshot("alice", "a", "turn", 1)).unwrap();
        db.reserve(key.clone(), Action::Cancel, 1).unwrap();
        assert_eq!(db.tasks[&key].status, State::Running);
        assert_eq!(db.tasks[&key].version, 1);
        let item = db.finish("a", "turn", State::Cancelled).unwrap().unwrap();
        assert_eq!(item.version, 2);
        assert_eq!(item.status, State::Cancelled);
        assert!(db.finish("a", "turn", State::Completed).unwrap().is_none());
    }
}
