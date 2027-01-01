use super::*;
use fs2::FileExt;
use rusqlite::{Connection, OptionalExtension};
use std::{fs, path::Path, sync::Mutex};

const SCHEMA: i64 = 1;

#[derive(Default, Serialize, Deserialize)]
pub(super) struct State {
    pub teams: BTreeMap<String, TeamRecord>,
    pub receipts: BTreeMap<String, SavedReceipt>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct TeamRecord {
    pub view: TeamView,
    pub former: BTreeMap<String, SessionRole>,
    #[serde(default)]
    pub member_revisions: BTreeMap<String, u64>,
    #[serde(default)]
    pub lead_notices: BTreeMap<String, u64>,
    #[serde(default)]
    pub notice_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_wake: Option<super::host::LeadWake>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct SavedReceipt {
    pub request: serde_json::Value,
    pub result: MutationReceipt,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_object_ids: Option<Vec<String>>,
}

pub(super) struct Store {
    db: Mutex<Connection>,
    // The OS releases this on crash. No other process may run this outbox.
    _owner: fs::File,
}

fn storage(error: impl std::fmt::Display) -> TeamError {
    TeamError::Storage(error.to_string())
}

impl Store {
    pub fn open(directory: &Path) -> TeamResult<Self> {
        fs::create_dir_all(directory).map_err(storage)?;
        let owner = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(directory.join("team-runtime.lock"))
            .map_err(storage)?;
        FileExt::try_lock_exclusive(&owner).map_err(storage)?;
        let db = Connection::open(directory.join("teams.sqlite3")).map_err(storage)?;
        db.execute_batch(
            "PRAGMA synchronous = FULL;
             CREATE TABLE IF NOT EXISTS team_snapshot (
                id INTEGER PRIMARY KEY CHECK (id = 1), schema_version INTEGER NOT NULL,
                contents TEXT NOT NULL
             );",
        )
        .map_err(storage)?;
        Self::load(&db)?;
        Ok(Self {
            db: Mutex::new(db),
            _owner: owner,
        })
    }

    fn load(db: &Connection) -> TeamResult<State> {
        let row = db
            .query_row(
                "SELECT schema_version, contents FROM team_snapshot WHERE id = 1",
                [],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(storage)?;
        match row {
            None => Ok(State::default()),
            Some((SCHEMA, json)) => {
                let mut state: State = serde_json::from_str(&json).map_err(storage)?;
                for record in state.teams.values_mut() {
                    // Legacy snapshots have no member history. Use the loaded
                    // revision as a baseline, then persist it on the next write.
                    for id in record.view.members.keys() {
                        record
                            .member_revisions
                            .entry(id.clone())
                            .or_insert(record.view.revision);
                    }
                }
                Ok(state)
            }
            Some(_) => Err(TeamError::Unavailable("unknown team store schema")),
        }
    }

    // Project navigation reads only locator fields, not member/task/receipt DTOs.
    pub fn project_team(
        &self,
        owner: &str,
        workspace: &str,
    ) -> TeamResult<Option<(ProjectKey, TeamProjectLookup)>> {
        let db = self.db.lock().map_err(storage)?;
        let mut statement = db
            .prepare_cached(
                "SELECT t.value ->> '$.view.project.repoIdentity',
                    t.value ->> '$.view.id', t.value ->> '$.view.lead.sessionId',
                    (SELECT json_group_object(m.value ->> '$.binding.sessionId',
                        json_object('id', m.key, 'name', m.value ->> '$.name'))
                     FROM json_each(t.value, '$.view.members') AS m)
             FROM team_snapshot AS s, json_each(s.contents, '$.teams') AS t
             WHERE s.id = 1 AND t.value ->> '$.view.dissolved' = 0
               AND t.value ->> '$.view.project.ownerRuntimeId' = ?1
               AND t.value ->> '$.view.project.canonicalWorkspaceId' = ?2
             LIMIT 2",
            )
            .map_err(storage)?;
        let mut rows = statement.query([owner, workspace]).map_err(storage)?;
        let Some(row) = rows.next().map_err(storage)? else {
            return Ok(None);
        };
        let key = ProjectKey {
            owner_runtime_id: owner.to_owned(),
            canonical_workspace_id: workspace.to_owned(),
            repo_identity: row.get(0).map_err(storage)?,
        };
        let lookup = TeamProjectLookup {
            team_id: row.get(1).map_err(storage)?,
            lead_session_id: row.get(2).map_err(storage)?,
            member_sessions: serde_json::from_str(&row.get::<_, String>(3).map_err(storage)?)
                .map_err(storage)?,
        };
        if rows.next().map_err(storage)?.is_some() {
            return Err(TeamError::Conflict(
                "multiple active teams for this project",
            ));
        }
        Ok(Some((key, lookup)))
    }

    pub fn read<T>(&self, f: impl FnOnce(&State) -> TeamResult<T>) -> TeamResult<T> {
        let db = self.db.lock().map_err(storage)?;
        f(&Self::load(&db)?)
    }

    pub fn update<T>(&self, f: impl FnOnce(&mut State) -> TeamResult<T>) -> TeamResult<T> {
        let mut db = self.db.lock().map_err(storage)?;
        let tx = db.transaction().map_err(storage)?;
        let mut state = Self::load(&tx)?;
        let result = f(&mut state)?;
        let contents = serde_json::to_string(&state).map_err(storage)?;
        tx.execute(
            "INSERT INTO team_snapshot VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET contents = excluded.contents",
            rusqlite::params![SCHEMA, contents],
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
        Ok(result)
    }
}
