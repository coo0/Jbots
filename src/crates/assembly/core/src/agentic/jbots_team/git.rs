//! Native TeamGitPort. Only authenticated host code may register a project,
//! seal delivery evidence, or resolve execution paths.

use super::{
    Approval, CommitReceipt, DeliveryEvidence, ProjectKey, TaskExecution, TaskKind, TaskState,
    TeamError, TeamGitPort, TeamResult, WorktreeRef,
};
#[path = "evidence.rs"]
mod evidence;
#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
#[path = "../jbots_team_git/native_tests.rs"]
mod native_tests;

use crate::agentic::jbots_team_git as git;
use crate::service::git::GitService;
use async_trait::async_trait;
use fs2::FileExt;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
};

/// The guard must prevent other Git clients, editors, task processes and hooks
/// from mutating the protected repository state outside the operation. A UI
/// mutex or git index.lock alone is not such a guard. The provider also vouches
/// for Git config, hooks and process supervision for this checkout.
type AcquireLease = dyn Fn() -> TeamResult<Box<dyn Send>> + Send + Sync;

#[derive(Clone)]
struct LocalProject {
    checkout: PathBuf,
    common_git_dir: PathBuf,
    verified: bool,
    publish_lease: Option<Arc<AcquireLease>>,
}

impl LocalProject {
    fn acquire_publish_lease(&self) -> TeamResult<Box<dyn Send>> {
        self.publish_lease.as_ref().ok_or(TeamError::Unavailable(
            "Team automatic integration requires enforced repository writer exclusion",
        ))?()
    }
}

#[derive(Clone)]
pub struct NativeGit {
    trees: PathBuf,
    db: Arc<Mutex<Connection>>,
    projects: Arc<RwLock<BTreeMap<ProjectKey, LocalProject>>>,
    serial: Arc<tokio::sync::Mutex<()>>,
    _owner: Arc<fs::File>,
}

#[derive(Default, Serialize, Deserialize)]
struct Journal {
    tasks: BTreeMap<String, OwnedTask>,
    operations: BTreeMap<String, git::Record>,
    // A local-only handoff is not a publish intent. A later upgrade to a host
    // with a writer lease must never silently publish the same approval.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    manual_reviews: BTreeMap<String, Approval>,
}

#[derive(Serialize, Deserialize)]
struct OwnedTask {
    project: ProjectKey,
    plan: git::TreePlan,
    source: Option<git::TaskTree>,
    deliveries: BTreeMap<u64, git::Delivery>,
    candidate: Option<Candidate>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Candidate {
    operation: String,
    plan: git::TreePlan,
    tree: Option<git::TaskTree>,
    commit_started: bool,
    commit: Option<String>,
}

impl NativeGit {
    pub fn open(private_dir: &Path) -> TeamResult<Self> {
        fs::create_dir_all(private_dir).map_err(storage)?;
        let root = fs::canonicalize(private_dir).map_err(storage)?;
        let trees = root.join("team-git-worktrees");
        fs::create_dir_all(&trees).map_err(storage)?;
        if fs::canonicalize(&trees).map_err(storage)? != trees {
            return Err(TeamError::Denied(
                "team Git worktree directory was redirected",
            ));
        }
        let owner = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join("team-git.lock"))
            .map_err(storage)?;
        FileExt::try_lock_exclusive(&owner).map_err(storage)?;
        let db = Connection::open(root.join("team-git.sqlite3")).map_err(storage)?;
        db.execute_batch("PRAGMA synchronous = FULL;
            CREATE TABLE IF NOT EXISTS team_git_journal (
                id INTEGER PRIMARY KEY CHECK (id = 1), schema_version INTEGER NOT NULL, contents TEXT NOT NULL
            );").map_err(storage)?;
        Self::load(&db)?;
        Ok(Self {
            trees,
            db: Arc::new(Mutex::new(db)),
            projects: Arc::new(RwLock::new(BTreeMap::new())),
            serial: Arc::new(tokio::sync::Mutex::new(())),
            _owner: Arc::new(owner),
        })
    }

    /// Register only an owner-resolved native checkout (never an SSH/container
    /// path or a controller guess). Re-register on process start before recovery.
    pub async fn register_local_project(
        &self,
        project: ProjectKey,
        checkout: &Path,
        acquire_lease: impl Fn() -> TeamResult<Box<dyn Send>> + Send + Sync + 'static,
    ) -> TeamResult<()> {
        self.register(project, checkout, Some(Arc::new(acquire_lease)))
            .await
    }

    /// Register a checkout for isolated task work only. This grants no right
    /// to publish into the primary checkout or remove post-publication data.
    pub async fn register_local_checkout(
        &self,
        project: ProjectKey,
        checkout: &Path,
    ) -> TeamResult<()> {
        self.register(project, checkout, None).await
    }

    async fn register(
        &self,
        project: ProjectKey,
        checkout: &Path,
        publish_lease: Option<Arc<AcquireLease>>,
    ) -> TeamResult<()> {
        if project.owner_runtime_id.is_empty()
            || project.canonical_workspace_id.is_empty()
            || project.repo_identity.is_empty()
        {
            return Err(TeamError::Invalid("local project identity"));
        }
        let _serial = self.serial.lock().await;
        if let Some(old) = self.projects.write().map_err(storage)?.get_mut(&project) {
            old.verified = false;
        }
        let checkout = tokio::fs::canonicalize(checkout).await.map_err(adapter)?;
        let repo = GitService::resolve_worktree_repository(&checkout)
            .await
            .map_err(adapter)?;
        if repo.query_path != checkout
            || repo.common_git_dir.to_str() != Some(project.repo_identity.as_str())
            || !checkout.is_dir()
            || self.trees.starts_with(&checkout)
            || checkout.starts_with(&self.trees)
            || self.trees.starts_with(&repo.common_git_dir)
            || repo.common_git_dir.starts_with(&self.trees)
        {
            return Err(TeamError::Denied(
                "project is not the registered, separate local checkout",
            ));
        }
        let mut projects = self.projects.write().map_err(storage)?;
        if let Some(old) = projects.get_mut(&project) {
            if old.checkout != checkout || old.common_git_dir != repo.common_git_dir {
                return Err(TeamError::Conflict("local project Git identity changed"));
            }
            old.verified = true;
            if publish_lease.is_some() {
                old.publish_lease = publish_lease;
            }
        } else {
            projects.insert(
                project,
                LocalProject {
                    checkout,
                    common_git_dir: repo.common_git_dir,
                    verified: true,
                    publish_lease,
                },
            );
        }
        Ok(())
    }

    /// Resolve opaque worktree receipts at task admission. The admission owner
    /// must still enforce the attempt, scope, filesystem and tool sandbox.
    pub async fn execution_path(&self, execution: &TaskExecution) -> TeamResult<PathBuf> {
        if execution.task.spec.kind != TaskKind::Code
            || execution.task.turn_id.is_none()
            || !matches!(
                execution.task.state,
                TaskState::Starting | TaskState::Running
            )
        {
            return Err(TeamError::Denied("no active code execution ticket"));
        }
        let _serial = self.serial.lock().await;
        let project = self.project(&execution.project)?;
        let local = self.local(execution).await?;
        let tree = self.source(execution, &project)?;
        local.execution_path(&tree).await.map_err(git_error)
    }

    /// Called by the trusted report adapter while task writes are frozen. The
    /// outgoing evidence replaces caller-supplied handles and source digests.
    /// The current native provider has no verified artifact byte store.
    pub async fn seal_delivery(
        &self,
        execution: &TaskExecution,
        evidence: &DeliveryEvidence,
    ) -> TeamResult<DeliveryEvidence> {
        if execution.task.spec.kind != TaskKind::Code
            || !matches!(
                execution.task.state,
                TaskState::Starting | TaskState::Running | TaskState::Releasing
            )
        {
            return Err(TeamError::Conflict("no active code delivery"));
        }
        if !evidence.artifacts.is_empty() || evidence.artifact_digest.is_some() {
            return Err(TeamError::Unavailable("verified team artifact storage"));
        }
        let (owner, execution, evidence) = (self.clone(), execution.clone(), evidence.clone());
        tokio::spawn(async move {
            let _serial = owner.serial.lock().await;
            let project = owner.project(&execution.project)?;
            let local = owner.local(&execution).await?;
            let tree = owner.source(&execution, &project)?;
            owner.verify_report_scope(&execution, &tree)?;
            owner
                .seal_source(&execution, &evidence, &local, &tree)
                .await
        })
        .await
        .map_err(adapter)?
    }

    fn verify_report_scope(
        &self,
        execution: &TaskExecution,
        tree: &git::TaskTree,
    ) -> TeamResult<()> {
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        if crate::agentic::coordination::team_turn_scope(&execution.member.session_id).is_some_and(
            |scope| {
                execution
                    .task
                    .turn_id
                    .as_deref()
                    .is_some_and(|turn| scope.authorizes(turn))
                    && scope.execution.project == execution.project
                    && scope.execution.team_id == execution.team_id
                    && scope.execution.task.id == execution.task.id
                    && scope.execution.task.attempt == execution.task.attempt
                    && scope.execution.task.spec == execution.task.spec
                    && scope.workspace.root == tree.plan.path
            },
        ) {
            return Ok(());
        }
        let _ = (execution, tree);
        Err(TeamError::Denied("isolated Team report turn required"))
    }

    async fn seal_source(
        &self,
        execution: &TaskExecution,
        evidence: &DeliveryEvidence,
        local: &git::LocalWorktrees,
        tree: &git::TaskTree,
    ) -> TeamResult<DeliveryEvidence> {
        let version = execution
            .task
            .deliveries
            .last()
            .map_or(Some(1), |previous| previous.version.checked_add(1))
            .ok_or(TeamError::Invalid("delivery version overflow"))?;
        let key = task_key(execution);
        let sealed = self.read(|state| {
            let task = state
                .tasks
                .get(&key)
                .ok_or(TeamError::NotFound("owned worktree"))?;
            Ok(task.deliveries.contains_key(&version))
        })?;
        let scope = execution.task.spec.scope.iter().cloned().collect();
        let attempt = execution.task.attempt;
        let artifacts = format!("{:x}", Sha256::digest(b"[]"));
        let delivery = if sealed {
            local
                .capture(tree, attempt, version, &scope, artifacts)
                .await
        } else {
            local.seal(tree, attempt, version, &scope, artifacts).await
        }
        .map_err(git_error)?;
        let digest = source_digest(&delivery)?;
        self.update(|state| {
            let deliveries = &mut state
                .tasks
                .get_mut(&key)
                .ok_or(TeamError::NotFound("owned worktree"))?
                .deliveries;
            if deliveries.get(&version).is_some_and(|old| old != &delivery) {
                return Err(TeamError::Conflict("delivery version already sealed"));
            }
            deliveries.insert(version, delivery);
            Ok(())
        })?;
        let mut result = evidence.clone();
        result.change_ref = Some(format!("team-git:{key}:{version}"));
        result.source_digest = Some(digest);
        Ok(result)
    }

    fn project(&self, key: &ProjectKey) -> TeamResult<LocalProject> {
        self.projects
            .read()
            .map_err(storage)?
            .get(key)
            .filter(|project| project.verified)
            .cloned()
            .ok_or(TeamError::Unavailable(
                "local team Git project is not registered",
            ))
    }

    async fn local(&self, run: &TaskExecution) -> TeamResult<git::LocalWorktrees> {
        git::LocalWorktrees::open(&self.trees, &run.project.owner_runtime_id)
            .await
            .map_err(git_error)
    }

    fn source(&self, run: &TaskExecution, project: &LocalProject) -> TeamResult<git::TaskTree> {
        check_code_scope(run)?;
        self.read(|state| {
            let task = state
                .tasks
                .get(&task_key(run))
                .ok_or(TeamError::NotFound("owned worktree"))?;
            verify_owner(task, run, project)?;
            let tree = task
                .source
                .as_ref()
                .ok_or(TeamError::NotFound("worktree creation receipt"))?;
            if run.task.worktree.as_ref() != Some(&tree_ref(tree)?) {
                return Err(TeamError::Denied(
                    "worktree receipt does not belong to this task",
                ));
            }
            Ok(tree.clone())
        })
    }

    fn load(db: &Connection) -> TeamResult<Journal> {
        let row = db
            .query_row(
                "SELECT schema_version, contents FROM team_git_journal WHERE id = 1",
                [],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(storage)?;
        match row {
            None => Ok(Journal::default()),
            Some((1, contents)) => serde_json::from_str(&contents).map_err(storage),
            Some(_) => Err(TeamError::Unavailable("unknown team Git journal schema")),
        }
    }

    fn read<T>(&self, read: impl FnOnce(&Journal) -> TeamResult<T>) -> TeamResult<T> {
        let db = self.db.lock().map_err(storage)?;
        read(&Self::load(&db)?)
    }

    fn update<T>(&self, change: impl FnOnce(&mut Journal) -> TeamResult<T>) -> TeamResult<T> {
        let mut db = self.db.lock().map_err(storage)?;
        let tx = db.transaction().map_err(storage)?;
        let mut state = Self::load(&tx)?;
        let result = change(&mut state)?;
        tx.execute("INSERT INTO team_git_journal VALUES (1, 1, ?1) ON CONFLICT(id) DO UPDATE SET contents = excluded.contents",
            [serde_json::to_string(&state).map_err(storage)?]).map_err(storage)?;
        tx.commit().map_err(storage)?;
        Ok(result)
    }
}

#[async_trait]
impl TeamGitPort for NativeGit {
    fn supports(&self, project: &ProjectKey) -> bool {
        self.project(project).is_ok()
    }

    async fn prepare(&self, operation_id: &str, run: &TaskExecution) -> TeamResult<WorktreeRef> {
        let (owner, op, run) = (self.clone(), operation_id.to_owned(), run.clone());
        tokio::spawn(async move { owner.prepare_native(&op, &run).await })
            .await
            .map_err(adapter)?
    }

    async fn integrate(
        &self,
        operation_id: &str,
        run: &TaskExecution,
        approval: &Approval,
    ) -> TeamResult<CommitReceipt> {
        let (owner, op, run, approval) = (
            self.clone(),
            operation_id.to_owned(),
            run.clone(),
            approval.clone(),
        );
        tokio::spawn(async move { owner.integrate_native(&op, &run, &approval).await })
            .await
            .map_err(adapter)?
    }

    async fn cleanup(
        &self,
        operation_id: &str,
        run: &TaskExecution,
        commit: &CommitReceipt,
    ) -> TeamResult<()> {
        let (owner, op, run, commit) = (
            self.clone(),
            operation_id.to_owned(),
            run.clone(),
            commit.clone(),
        );
        tokio::spawn(async move { owner.cleanup_native(&op, &run, &commit).await })
            .await
            .map_err(adapter)?
    }
}

impl NativeGit {
    // An interrupted caller drops only the JoinHandle, not the worker or its
    // writer lease. TeamService can reconcile by operation ID on its next drive.
    async fn prepare_native(
        &self,
        operation_id: &str,
        run: &TaskExecution,
    ) -> TeamResult<WorktreeRef> {
        if operation_id.is_empty()
            || run.task.state != TaskState::Preparing
            || run.task.spec.kind != TaskKind::Code
        {
            return Err(TeamError::Invalid("code task preparation intent"));
        }
        check_code_scope(run)?;
        let _serial = self.serial.lock().await;
        let project = self.project(&run.project)?;
        let local = self.local(run).await?;
        let key = task_key(run);
        if let Some(tree) = self.read(|state| {
            state
                .tasks
                .get(&key)
                .map(|task| {
                    verify_owner(task, run, &project)?;
                    Ok(task.source.clone())
                })
                .transpose()
                .map(Option::flatten)
        })? {
            local.execution_path(&tree).await.map_err(git_error)?;
            return tree_ref(&tree);
        }
        let plan =
            match self.read(|state| Ok(state.tasks.get(&key).map(|task| task.plan.clone())))? {
                Some(plan) => plan,
                None => {
                    let plan = local
                        .plan(&project.checkout, &run.team_id, &run.task.id)
                        .await
                        .map_err(git_error)?;
                    if plan.repository.common_git_dir != project.common_git_dir {
                        return Err(TeamError::Conflict("repository identity changed"));
                    }
                    self.update(|state| {
                        state.tasks.insert(
                            key.clone(),
                            OwnedTask {
                                project: run.project.clone(),
                                plan: plan.clone(),
                                source: None,
                                deliveries: BTreeMap::new(),
                                candidate: None,
                            },
                        );
                        Ok(())
                    })?;
                    plan
                }
            };
        let tree = local.recover_creation(&plan).await.map_err(git_error)?;
        self.update(|state| {
            state
                .tasks
                .get_mut(&key)
                .ok_or(TeamError::NotFound("owned worktree"))?
                .source = Some(tree.clone());
            Ok(())
        })?;
        tree_ref(&tree)
    }

    async fn integrate_native(
        &self,
        operation_id: &str,
        run: &TaskExecution,
        approval: &Approval,
    ) -> TeamResult<CommitReceipt> {
        if run.task.state != TaskState::Integrating
            || run.task.spec.kind != TaskKind::Code
            || operation_id.trim().is_empty()
            || approval.id.trim().is_empty()
            || approval.actor_id.trim().is_empty()
        {
            return Err(TeamError::Denied("no durable approved integration intent"));
        }
        let delivery = run
            .task
            .deliveries
            .last()
            .filter(|d| {
                d.version == approval.version
                    && d.attempt == run.task.attempt
                    && d.approval.as_ref() == Some(approval)
                    && d.review.as_ref().is_some_and(|r| r.passed)
            })
            .ok_or(TeamError::Denied(
                "approval is not for the current reviewed delivery",
            ))?;
        let _serial = self.serial.lock().await;
        let project = self.project(&run.project)?;
        let key = task_key(run);
        let tree = self.source(run, &project)?;
        let (sealed, manual) = self.read(|state| {
            let previous = state.manual_reviews.get(operation_id);
            if previous.is_some_and(|old| old != approval)
                || (previous.is_none()
                    && state.manual_reviews.values().any(|old| old.id == approval.id))
            {
                return Err(TeamError::Conflict("manual review receipt changed"));
            }
            let manual = previous.is_some() || project.publish_lease.is_none();
            if manual
                && (state.operations.contains_key(operation_id)
                    || state.tasks.get(&key).is_some_and(|task| task.candidate.is_some())
                    || state.operations.values().any(|op| {
                        op.request.approval.id == approval.id || op.request.delivery.tree == tree
                    }))
            {
                return Err(TeamError::Conflict(
                    "existing publication requires guarded recovery, not a manual candidate",
                ));
            }
            let sealed = state
                .tasks
                .get(&key)
                .and_then(|task| task.deliveries.get(&approval.version))
                .cloned()
                .ok_or(TeamError::Denied("delivery was not sealed by the Git owner"))?;
            Ok((sealed, manual))
        })?;
        let digest = source_digest(&sealed)?;
        if sealed.tree != tree
            || sealed.version != approval.version
            || sealed.attempt != delivery.attempt
            || digest != approval.source_digest
            || delivery.evidence.source_digest.as_deref() != Some(digest.as_str())
            || delivery.evidence.change_ref.as_deref()
                != Some(format!("team-git:{key}:{}", approval.version).as_str())
            || approval.artifact_digest.is_some()
            || !delivery.evidence.artifacts.is_empty()
            || delivery.evidence.artifact_digest.is_some()
            || !sealed
                .changes
                .iter()
                .all(|change| run.task.spec.scope.contains(&change.path))
        {
            return Err(TeamError::Denied(
                "sealed delivery differs from user approval",
            ));
        }
        if manual {
            // The retained detached HEAD already pins the sealed object. Do not
            // create even a side ref in the shared repository without a lease.
            // Re-read the entire base..source manifest (not just HEAD^, since
            // rework can span several commits) before showing the reference.
            let scope = run.task.spec.scope.iter().cloned().collect();
            let actual = self
                .local(run)
                .await?
                .capture(
                    &tree,
                    delivery.attempt,
                    approval.version,
                    &scope,
                    sealed.artifact_digest.clone(),
                )
                .await
                .map_err(git_error)?;
            if actual != sealed {
                return Err(TeamError::Conflict("manual candidate changed after approval"));
            }
            self.update(|state| {
                state.manual_reviews.insert(operation_id.to_owned(), approval.clone());
                Ok(())
            })?;
            return Err(TeamError::Adapter(format!(
                "Manual review only (writer exclusion was unavailable); no automatic integration into the primary checkout. Review the retained isolated candidate with git diff {}..{}",
                tree.plan.base, sealed.source_commit
            )));
        }
        let lease = project.acquire_publish_lease()?;
        let request = git::Request {
            operation_id: operation_id.into(),
            lead_epoch: run.lead.epoch,
            branch: tree.plan.branch.clone(),
            approval: git::Approval {
                id: approval.id.clone(),
                actor: approval.actor_id.clone(),
                delivery: sealed.clone(),
            },
            delivery: sealed,
        };
        // Keep the actual host guard in this stack frame. The port references a
        // separate capability witness so a Send (not Sync) guard stays usable.
        let port = NativeOperation {
            owner: self,
            local: self.local(run).await?,
            key,
            request: &request,
        };
        let outcome = git::integrate(&port, &request).await.map_err(git_error)?;
        drop(lease);
        let commit_id = match outcome {
            git::Outcome::Complete { commit }
            | git::Outcome::CommittedPendingCleanup { commit, .. } => commit,
        };
        Ok(CommitReceipt {
            commit_id,
            parent_id: tree.plan.base,
            source_digest: digest,
        })
    }

    async fn cleanup_native(
        &self,
        operation_id: &str,
        run: &TaskExecution,
        commit: &CommitReceipt,
    ) -> TeamResult<()> {
        if run.task.state != TaskState::Cleaning
            || run.task.commit.as_ref() != Some(commit)
            || operation_id.is_empty()
        {
            return Err(TeamError::Denied(
                "no durable team commit receipt for cleanup",
            ));
        }
        let _serial = self.serial.lock().await;
        let project = self.project(&run.project)?;
        let _lease = project.acquire_publish_lease()?;
        let tree = self.source(run, &project)?;
        let key = task_key(run);
        let (record, candidate) = self.read(|state| {
            let candidate = state
                .tasks
                .get(&key)
                .and_then(|task| task.candidate.clone())
                .ok_or(TeamError::NotFound("candidate allocation"))?;
            let record = state
                .operations
                .get(&candidate.operation)
                .cloned()
                .ok_or(TeamError::NotFound("Git integration record"))?;
            Ok((record, candidate))
        })?;
        if record.request.delivery.tree != tree
            || record.before.head != commit.parent_id
            || source_digest(&record.request.delivery)? != commit.source_digest
            || candidate.commit.as_ref() != Some(&commit.commit_id)
        {
            return Err(TeamError::Conflict("team and Git commit receipts differ"));
        }
        match &record.phase {
            git::Phase::Cleaned { commit: id } if id == &commit.commit_id => return Ok(()),
            git::Phase::Committed { commit: id } if id == &commit.commit_id => {}
            _ => return Err(TeamError::Conflict("Git commit was not verified")),
        }
        let local = self.local(run).await?;
        local.archive_delivery(&record).await.map_err(git_error)?;
        local
            .remove_candidate(
                &record,
                candidate
                    .tree
                    .as_ref()
                    .ok_or(TeamError::NotFound("candidate worktree"))?,
            )
            .await
            .map_err(git_error)?;
        local.remove_verified(&record).await.map_err(git_error)?;
        let cleaned = git::Record {
            phase: git::Phase::Cleaned {
                commit: commit.commit_id.clone(),
            },
            ..record.clone()
        };
        self.save(Some(&record), &cleaned).map_err(git_error)
    }
}

impl NativeGit {
    fn save(&self, previous: Option<&git::Record>, next: &git::Record) -> git::Result<()> {
        self.update(|state| {
            let operation_id = &next.request.operation_id;
            if state.operations.get(operation_id) != previous {
                return Err(TeamError::Conflict("Git journal compare-and-swap failed"));
            }
            if previous.is_none()
                && state.operations.values().any(|record| {
                    (record.request.delivery.tree.plan.repository.common_git_dir
                        == next.request.delivery.tree.plan.repository.common_git_dir
                        && matches!(
                            &record.phase,
                            git::Phase::Preparing
                                | git::Phase::Prepared { .. }
                                | git::Phase::Publishing { .. }
                        ))
                        || record.request.approval.id == next.request.approval.id
                })
            {
                return Err(TeamError::Conflict(
                    "repository busy or approval already consumed",
                ));
            }
            state.operations.insert(operation_id.clone(), next.clone());
            Ok(())
        })
        .map_err(port_error)
    }
}

struct NativeOperation<'a> {
    owner: &'a NativeGit,
    local: git::LocalWorktrees,
    key: String,
    request: &'a git::Request,
}

#[async_trait]
impl git::IntegrationPort for NativeOperation<'_> {
    async fn require_write_lease(&self, repository: &git::Repository) -> git::Result<()> {
        if repository == &self.request.delivery.tree.plan.repository {
            Ok(())
        } else {
            Err(git::Error::Refused(
                "writer lease belongs to another repository",
            ))
        }
    }
    async fn authorize(&self, request: &git::Request) -> git::Result<()> {
        if request == self.request {
            Ok(())
        } else {
            Err(git::Error::Refused("integration intent changed"))
        }
    }
    async fn load(&self, request: &git::Request) -> git::Result<Option<git::Record>> {
        self.owner
            .read(|state| Ok(state.operations.get(&request.operation_id).cloned()))
            .map_err(port_error)
    }
    async fn save(&self, previous: Option<&git::Record>, next: &git::Record) -> git::Result<()> {
        self.owner.save(previous, next)
    }
    async fn snapshot(&self, request: &git::Request) -> git::Result<git::Snapshot> {
        let repo = &request.delivery.tree.plan.repository;
        let actual = GitService::resolve_worktree_repository(&repo.checkout)
            .await
            .map_err(|error| git::Error::Provider(error.to_string()))?;
        if actual.query_path != repo.checkout || actual.common_git_dir != repo.common_git_dir {
            return Err(git::Error::Refused(
                "repository identity changed before snapshot",
            ));
        }
        git::snapshot(request).await
    }

    async fn candidate(&self, record: &git::Record) -> git::Result<String> {
        let registered = self
            .owner
            .read(|state| {
                Ok(state
                    .tasks
                    .get(&self.key)
                    .and_then(|task| task.candidate.clone()))
            })
            .map_err(port_error)?;
        let mut current = if let Some(current) = registered {
            current
        } else {
            let input = &record.request.delivery.tree.plan;
            let plan = self
                .local
                .plan(&input.repository.checkout, &input.team_id, &input.task_id)
                .await?;
            if plan.base != record.before.head
                || plan.branch != record.before.branch
                || plan.repository != input.repository
            {
                return Err(git::Error::Refused("candidate target moved"));
            }
            let candidate = Candidate {
                operation: record.request.operation_id.clone(),
                plan,
                tree: None,
                commit_started: false,
                commit: None,
            };
            self.save_candidate(&candidate)?;
            candidate
        };
        if current.operation != record.request.operation_id {
            return Err(git::Error::Recovery(
                "candidate belongs to a different operation",
            ));
        }
        if let Some(commit) = current.commit {
            return Ok(commit);
        }
        if current.commit_started {
            return Err(git::Error::Recovery(
                "candidate hook or commit result uncertain; retained checkout",
            ));
        }
        let tree = match &current.tree {
            Some(tree) => tree.clone(),
            None => self.local.recover_creation(&current.plan).await?,
        };
        current.tree = Some(tree.clone());
        current.commit_started = true;
        self.save_candidate(&current)?;
        let commit = self.local.make_candidate(self, record, &tree).await?;
        current.commit = Some(commit.clone());
        self.save_candidate(&current)?;
        Ok(commit)
    }

    async fn inspect(
        &self,
        repo: &git::Repository,
        commit: &str,
    ) -> git::Result<git::CommitEvidence> {
        self.local.inspect(repo, commit).await
    }
    async fn publish(&self, record: &git::Record, commit: &str) -> git::Result<()> {
        self.local.publish_candidate(self, record, commit).await
    }
    async fn cleanup(&self, _: &git::Record) -> git::Result<()> {
        Err(git::Error::Recovery(
            "waiting for the durable team commit receipt before cleanup",
        ))
    }
}

impl NativeOperation<'_> {
    fn save_candidate(&self, candidate: &Candidate) -> git::Result<()> {
        self.owner
            .update(|state| {
                state
                    .tasks
                    .get_mut(&self.key)
                    .ok_or(TeamError::NotFound("owned task"))?
                    .candidate = Some(candidate.clone());
                Ok(())
            })
            .map_err(port_error)
    }
}

// Keep team policy out of code deliveries, including file/directory collisions.
// Unrelated project documents remain covered by the ordinary Git fingerprint.
fn check_code_scope(run: &TaskExecution) -> TeamResult<()> {
    for path in &run.task.spec.scope {
        let mut parts = path.split('/');
        if parts.next().is_some_and(|p| p.eq_ignore_ascii_case(".jbots"))
            && parts.next().is_none_or(|p| p.eq_ignore_ascii_case("team"))
        {
            return Err(TeamError::Denied("team documents are not code task paths"));
        }
    }
    Ok(())
}

fn verify_owner(task: &OwnedTask, run: &TaskExecution, project: &LocalProject) -> TeamResult<()> {
    if task.project != run.project
        || task.plan.team_id != run.team_id
        || task.plan.task_id != run.task.id
        || task.plan.repository.checkout != project.checkout
        || task.plan.repository.common_git_dir != project.common_git_dir
    {
        return Err(TeamError::Denied(
            "stored worktree belongs to a different project or task",
        ));
    }
    Ok(())
}
fn task_key(run: &TaskExecution) -> String {
    format!("{}:{}", run.team_id, run.task.id)
}
fn tree_ref(tree: &git::TaskTree) -> TeamResult<WorktreeRef> {
    let handle = tree
        .plan
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(TeamError::Invalid("managed worktree handle"))?;
    Ok(WorktreeRef {
        handle: handle.into(),
        baseline_ref: tree.plan.base.clone(),
    })
}
fn source_digest(delivery: &git::Delivery) -> TeamResult<String> {
    let bytes = serde_json::to_vec(delivery).map_err(storage)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}
fn storage(error: impl std::fmt::Display) -> TeamError {
    TeamError::Storage(error.to_string())
}
fn adapter(error: impl std::fmt::Display) -> TeamError {
    TeamError::Adapter(error.to_string())
}
fn port_error(error: TeamError) -> git::Error {
    git::Error::Provider(error.to_string())
}
fn git_error(error: git::Error) -> TeamError {
    match error {
        git::Error::Unsupported(reason) => TeamError::Unavailable(reason),
        git::Error::Refused(reason) => TeamError::Denied(reason),
        git::Error::Recovery(_) | git::Error::Provider(_) => adapter(error),
    }
}
