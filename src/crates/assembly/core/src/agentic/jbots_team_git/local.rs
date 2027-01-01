use super::{
    oid, validate_changes, Change, CommitEvidence, Delivery, Error, Phase, Record, Repository,
    Result, TaskTree, TreePlan,
};
use crate::service::git::{execute_git_command, GitCommitParams, GitError, GitService};
use openbitfun_services_integrations::git::execute_git_readonly_command;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

/// Local Git adapter. Call only on the owning runtime under its task/sandbox
/// lease, with trusted Git configuration and a host-private managed root. Git
/// worktrees share refs/config and are not a tool permission boundary.
pub struct LocalWorktrees {
    managed_root: PathBuf,
    owner_runtime: String,
}

impl LocalWorktrees {
    pub async fn open(managed_root: &Path, owner_runtime: &str) -> Result<Self> {
        let managed_root = tokio::fs::canonicalize(managed_root)
            .await
            .map_err(io_error)?;
        path_str(&managed_root)?;
        if owner_runtime.is_empty() || !managed_root.is_dir() {
            return Err(Error::Refused("invalid runtime or managed root"));
        }
        Ok(Self {
            managed_root,
            owner_runtime: owner_runtime.into(),
        })
    }

    /// `checkout` is a workspace-owner-resolved host path, never a controller
    /// path. Remote workspaces must use a separate provider, not this adapter.
    pub async fn plan(&self, checkout: &Path, team_id: &str, task_id: &str) -> Result<TreePlan> {
        let valid_id = |id: &str| {
            !id.is_empty()
                && id.len() <= 64
                && id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        };
        if !valid_id(team_id) || !valid_id(task_id) {
            return Err(Error::Refused("invalid managed worktree identity"));
        }
        let checkout = tokio::fs::canonicalize(checkout).await.map_err(io_error)?;
        let info = GitService::resolve_worktree_repository(&checkout)
            .await
            .map_err(git_error)?;
        if info.query_path != checkout
            || self.managed_root.starts_with(&checkout)
            || checkout.starts_with(&self.managed_root)
            || self.managed_root.starts_with(&info.common_git_dir)
        {
            return Err(Error::Refused(
                "managed root and primary checkout must be separate",
            ));
        }
        let branch = read_git(&checkout, &["symbolic-ref", "--quiet", "HEAD"])
            .await?
            .trim_end()
            .to_owned();
        let base = GitService::resolve_revision(&checkout, "HEAD")
            .await
            .map_err(git_error)?;
        if !oid(&base) || !branch.starts_with("refs/heads/") {
            return Err(Error::Unsupported(
                "unsupported Git object format or target branch",
            ));
        }
        let path =
            self.managed_root
                .join(format!("{}-{}-{}", team_id, task_id, uuid::Uuid::new_v4()));
        Ok(TreePlan {
            repository: Repository {
                owner_runtime: self.owner_runtime.clone(),
                common_git_dir: info.common_git_dir,
                checkout,
            },
            team_id: team_id.into(),
            task_id: task_id.into(),
            branch,
            base,
            path,
        })
    }

    /// Persist the plan before calling and persist its returned receipt before
    /// dispatch. An existing path without a receipt is retained for recovery,
    /// not adopted or removed. Retry dispatch via `execution_path` instead.
    pub async fn create(&self, plan: &TreePlan) -> Result<TaskTree> {
        self.check_plan(plan).await?;
        if !absent(&plan.path).await? {
            return Err(Error::Recovery(
                "worktree path exists without a creation receipt",
            ));
        }
        check_task_git_config(&plan.repository.checkout).await?;
        // Register first, without checkout: gitdir-conditional config for the
        // new tree must be checked before Git materializes any task files.
        task_git(
            &plan.repository.checkout,
            &[
                "worktree",
                "add",
                "--detach",
                "--no-checkout",
                path_str(&plan.path)?,
                &plan.base,
            ],
            true,
        )
        .await?;
        let tree = TaskTree {
            plan: plan.clone(),
            admin_dir: admin_dir(&plan.path).await?,
        };
        self.execution_path(&tree).await?;
        if head(&plan.path).await? != plan.base {
            return Err(Error::Recovery(
                "worktree did not start at the planned baseline",
            ));
        }
        check_task_git_config(&plan.path).await?;
        task_git(&plan.path, &["read-tree", "-m", "-u", &plan.base], true).await?;
        if !clean(&plan.path).await? {
            return Err(Error::Recovery("task checkout is not pristine"));
        }
        Ok(tree)
    }

    /// Reconcile a persisted allocation under the owner's task-operation lock.
    /// Adopt only the exact pristine detached checkout; leave a missing tree
    /// with surviving Git metadata or an ambiguous legacy hook result alone.
    pub async fn recover_creation(&self, plan: &TreePlan) -> Result<TaskTree> {
        self.check_plan(plan).await?;
        if absent(&plan.path).await? {
            let registrations = GitService::list_worktrees(&plan.repository.checkout)
                .await
                .map_err(git_error)?;
            if registrations
                .iter()
                .any(|tree| Path::new(&tree.path) == plan.path.as_path())
            {
                return Err(Error::Recovery(
                    "reserved worktree has incomplete Git metadata",
                ));
            }
            return self.create(plan).await;
        }
        let tree = TaskTree {
            plan: plan.clone(),
            admin_dir: admin_dir(&plan.path).await?,
        };
        self.execution_path(&tree).await?;
        let hook = read_git(
            &plan.path,
            &["rev-parse", "--git-path", "hooks/post-checkout"],
        )
        .await?;
        if !absent(&plan.path.join(hook.trim_end_matches(['\r', '\n']))).await? {
            return Err(Error::Recovery("post-checkout hook outcome is unknown"));
        }
        if head(&plan.path).await? != plan.base || !clean(&plan.path).await? {
            return Err(Error::Recovery(
                "reserved worktree is not at its pristine baseline",
            ));
        }
        Ok(tree)
    }

    /// Resolver used by the task execution workspace, including same-tree retry.
    pub async fn execution_path(&self, tree: &TaskTree) -> Result<PathBuf> {
        self.check_plan(&tree.plan).await?;
        let path = &tree.plan.path;
        if tokio::fs::canonicalize(path).await.map_err(io_error)? != *path
            || admin_dir(path).await? != tree.admin_dir
            || tree.admin_dir.parent()
                != Some(
                    tree.plan
                        .repository
                        .common_git_dir
                        .join("worktrees")
                        .as_path(),
                )
            || git_path(path, &["rev-parse", "--show-toplevel"]).await? != *path
            || git_path(
                path,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )
            .await?
                != tree.plan.repository.common_git_dir
            || !tokio::fs::symlink_metadata(tree.admin_dir.join("HEAD"))
                .await
                .map_err(io_error)?
                .is_file()
            || read_git(path, &["rev-parse", "--abbrev-ref", "HEAD"])
                .await?
                .trim()
                != "HEAD"
        {
            return Err(Error::Refused(
                "managed worktree identity or detached HEAD changed",
            ));
        }
        let marker = path.join(".git");
        let backlink = tree.admin_dir.join("gitdir");
        if !tokio::fs::symlink_metadata(&marker)
            .await
            .map_err(io_error)?
            .is_file()
            || !tokio::fs::symlink_metadata(&backlink)
                .await
                .map_err(io_error)?
                .is_file()
        {
            return Err(Error::Refused(
                "worktree marker or backlink is not a regular file",
            ));
        }
        match tokio::fs::symlink_metadata(tree.admin_dir.join("index")).await {
            Ok(info) if !info.is_file() => {
                return Err(Error::Refused("task index is not a regular file"));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(error)),
        }
        let declared = tokio::fs::read_to_string(backlink)
            .await
            .map_err(io_error)?;
        if Path::new(declared.trim_end_matches(['\r', '\n'])) != marker {
            return Err(Error::Refused(
                "worktree backlink no longer names its registered path",
            ));
        }
        Ok(path.clone())
    }

    /// Seal the managed detached HEAD, never a branch. The caller must fence
    /// task tools for the duration of this operation. A failed seal retains the
    /// task's files and index; a retry verifies them rather than resetting them.
    pub async fn seal(
        &self,
        tree: &TaskTree,
        attempt: u64,
        version: u64,
        scope: &BTreeSet<String>,
        artifact_digest: String,
    ) -> Result<Delivery> {
        if attempt == 0 || version == 0 || !super::hex(&artifact_digest, 64) {
            return Err(Error::Refused("invalid delivery metadata"));
        }
        let path = self.execution_path(tree).await?;
        check_task_git_config(&path).await?;
        let parent = head(&path).await?;
        check_baseline(&path, &tree.plan.base, &parent).await?;
        if !ordinary_index(&path).await? {
            return Err(Error::Refused("unsupported task index entries"));
        }
        let status = task_status(&path).await?;
        if !status.is_empty() {
            let mut add = vec!["add", "-A", "--"];
            if !status.ends_with('\0') {
                return Err(Error::Refused("truncated task status"));
            }
            for entry in status.split_terminator('\0') {
                let flags = entry.get(..2).unwrap_or_default();
                let name = entry.get(3..).unwrap_or_default();
                if entry.as_bytes().get(2) != Some(&b' ')
                    || !matches!(
                        flags,
                        " M" | " D" | "M " | "MM" | "MD" | "A " | "AM" | "AD" | "D " | "??"
                    )
                    || !relative_path(name)
                    || !scope.contains(name)
                {
                    return Err(Error::Refused(
                        "unregistered, unsupported or out-of-scope task changes",
                    ));
                }
                if !flags.ends_with(' ') {
                    add.push(name);
                }
            }
            if add.len() > 3 {
                task_git(&path, &add, true).await?;
            }
            let staged = task_git(&path, &["write-tree"], true).await?;
            let staged = staged.trim();
            let changes = diff(&path, &tree.plan.base, staged).await?;
            if changes.is_empty() || !changes.iter().all(|change| scope.contains(&change.path)) {
                return Err(Error::Refused(
                    "delivery empty or exceeds its approved task scope",
                ));
            }
            let parent_tree =
                read_git(&path, &["--no-replace-objects", "rev-parse", "HEAD^{tree}"]).await?;
            if parent_tree.trim() != staged {
                // A private source snapshot, not the approved integration commit.
                // Publication uses the separate candidate and its normal commit hooks.
                let commit = task_git(
                    &path,
                    &[
                        "-c",
                        "user.name=JBots Team",
                        "-c",
                        "user.email=jbots-team@localhost",
                        "commit-tree",
                        staged,
                        "-p",
                        &parent,
                        "-m",
                        "JBots Team source snapshot",
                    ],
                    true,
                )
                .await?;
                let commit = commit.trim();
                if !oid(commit) {
                    return Err(Error::Recovery("invalid task snapshot commit receipt"));
                }
                self.execution_path(tree).await?;
                task_git(
                    &path,
                    &["update-ref", "--no-deref", "HEAD", commit, &parent],
                    true,
                )
                .await?;
            }
        }
        self.capture(tree, attempt, version, scope, artifact_digest)
            .await
    }

    /// The caller supplies the exact task path allowlist and a verified immutable
    /// artifact manifest digest. Refuse to omit uncommitted/unknown content.
    pub async fn capture(
        &self,
        tree: &TaskTree,
        attempt: u64,
        version: u64,
        scope: &BTreeSet<String>,
        artifact_digest: String,
    ) -> Result<Delivery> {
        if attempt == 0 || version == 0 || !super::hex(&artifact_digest, 64) {
            return Err(Error::Refused("invalid delivery metadata"));
        }
        let path = self.execution_path(tree).await?;
        check_task_git_config(&path).await?;
        if !clean(&path).await? {
            return Err(Error::Refused(
                "worktree has uncommitted or unregistered files",
            ));
        }
        let source_commit = head(&path).await?;
        check_baseline(&path, &tree.plan.base, &source_commit).await?;
        let changes = diff(&path, &tree.plan.base, &source_commit).await?;
        if changes.is_empty() || !changes.iter().all(|change| scope.contains(&change.path)) {
            return Err(Error::Refused(
                "delivery empty or exceeds its approved task scope",
            ));
        }
        Ok(Delivery {
            tree: tree.clone(),
            attempt,
            version,
            source_commit,
            changes,
            artifact_digest,
        })
    }

    /// Stage only approved paths in an independently reserved candidate tree.
    /// Requires write exclusion and trusted hooks/filters (the host must refuse
    /// otherwise). Journal the candidate separately before invoking this: never
    /// blindly rerun a commit/hook after an ambiguous outcome.
    pub async fn make_candidate(
        &self,
        port: &impl super::IntegrationPort,
        record: &Record,
        candidate: &TaskTree,
    ) -> Result<String> {
        let delivery = &record.request.delivery;
        super::validate_request(&record.request)?;
        if record.phase != Phase::Preparing
            || candidate.plan.path == delivery.tree.plan.path
            || candidate.plan.repository != delivery.tree.plan.repository
            || candidate.plan.team_id != delivery.tree.plan.team_id
            || candidate.plan.task_id != delivery.tree.plan.task_id
            || candidate.plan.base != record.before.head
        {
            return Err(Error::Refused("invalid or reused candidate worktree"));
        }
        port.require_write_lease(&delivery.tree.plan.repository)
            .await?;
        port.authorize(&record.request).await?;
        if port.load(&record.request).await?.as_ref() != Some(record)
            || port.snapshot(&record.request).await? != record.before
        {
            return Err(Error::Refused(
                "candidate intent or target pre-state changed",
            ));
        }
        let source = self.execution_path(&delivery.tree).await?;
        if head(&source).await? != delivery.source_commit
            || !clean(&source).await?
            || diff(&source, &delivery.tree.plan.base, &delivery.source_commit).await?
                != delivery.changes
        {
            return Err(Error::Refused("source changed after approval"));
        }
        let path = self.execution_path(candidate).await?;
        if head(&path).await? != record.before.head || !clean(&path).await? {
            return Err(Error::Recovery("candidate checkout is not pristine"));
        }
        let revision = format!("--source={}", delivery.source_commit);
        let mut args = vec![
            "--literal-pathspecs",
            "restore",
            &revision,
            "--staged",
            "--worktree",
            "--",
        ];
        args.extend(delivery.changes.iter().map(|entry| entry.path.as_str()));
        execute_git_command(path_str(&path)?, &args)
            .await
            .map_err(git_error)?;
        let staged_tree = execute_git_command(path_str(&path)?, &["write-tree"])
            .await
            .map_err(git_error)?;
        if diff(&path, &record.before.head, staged_tree.trim()).await? != delivery.changes {
            return Err(Error::Recovery(
                "candidate staging differs from the approved tree",
            ));
        }
        GitService::commit(
            &path,
            GitCommitParams {
                message: "整合已验收的团队任务".into(),
                amend: None,
                all: None,
                no_verify: None,
                author: None,
            },
        )
        .await
        .map_err(git_error)?;
        let commit = head(&path).await?;
        let evidence = self
            .inspect(&record.request.delivery.tree.plan.repository, &commit)
            .await?;
        if evidence.parents.len() != 1
            || evidence.parents[0] != record.before.head
            || evidence.changes != delivery.changes
            || !clean(&path).await?
        {
            return Err(Error::Recovery(
                "commit hooks or candidate changed the approved result",
            ));
        }
        Ok(commit)
    }

    /// Publish from a durable `Publishing` intent under the port's exclusive
    /// writer lease. Two-tree read-tree carries unrelated staged and unstaged
    /// files forward rather than installing the candidate's entire index.
    /// Ref/index/files are not atomic: never retry this method after a lost
    /// response. `integrate` reads back the receipt or retains the scene.
    pub async fn publish_candidate(
        &self,
        port: &impl super::IntegrationPort,
        record: &Record,
        commit: &str,
    ) -> Result<()> {
        let request = &record.request;
        if !matches!(&record.phase, Phase::Publishing { commit: expected } if expected == commit) {
            return Err(Error::Refused("publication has no durable intent"));
        }
        super::validate_request(request)?;
        port.require_write_lease(&request.delivery.tree.plan.repository)
            .await?;
        self.check_plan(&request.delivery.tree.plan).await?;
        super::verify_commit(port, record, commit).await?;
        port.authorize(request).await?;
        let source = self.execution_path(&request.delivery.tree).await?;
        if port.load(request).await?.as_ref() != Some(record)
            || port.snapshot(request).await? != record.before
            || head(&source).await? != request.delivery.source_commit
            || !clean(&source).await?
        {
            return Err(Error::Refused(
                "publication intent, source or target state changed",
            ));
        }
        let path = &request.delivery.tree.plan.repository.checkout;
        let branch = read_git(path, &["symbolic-ref", "--quiet", "HEAD"]).await?;
        if branch.trim_end() != record.before.branch || head(path).await? != record.before.head {
            return Err(Error::Refused("target branch or HEAD moved"));
        }
        let path = path_str(path)?;
        execute_git_command(
            path,
            &[
                "--no-replace-objects",
                "read-tree",
                "-m",
                "-u",
                &record.before.head,
                commit,
            ],
        )
        .await
        .map_err(git_error)?;
        let intermediate = port.snapshot(request).await?;
        if intermediate.branch != record.before.branch
            || intermediate.head != record.before.head
            || intermediate.unrelated != record.before.unrelated
        {
            return Err(Error::Recovery(
                "index/worktree update did not preserve the pre-state",
            ));
        }
        let mut cached = vec!["diff-index", "--cached", "--name-only", "-z", commit, "--"];
        let mut unstaged = vec!["diff-files", "--name-only", "-z", "--"];
        let paths = request
            .delivery
            .changes
            .iter()
            .map(|entry| entry.path.as_str());
        cached.extend(paths.clone());
        unstaged.extend(paths);
        let checkout = Path::new(path);
        if !read_git(checkout, &cached).await?.is_empty()
            || !read_git(checkout, &unstaged).await?.is_empty()
        {
            return Err(Error::Recovery(
                "task paths do not match the candidate index and checkout",
            ));
        }
        execute_git_command(
            path,
            &[
                "update-ref",
                "--no-deref",
                &record.before.branch,
                commit,
                &record.before.head,
            ],
        )
        .await
        .map_err(git_error)?;
        Ok(())
    }

    pub async fn inspect(&self, repo: &Repository, commit: &str) -> Result<CommitEvidence> {
        if repo.owner_runtime != self.owner_runtime || !oid(commit) {
            return Err(Error::Refused("invalid commit identity"));
        }
        let line = read_git(
            &repo.checkout,
            &["rev-list", "--parents", "-n", "1", commit, "--"],
        )
        .await?;
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields.len() != 2 || fields[0] != commit || !oid(fields[1]) {
            return Err(Error::Refused("candidate must have exactly one parent"));
        }
        Ok(CommitEvidence {
            parents: vec![fields[1].into()],
            changes: diff(&repo.checkout, fields[1], commit).await?,
        })
    }

    /// Keep the accepted source history reachable before removing its checkout.
    /// Never overwrite an existing archive or publish it to a remote.
    pub async fn archive_delivery(&self, record: &Record) -> Result<()> {
        if !matches!(&record.phase, Phase::Committed { .. }) {
            return Err(Error::Refused("archive requires a committed receipt"));
        }
        super::validate_request(&record.request)?;
        let delivery = &record.request.delivery;
        self.check_plan(&delivery.tree.plan).await?;
        let leaf = delivery
            .tree
            .plan
            .path
            .file_name()
            .and_then(|part| part.to_str())
            .ok_or(Error::Refused("invalid managed archive identity"))?;
        if !leaf
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(Error::Refused("invalid managed archive identity"));
        }
        let name = format!("refs/jbots/team-deliveries/{leaf}/{}", delivery.version);
        let checkout = &delivery.tree.plan.repository.checkout;
        let existing = read_git(
            checkout,
            &["for-each-ref", "--format=%(refname) %(objectname)", &name],
        )
        .await?;
        if !existing.is_empty() {
            return if existing.trim_end() == format!("{name} {}", delivery.source_commit) {
                Ok(())
            } else {
                Err(Error::Recovery("delivery archive already occupied"))
            };
        }
        let source = self.execution_path(&delivery.tree).await?;
        if head(&source).await? != delivery.source_commit || !clean(&source).await? {
            return Err(Error::Recovery("source changed before archive"));
        }
        execute_git_command(
            path_str(checkout)?,
            &[
                "update-ref",
                "--no-deref",
                &name,
                &delivery.source_commit,
                "0000000000000000000000000000000000000000",
            ],
        )
        .await
        .map_err(git_error)?;
        Ok(())
    }

    /// Remove only a receipt-bound tree with no untracked, ignored, or unique
    /// committed content. The journal owner may retain an archive ref for D;
    /// absent that proof, keep the source tree even if its patch was integrated.
    pub async fn remove_verified(&self, record: &Record) -> Result<()> {
        let Phase::Committed { commit } = &record.phase else {
            return Err(Error::Refused(
                "commit receipt must be durable before cleanup",
            ));
        };
        super::validate_request(&record.request)?;
        let tree = &record.request.delivery.tree;
        let evidence = self.inspect(&tree.plan.repository, commit).await?;
        if evidence.parents.len() != 1
            || evidence.parents[0] != record.before.head
            || evidence.changes != record.request.delivery.changes
        {
            return Err(Error::Recovery(
                "commit no longer matches the recorded receipt",
            ));
        }
        self.remove_tree(tree, &record.request.delivery.source_commit)
            .await
    }

    /// Use the separately journaled candidate receipt, not an arbitrary path.
    pub async fn remove_candidate(&self, record: &Record, candidate: &TaskTree) -> Result<()> {
        let Phase::Committed { commit } = &record.phase else {
            return Err(Error::Refused(
                "commit receipt must be durable before cleanup",
            ));
        };
        let source = &record.request.delivery.tree.plan;
        if candidate.plan.path == source.path
            || candidate.plan.repository != source.repository
            || candidate.plan.team_id != source.team_id
            || candidate.plan.task_id != source.task_id
            || candidate.plan.base != record.before.head
        {
            return Err(Error::Refused(
                "candidate ownership differs from the commit receipt",
            ));
        }
        self.remove_tree(candidate, commit).await
    }

    async fn remove_tree(&self, tree: &TaskTree, expected_head: &str) -> Result<()> {
        self.check_plan(&tree.plan).await?;
        if tree.admin_dir.parent()
            != Some(
                tree.plan
                    .repository
                    .common_git_dir
                    .join("worktrees")
                    .as_path(),
            )
        {
            return Err(Error::Refused("invalid worktree administrative receipt"));
        }
        if absent(&tree.plan.path).await? && absent(&tree.admin_dir).await? {
            return Ok(());
        }
        let path = self.execution_path(tree).await?;
        if head(&path).await? != expected_head
            || !clean(&path).await?
            || GitService::worktree_has_unpublished_commits(&path)
                .await
                .map_err(git_error)?
        {
            return Err(Error::Recovery(
                "worktree has unregistered files or unique commits",
            ));
        }
        let reflog = read_git(&path, &["reflog", "show", "--format=%H", "HEAD"]).await?;
        let commits = reflog.split_whitespace().collect::<BTreeSet<_>>();
        if commits.len() > 256 || commits.iter().any(|id| !oid(id)) {
            return Err(Error::Recovery("worktree reflog cannot be verified safely"));
        }
        if !commits.is_empty() {
            let mut args = vec!["--no-replace-objects", "rev-list", "--max-count=1"];
            args.extend(commits);
            args.extend(["--not", "--all", "--"]);
            if !read_git(&path, &args).await?.is_empty() {
                return Err(Error::Recovery(
                    "worktree reflog contains otherwise unreachable commits",
                ));
            }
        }
        GitService::remove_worktree(&tree.plan.repository.checkout, path_str(&path)?, false)
            .await
            .map_err(git_error)?;
        if !absent(&tree.plan.path).await? || !absent(&tree.admin_dir).await? {
            return Err(Error::Recovery("worktree removal is incomplete"));
        }
        Ok(())
    }

    async fn check_plan(&self, plan: &TreePlan) -> Result<()> {
        path_str(&plan.path)?;
        if plan.repository.owner_runtime != self.owner_runtime
            || !oid(&plan.base)
            || plan.path.parent() != Some(self.managed_root.as_path())
            || !matches!(
                plan.path.components().next_back(),
                Some(std::path::Component::Normal(_))
            )
            || tokio::fs::canonicalize(&self.managed_root)
                .await
                .map_err(io_error)?
                != self.managed_root
            || tokio::fs::canonicalize(&plan.repository.checkout)
                .await
                .map_err(io_error)?
                != plan.repository.checkout
        {
            return Err(Error::Refused(
                "worktree plan is outside its owning runtime or managed root",
            ));
        }
        let identity = GitService::resolve_worktree_repository(&plan.repository.checkout)
            .await
            .map_err(git_error)?;
        if identity.query_path != plan.repository.checkout
            || identity.common_git_dir != plan.repository.common_git_dir
            || self.managed_root.starts_with(&identity.query_path)
            || identity.query_path.starts_with(&self.managed_root)
            || self.managed_root.starts_with(&identity.common_git_dir)
        {
            return Err(Error::Refused("repository identity changed"));
        }
        let top = read_git(&identity.query_path, &["rev-parse", "--show-toplevel"]).await?;
        if tokio::fs::canonicalize(top.trim_end_matches(['\r', '\n']))
            .await
            .map_err(io_error)?
            != identity.query_path
        {
            return Err(Error::Refused(
                "Git does not resolve the registered checkout",
            ));
        }
        Ok(())
    }
}

pub(super) async fn admin_dir(path: &Path) -> Result<PathBuf> {
    let output = read_git(path, &["rev-parse", "--absolute-git-dir"]).await?;
    tokio::fs::canonicalize(output.trim_end_matches(['\r', '\n']))
        .await
        .map_err(io_error)
}

pub(super) async fn head(path: &Path) -> Result<String> {
    let commit = read_git(path, &["rev-parse", "--verify", "HEAD"])
        .await?
        .trim()
        .to_owned();
    if !oid(&commit) {
        return Err(Error::Unsupported("unsupported Git object format"));
    }
    Ok(commit)
}

async fn git_path(path: &Path, args: &[&str]) -> Result<PathBuf> {
    let output = read_git(path, args).await?;
    tokio::fs::canonicalize(output.trim_end_matches(['\r', '\n']))
        .await
        .map_err(io_error)
}

async fn check_baseline(path: &Path, base: &str, source: &str) -> Result<()> {
    if read_git(path, &["--no-replace-objects", "merge-base", base, source])
        .await?
        .trim()
        != base
    {
        return Err(Error::Refused("delivery is not based on the task baseline"));
    }
    Ok(())
}

async fn check_task_git_config(path: &Path) -> Result<()> {
    let keys = task_git(path, &["config", "--list", "--name-only", "-z"], false).await?;
    if keys.split_terminator('\0').any(|key| {
        let key = key.to_ascii_lowercase();
        key.starts_with("filter.")
            || matches!(key.as_str(), "core.worktree" | "extensions.partialclone")
            || (key.starts_with("remote.") && key.ends_with(".promisor"))
    }) {
        return Err(Error::Unsupported(
            "external filters, partial clones or worktree path overrides",
        ));
    }
    Ok(())
}

// Fixed task plumbing only. No checkout/transaction hooks, external fsmonitor,
// signing, automatic maintenance, submodule recursion or transport here.
async fn task_git(path: &Path, args: &[&str], write: bool) -> Result<String> {
    if std::env::vars_os().any(|(key, _)| {
        let name = key.to_string_lossy().to_ascii_uppercase();
        // Fixed, non-interactive plumbing never opens an editor or a pager.
        name.starts_with("GIT_")
            && !matches!(name.as_str(), "GIT_EDITOR" | "GIT_PAGER" | "GIT_TERMINAL_PROMPT")
    }) {
        return Err(Error::Unsupported(
            "Git environment overrides task isolation",
        ));
    }
    let mut command = vec![
        "--no-replace-objects",
        "--literal-pathspecs",
        "--no-optional-locks",
        "-c",
        if cfg!(windows) {
            "core.hooksPath=NUL"
        } else {
            "core.hooksPath=/dev/null"
        },
        "-c",
        "core.fsmonitor=false",
        "-c",
        "commit.gpgSign=false",
        "-c",
        "gc.auto=0",
        "-c",
        "maintenance.auto=false",
        "-c",
        "submodule.recurse=false",
        "-c",
        "protocol.allow=never",
        "-c",
        "core.sparseCheckout=false",
    ];
    command.extend_from_slice(args);
    if write {
        execute_git_command(path_str(path)?, &command)
            .await
            .map_err(git_error)
    } else {
        read_git(path, &command).await
    }
}

async fn task_status(path: &Path) -> Result<String> {
    task_git(
        path,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--no-renames",
            "--untracked-files=all",
            "--ignored",
            "--ignore-submodules=none",
        ],
        false,
    )
    .await
}

async fn ordinary_index(path: &Path) -> Result<bool> {
    Ok(task_git(path, &["ls-files", "-v", "-z"], false)
        .await?
        .split_terminator('\0')
        .all(|entry| entry.starts_with("H ")))
}

async fn clean(path: &Path) -> Result<bool> {
    check_task_git_config(path).await?;
    Ok(task_status(path).await?.is_empty() && ordinary_index(path).await?)
}

async fn diff(path: &Path, from: &str, to: &str) -> Result<BTreeSet<Change>> {
    if !oid(from) || !oid(to) {
        return Err(Error::Refused("diff requires immutable object IDs"));
    }
    parse_diff(
        &read_git(
            path,
            &[
                "--no-replace-objects",
                "diff-tree",
                "--raw",
                "-r",
                "-z",
                "--no-renames",
                "--no-abbrev",
                "--no-commit-id",
                "--no-ext-diff",
                "--no-textconv",
                from,
                to,
                "--",
            ],
        )
        .await?,
    )
}

pub(super) fn parse_diff(raw: &str) -> Result<BTreeSet<Change>> {
    let mut fields = raw.split_terminator('\0');
    let mut changes = BTreeSet::new();
    if !raw.is_empty() && !raw.ends_with('\0') {
        return Err(Error::Refused("truncated Git change manifest"));
    }
    while let Some(header) = fields.next() {
        let parts: Vec<_> = header.split_ascii_whitespace().collect();
        let path = fields
            .next()
            .ok_or(Error::Refused("missing Git change path"))?;
        if parts.len() != 5 || !matches!(parts[4], "A" | "D" | "M") || !parts[0].starts_with(':') {
            return Err(Error::Unsupported("unsupported Git change status"));
        }
        if !changes.insert(Change {
            path: path.into(),
            before_mode: parts[0][1..].into(),
            after_mode: parts[1].into(),
            before_oid: parts[2].into(),
            after_oid: parts[3].into(),
        }) {
            return Err(Error::Refused("duplicate Git change"));
        }
    }
    validate_changes(&changes)?;
    Ok(changes)
}

// Conservative portable subset: fail closed on lossy CLI decoding, alternate
// separators, Git metadata aliases, NTFS alternate streams and DOS devices.
pub(super) fn relative_path(path: &str) -> bool {
    path.split('/').all(|part| {
        let stem = part
            .split('.')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        !part.is_empty()
            && part != "."
            && part != ".."
            && !part.ends_with(['.', ' '])
            && !part.eq_ignore_ascii_case(".git")
            && !part.eq_ignore_ascii_case(".gitattributes")
            && !part
                .chars()
                .any(|c| c.is_control() || "\\:~<>\"|?*\u{fffd}".contains(c))
            && !matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
            && !matches!(
                stem.strip_prefix("com")
                    .or_else(|| stem.strip_prefix("lpt")),
                Some("0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
            )
    })
}

pub(super) fn path_str(path: &Path) -> Result<&str> {
    path.to_str()
        .filter(|p| path.is_absolute() && !p.contains(['\n', '\r', '\u{fffd}']))
        .ok_or(Error::Unsupported(
            "Git requires an absolute, losslessly encoded host path",
        ))
}

pub(super) async fn read_git(path: &Path, args: &[&str]) -> Result<String> {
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
    .any(|key| std::env::var_os(key).is_some())
    {
        return Err(Error::Unsupported(
            "Git process environment overrides repository isolation",
        ));
    }
    execute_git_readonly_command(path_str(path)?, args)
        .await
        .map_err(git_error)
}

async fn absent(path: &Path) -> Result<bool> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(io_error(error)),
    }
}

fn io_error(error: std::io::Error) -> Error {
    Error::Provider(error.to_string())
}
fn git_error(error: GitError) -> Error {
    Error::Provider(error.to_string())
}
