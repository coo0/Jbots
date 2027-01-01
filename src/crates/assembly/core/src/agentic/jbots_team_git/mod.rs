//! F02 Git orchestration; not an Agent tool or a source of user authorization.
//! The owning runtime supplies durable records, permission and Git write isolation.

mod local;
mod snapshot;
#[cfg(test)]
mod tests;

pub use local::LocalWorktrees;
use serde::{Deserialize, Serialize};
pub use snapshot::snapshot;
use std::{collections::BTreeSet, path::PathBuf, sync::LazyLock};

use super::keyed_lock::KeyedAsyncLock;

static REPOSITORIES: LazyLock<KeyedAsyncLock> = LazyLock::new(KeyedAsyncLock::default);

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("Unsupported team Git operation: {0}")]
    Unsupported(&'static str),
    #[error("Team Git request refused: {0}")]
    Refused(&'static str),
    #[error("Team Git needs recovery; retained all evidence: {0}")]
    Recovery(&'static str),
    #[error("Team Git provider failed: {0}")]
    Provider(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repository {
    pub owner_runtime: String,
    pub common_git_dir: PathBuf,
    pub checkout: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreePlan {
    pub repository: Repository,
    pub team_id: String,
    pub task_id: String,
    pub branch: String,
    pub base: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskTree {
    pub plan: TreePlan,
    pub admin_dir: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Change {
    pub path: String,
    pub before_mode: String,
    pub before_oid: String,
    pub after_mode: String,
    pub after_oid: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivery {
    pub tree: TaskTree,
    pub attempt: u64,
    pub version: u64,
    pub source_commit: String,
    /// Exact B → D manifest. V1 supports B = H only, with no user snapshot.
    pub changes: BTreeSet<Change>,
    /// Digest of the versioned artifact manifest, including the empty manifest.
    pub artifact_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub id: String,
    pub actor: String,
    /// Load only from the trusted user-acceptance store, never from tool arguments.
    pub delivery: Delivery,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub operation_id: String,
    pub lead_epoch: u64,
    pub delivery: Delivery,
    pub approval: Approval,
    pub branch: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub branch: String,
    pub head: String,
    /// Exact index entries/flags and working-file bytes/modes outside the approved paths.
    pub unrelated: String,
    /// Includes staged, unstaged, conflicted, untracked and ignored collisions,
    /// D/F aliases and disallowed filters, sparse/hidden index entries, etc.
    pub task_paths_clean: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitEvidence {
    pub parents: Vec<String>,
    pub changes: BTreeSet<Change>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    Preparing,
    Prepared { commit: String },
    Publishing { commit: String },
    Committed { commit: String },
    Cleaned { commit: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub schema: u32,
    pub request: Request,
    pub before: Snapshot,
    pub phase: Phase,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Complete { commit: String },
    CommittedPendingCleanup { commit: String, reason: Error },
}

/// Backend-only contract. Hold the execution/permission lease and repository
/// writer exclusion for the whole call (including hooks, cancellation and
/// readback). A process-local F02 lock alone is NOT exclusion from other Git
/// clients. Providers that cannot enforce this must refuse before writing.
/// Implementations must not push, nor expose these methods as tool capabilities.
#[async_trait::async_trait]
pub trait IntegrationPort: Sync {
    /// Assert that the owning runtime has an active writer lease covering this
    /// repository, its task/candidate worktrees and external writers. It must
    /// remain held across awaits and process/hook termination. No default grant.
    async fn require_write_lease(&self, _repository: &Repository) -> Result<()> {
        Err(Error::Unsupported("no enforced repository writer lease"))
    }
    /// Recheck lead epoch, current technically accepted attempt/version, trusted
    /// user receipt explicitly granting local commit, artifact bytes, member
    /// stopped/writes frozen, source identity, and platform permission.
    async fn authorize(&self, request: &Request) -> Result<()>;
    /// Operation lookup must survive restart. Keep the full record and reject
    /// unknown versions rather than deleting or silently resetting it.
    async fn load(&self, request: &Request) -> Result<Option<Record>>;
    /// Durable CAS, including unique approval consumption and an exclusive
    /// in-flight record per common Git directory (including other runtime processes).
    async fn save(&self, previous: Option<&Record>, next: &Record) -> Result<()>;
    async fn snapshot(&self, request: &Request) -> Result<Snapshot>;
    /// Build only in a managed candidate checkout/index. Run existing commit
    /// hooks, never skip them, retain/pin the candidate and reconcile by operation
    /// ID on retry; if hook execution or a write cannot be proven, stop for review.
    async fn candidate(&self, record: &Record) -> Result<String>;
    /// Independently read immutable commit objects, not candidate self-reports.
    async fn inspect(&self, repository: &Repository, commit: &str) -> Result<CommitEvidence>;
    /// Guarded compare-and-write of branch, task paths and index; verify the
    /// exact pre-state under the writer lease before any mutation. Preserve all
    /// unrelated state. On uncertainty retain evidence; never force/reset.
    async fn publish(&self, record: &Record, commit: &str) -> Result<()>;
    /// Idempotent removal of only registered, identity-verified resources with
    /// no unique data; runs only after the commit receipt is durable.
    async fn cleanup(&self, record: &Record) -> Result<()>;
}

/// Reuse the original approval on retry; a new operation ID cannot consume it.
/// Publishing is never replayed automatically after an ambiguous result.
pub async fn integrate(port: &impl IntegrationPort, request: &Request) -> Result<Outcome> {
    validate_request(request)?;
    let repo = &request.delivery.tree.plan.repository;
    let key = local::path_str(&repo.common_git_dir)?;
    let _lock = REPOSITORIES.lock(key).await;
    port.require_write_lease(repo).await?;
    let mut record = match port.load(request).await? {
        Some(record) if record.schema == 1 && &record.request == request => record,
        Some(_) => {
            return Err(Error::Refused(
                "operation, authority or record schema changed",
            ))
        }
        None => {
            port.authorize(request).await?;
            let before = port.snapshot(request).await?;
            if before.branch != request.branch
                || before.head != request.delivery.tree.plan.base
                || !before.task_paths_clean
                || before.unrelated.is_empty()
            {
                return Err(Error::Refused(
                    "target changed or task paths are not clean; review again",
                ));
            }
            let record = Record {
                schema: 1,
                request: request.clone(),
                before,
                phase: Phase::Preparing,
            };
            port.save(None, &record).await?;
            record
        }
    };

    if record.phase == Phase::Preparing {
        port.authorize(request).await?;
        if port.snapshot(request).await? != record.before {
            return Err(Error::Refused(
                "target state changed before candidate preparation",
            ));
        }
        let commit = port.candidate(&record).await?;
        verify_commit(port, &record, &commit).await?;
        advance(port, &mut record, Phase::Prepared { commit }).await?;
    }
    if let Phase::Prepared { commit } = record.phase.clone() {
        verify_commit(port, &record, &commit).await?;
        port.authorize(request).await?;
        if port.snapshot(request).await? != record.before {
            return Err(Error::Refused("target state changed before publish"));
        }
        advance(
            port,
            &mut record,
            Phase::Publishing {
                commit: commit.clone(),
            },
        )
        .await?;
        // The durable Publishing state precedes all observable publication writes.
        // Read back even if the provider reports failure (e.g. a lost response).
        let publish = port.publish(&record, &commit).await;
        if !published(port, &record, &commit).await? {
            return Err(publish
                .err()
                .unwrap_or(Error::Recovery("publication was not verified")));
        }
        advance(port, &mut record, Phase::Committed { commit }).await?;
    }
    if let Phase::Publishing { commit } = record.phase.clone() {
        if !published(port, &record, &commit).await? {
            return Err(Error::Recovery(
                "publication state is ambiguous; do not replay or reset",
            ));
        }
        advance(port, &mut record, Phase::Committed { commit }).await?;
    }
    if let Phase::Committed { commit } = record.phase.clone() {
        if let Err(reason) = port.cleanup(&record).await {
            return Ok(Outcome::CommittedPendingCleanup { commit, reason });
        }
        if let Err(reason) = advance(
            port,
            &mut record,
            Phase::Cleaned {
                commit: commit.clone(),
            },
        )
        .await
        {
            return Ok(Outcome::CommittedPendingCleanup { commit, reason });
        }
    }
    match record.phase {
        Phase::Cleaned { commit } => Ok(Outcome::Complete { commit }),
        _ => Err(Error::Recovery("unexpected Git journal state")),
    }
}

async fn advance(port: &impl IntegrationPort, record: &mut Record, phase: Phase) -> Result<()> {
    let next = Record {
        phase,
        ..record.clone()
    };
    port.save(Some(record), &next).await?;
    *record = next;
    Ok(())
}

async fn verify_commit(port: &impl IntegrationPort, record: &Record, commit: &str) -> Result<()> {
    if !oid(commit) || commit == record.before.head {
        return Err(Error::Refused("invalid candidate commit identity"));
    }
    let evidence = port
        .inspect(&record.request.delivery.tree.plan.repository, commit)
        .await?;
    if evidence.parents.len() != 1
        || evidence.parents[0] != record.before.head
        || evidence.changes != record.request.delivery.changes
    {
        return Err(Error::Refused(
            "candidate parent or complete change manifest differs",
        ));
    }
    Ok(())
}

async fn published(port: &impl IntegrationPort, record: &Record, commit: &str) -> Result<bool> {
    let after = port.snapshot(&record.request).await?;
    if after.head != commit
        || after.branch != record.before.branch
        || !after.task_paths_clean
        || after.unrelated != record.before.unrelated
    {
        return Ok(false);
    }
    verify_commit(port, record, commit).await?;
    Ok(true)
}

fn validate_request(request: &Request) -> Result<()> {
    let delivery = &request.delivery;
    if request.approval.delivery != *delivery
        || request.approval.id.trim().is_empty()
        || request.approval.actor.trim().is_empty()
        || request.operation_id.trim().is_empty()
        || delivery.attempt == 0
        || delivery.version == 0
        || delivery.changes.is_empty()
        || !oid(&delivery.tree.plan.base)
        || !oid(&delivery.source_commit)
        || !hex(&delivery.artifact_digest, 64)
        || !request.branch.starts_with("refs/heads/")
        || request.branch != delivery.tree.plan.branch
    {
        return Err(Error::Refused(
            "operation lacks exact versioned user approval",
        ));
    }
    validate_changes(&delivery.changes)
}

fn hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn oid(value: &str) -> bool {
    hex(value, 40) && value.bytes().any(|byte| byte != b'0')
}

fn validate_changes(changes: &BTreeSet<Change>) -> Result<()> {
    let mut seen = BTreeSet::new();
    for change in changes {
        let entry = |mode: &str, id: &str| match mode {
            "000000" => hex(id, 40) && id.bytes().all(|b| b == b'0'),
            "100644" | "100755" => oid(id),
            _ => false,
        };
        if !local::relative_path(&change.path)
            || !seen.insert(&change.path)
            || !entry(&change.before_mode, &change.before_oid)
            || !entry(&change.after_mode, &change.after_oid)
            || (&change.before_mode, &change.before_oid) == (&change.after_mode, &change.after_oid)
        {
            return Err(Error::Unsupported(
                "ambiguous path or unsupported Git entry; use manual integration",
            ));
        }
    }
    Ok(())
}
