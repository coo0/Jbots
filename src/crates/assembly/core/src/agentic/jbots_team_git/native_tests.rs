use super::*;
use crate::agentic::jbots_team::{Delivery, ReviewDecision, RoleBinding, TeamTask};
use openbitfun_services_core::process_manager::create_tokio_command;

struct Fixture {
    dir: tempfile::TempDir,
    checkout: PathBuf,
    project: ProjectKey,
}

impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let checkout = root.join("repo");
        fs::create_dir(&checkout).unwrap();
        git_cmd(&checkout, &["init", "-b", "main"]).await;
        fs::write(checkout.join("task.txt"), "baseline\n").unwrap();
        fs::write(checkout.join("user.txt"), "baseline\n").unwrap();
        git_cmd(&checkout, &["add", "--", "task.txt", "user.txt"]).await;
        git_cmd(&checkout, &["commit", "-m", "baseline"]).await;
        Self {
            project: ProjectKey {
                owner_runtime_id: "runtime".into(),
                canonical_workspace_id: "workspace".into(),
                repo_identity: checkout.join(".git").to_str().unwrap().into(),
            },
            dir,
            checkout,
        }
    }

    async fn open(&self) -> NativeGit {
        let owner = NativeGit::open(&self.dir.path().join("private")).unwrap();
        owner
            .register_local_checkout(self.project.clone(), &self.checkout)
            .await
            .unwrap();
        owner
    }

    fn run(&self) -> TaskExecution {
        TaskExecution {
            team_id: "team".into(),
            project: self.project.clone(),
            lead: RoleBinding { session_id: "lead".into(), epoch: 1 },
            member: RoleBinding { session_id: "member".into(), epoch: 1 },
            task: serde_json::from_value::<TeamTask>(serde_json::json!({
                "id": "task", "state": "preparing", "attempt": 1, "changedAt": 0,
                "deliveries": [], "spec": {
                    "memberId": "member", "requestRef": "request", "objective": "edit task.txt",
                    "dependencies": [], "scope": ["task.txt", "new.txt"], "checks": [], "kind": "code"
                }
            })).unwrap(),
        }
    }
}

async fn git_cmd(path: &Path, args: &[&str]) -> Vec<u8> {
    let mut command = create_tokio_command("git");
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    let result = command
        .current_dir(path)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "init.templateDir=",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@localhost",
            "-c",
            "commit.gpgSign=false",
        ])
        .args(args)
        .output()
        .await
        .unwrap();
    assert!(
        result.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

#[tokio::test]
async fn local_worktree_without_publish_lease_seals_and_refuses_integration() {
    let f = Fixture::new().await;
    fs::write(f.checkout.join("user.txt"), "staged\n").unwrap();
    git_cmd(&f.checkout, &["add", "--", "user.txt"]).await;
    fs::write(f.checkout.join("user.txt"), "unstaged\n").unwrap();
    fs::write(f.checkout.join("untracked.txt"), "private\n").unwrap();
    let index = fs::read(f.checkout.join(".git/index")).unwrap();
    let head = git_cmd(&f.checkout, &["rev-parse", "HEAD"]).await;
    let refs = git_cmd(&f.checkout, &["show-ref"]).await;
    let owner = f.open().await;
    let mut run = f.run();
    let receipt = owner.prepare("prepare", &run).await.unwrap();
    run.task.worktree = Some(receipt);
    run.task.state = TaskState::Running;
    run.task.turn_id = Some("jbots_team_task_1".into());
    let root = owner.execution_path(&run).await.unwrap();
    assert_eq!(fs::read(root.join("user.txt")).unwrap(), b"baseline\n");
    assert!(!root.join("untracked.txt").exists());
    fs::write(root.join("task.txt"), "task edit\n").unwrap();
    fs::write(root.join("new.txt"), "task addition\n").unwrap();
    let evidence = DeliveryEvidence {
        summary: "Edited isolated files".into(),
        checks: vec![],
        artifacts: vec![],
        artifact_digest: None,
        change_ref: None,
        source_digest: None,
    };
    // The report-facing entry requires the scheduler's live native fence.
    assert!(matches!(
        owner.seal_delivery(&run, &evidence).await,
        Err(TeamError::Denied(_))
    ));
    let tree = owner
        .source(&run, &owner.project(&run.project).unwrap())
        .unwrap();
    let local = owner.local(&run).await.unwrap();
    fs::write(root.join("unknown.txt"), "keep\n").unwrap();
    assert!(owner
        .seal_source(&run, &evidence, &local, &tree)
        .await
        .is_err());
    assert_eq!(fs::read(root.join("unknown.txt")).unwrap(), b"keep\n");
    fs::remove_file(root.join("unknown.txt")).unwrap();
    let sealed = owner
        .seal_source(&run, &evidence, &local, &tree)
        .await
        .unwrap();
    let snapshot_head = git_cmd(&root, &["rev-parse", "HEAD"]).await;
    assert_ne!(snapshot_head, head);
    drop(owner);
    let owner = f.open().await;
    assert_eq!(owner.execution_path(&run).await.unwrap(), root);
    let replay = owner
        .seal_source(&run, &evidence, &local, &tree)
        .await
        .unwrap();
    assert_eq!(sealed, replay);
    assert_eq!(git_cmd(&root, &["rev-parse", "HEAD"]).await, snapshot_head);
    let approval = Approval {
        id: "approved-v1".into(),
        actor_id: "user".into(),
        version: 1,
        source_digest: sealed.source_digest.clone().unwrap(),
        artifact_digest: None,
        approved_at_unix_seconds: 1,
    };
    run.task.deliveries.push(Delivery {
        version: 1,
        attempt: 1,
        evidence: sealed,
        review: Some(ReviewDecision {
            passed: true,
            note: String::new(),
        }),
        feedback: None,
        approval: Some(approval.clone()),
    });
    run.task.state = TaskState::Integrating;
    let range = format!(
        "{}..{}",
        String::from_utf8_lossy(&head).trim(),
        String::from_utf8_lossy(&snapshot_head).trim()
    );
    let mut forged = run.clone();
    forged.task.deliveries[0].evidence.source_digest = Some("0".repeat(64));
    assert!(matches!(
        owner.integrate("integrate", &forged, &approval).await,
        Err(TeamError::Denied(_))
    ));
    assert!(owner.read(|state| Ok(state.manual_reviews.is_empty())).unwrap());
    // A previously allocated publication may already have run its hooks.
    let key = task_key(&run);
    owner.update(|state| {
        state.tasks.get_mut(&key).unwrap().candidate = Some(Candidate {
            operation: "earlier-operation".into(),
            plan: tree.plan.clone(),
            tree: None,
            commit_started: true,
            commit: None,
        });
        Ok(())
    }).unwrap();
    assert!(matches!(
        owner.integrate("integrate", &run, &approval).await,
        Err(TeamError::Conflict(_))
    ));
    owner.update(|state| {
        assert!(state.manual_reviews.is_empty());
        assert!(state.tasks.get_mut(&key).unwrap().candidate.take().unwrap().commit_started);
        Ok(())
    }).unwrap();
    let status = owner.integrate("integrate", &run, &approval).await.unwrap_err();
    assert!(matches!(&status, TeamError::Adapter(message)
        if message.contains("no automatic integration") && message.ends_with(&range)));
    assert!(git_cmd(&f.checkout, &["diff", "--name-only", &range]).await == b"new.txt\ntask.txt\n");
    drop(owner);
    let owner = f.open().await;
    // Losing a response or reopening on a stronger host must not convert this
    // manual handoff to an automatic primary checkout write.
    owner
        .register_local_project(f.project.clone(), &f.checkout, || panic!("unapproved retry"))
        .await
        .unwrap();
    assert_eq!(
        owner.integrate("integrate", &run, &approval).await.unwrap_err().to_string(),
        status.to_string()
    );
    assert!(matches!(
        owner.integrate("duplicate", &run, &approval).await,
        Err(TeamError::Conflict(_))
    ));
    fs::write(root.join("new.txt"), "changed since approval\n").unwrap();
    assert!(matches!(
        owner.integrate("integrate", &run, &approval).await,
        Err(TeamError::Denied(_))
    ));
    assert_eq!(fs::read(root.join("new.txt")).unwrap(), b"changed since approval\n");
    assert_eq!(git_cmd(&f.checkout, &["rev-parse", "HEAD"]).await, head);
    assert_eq!(git_cmd(&f.checkout, &["show-ref"]).await, refs);
    assert_eq!(fs::read(f.checkout.join(".git/index")).unwrap(), index);
    for (path, bytes) in [
        ("task.txt", "baseline\n"),
        ("user.txt", "unstaged\n"),
        ("untracked.txt", "private\n"),
    ] {
        assert_eq!(fs::read(f.checkout.join(path)).unwrap(), bytes.as_bytes());
    }
    assert!(owner.read(|state| Ok(state.operations.is_empty())).unwrap());
}

#[tokio::test]
async fn team_documents_are_never_code_delivery_targets() {
    let f = Fixture::new().await;
    let owner = f.open().await;
    let mut run = f.run();
    for target in [".jbots", ".jbots/team", ".JBOTS/Team/members/test.md"] {
        run.task.spec.scope = vec![target.to_owned()];
        assert!(matches!(owner.prepare("prepare", &run).await, Err(TeamError::Denied(_))));
    }
    assert!(owner.read(|state| Ok(state.tasks.is_empty())).unwrap());
    run.task.spec.scope = vec![".jbots/team-app/index.html".into()];
    check_code_scope(&run).unwrap();
}

#[tokio::test]
async fn local_worktree_recovers_exact_prepared_tree_and_retains_unknown_state() {
    let f = Fixture::new().await;
    let owner = f.open().await;
    let run = f.run();
    let local = owner.local(&run).await.unwrap();
    let plan = local
        .plan(&f.checkout, &run.team_id, &run.task.id)
        .await
        .unwrap();
    owner
        .update(|state| {
            state.tasks.insert(
                task_key(&run),
                OwnedTask {
                    project: run.project.clone(),
                    plan: plan.clone(),
                    source: None,
                    deliveries: BTreeMap::new(),
                    candidate: None,
                },
            );
            Ok(())
        })
        .unwrap();
    let tree = local.create(&plan).await.unwrap();
    fs::write(plan.path.join("unknown.txt"), "retain\n").unwrap();
    drop(owner);
    let owner = f.open().await;
    assert!(owner.prepare("prepare", &run).await.is_err());
    assert_eq!(
        fs::read(plan.path.join("unknown.txt")).unwrap(),
        b"retain\n"
    );
    fs::remove_file(plan.path.join("unknown.txt")).unwrap();
    let backlink = tree.admin_dir.join("gitdir");
    let original = fs::read(&backlink).unwrap();
    fs::write(&backlink, b"/unknown-link\n").unwrap();
    assert!(owner.prepare("prepare", &run).await.is_err());
    assert_eq!(fs::read(&backlink).unwrap(), b"/unknown-link\n");
    fs::write(&backlink, original).unwrap();
    assert_eq!(
        owner.prepare("prepare", &run).await.unwrap(),
        tree_ref(&tree).unwrap()
    );
}

#[tokio::test]
async fn t5_exclusive_repository_integrates_once_preserves_user_index_and_recovers_cleanup() {
    use std::os::unix::fs::PermissionsExt;

    let f = Fixture::new().await;
    let hooks = f.dir.path().join("hooks");
    fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("pre-commit");
    let hook_log = hooks.join("commits");
    fs::write(
        &hook,
        "#!/bin/sh\nprintf 'candidate\\n' >> \"${0%/*}/commits\"\n",
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o700)).unwrap();
    for (key, value) in [
        ("user.name", "T5 Fixture"),
        ("user.email", "fixture@localhost"),
        ("commit.gpgSign", "false"),
        ("core.fsmonitor", "false"),
        ("core.hooksPath", hooks.to_str().unwrap()),
        ("core.autocrlf", "false"),
        ("gc.auto", "0"),
        ("maintenance.auto", "false"),
    ] {
        git_cmd(&f.checkout, &["config", "--local", key, value]).await;
    }
    let remote = f.dir.path().join("remote.git");
    fs::create_dir(&remote).unwrap();
    git_cmd(&remote, &["init", "--bare", "-b", "main"]).await;
    git_cmd(
        &f.checkout,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    )
    .await;

    fs::write(f.checkout.join("user.txt"), "user staged\n").unwrap();
    git_cmd(&f.checkout, &["add", "--", "user.txt"]).await;
    fs::write(f.checkout.join("user.txt"), "user unstaged\n").unwrap();
    fs::write(f.checkout.join("private.txt"), "user untracked\n").unwrap();
    let policy = f.checkout.join(".jbots/team/TEAM.md");
    fs::create_dir_all(policy.parent().unwrap()).unwrap();
    fs::write(&policy, "project policy\n").unwrap();
    let base = git_cmd(&f.checkout, &["rev-parse", "HEAD"]).await;
    let user_index = git_cmd(
        &f.checkout,
        &["ls-files", "-v", "--stage", "--", "user.txt"],
    )
    .await;

    // The checkout, common directory, and all linked worktrees are under this
    // private TempDir. No other client is given their paths; fixture writes
    // finish before each awaited port call. The real guard serializes any
    // publication/cleanup calls in this fixture only, not arbitrary editors.
    let lease_path = f.dir.path().join("publish.lock");
    fs::File::create(&lease_path).unwrap();
    let register = || async {
        let owner = NativeGit::open(&f.dir.path().join("private")).unwrap();
        let lease_path = lease_path.clone();
        owner
            .register_local_project(f.project.clone(), &f.checkout, move || {
                let guard = fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&lease_path)
                    .map_err(adapter)?;
                FileExt::try_lock_exclusive(&guard).map_err(adapter)?;
                Ok(Box::new(guard))
            })
            .await
            .unwrap();
        owner
    };
    let owner = register().await;
    let mut run = f.run();
    let worktree = owner.prepare("prepare-t5", &run).await.unwrap();
    let handle = worktree.handle.clone();
    run.task.worktree = Some(worktree);
    run.task.state = TaskState::Running;
    run.task.turn_id = Some("jbots_team_task_1".into());
    let source = owner
        .source(&run, &owner.project(&run.project).unwrap())
        .unwrap();
    let root = owner.execution_path(&run).await.unwrap();
    fs::write(root.join("task.txt"), "approved edit\n").unwrap();
    fs::write(root.join("new.txt"), "approved addition\n").unwrap();
    let evidence = DeliveryEvidence {
        summary: "T5 fixture delivery".into(),
        checks: vec![],
        artifacts: vec![],
        artifact_digest: None,
        change_ref: None,
        source_digest: None,
    };
    // Exercise the real Git-backed sealing core; the fixture owns the tree and
    // has no scheduler or running task tools to fence.
    let sealed = owner
        .seal_source(&run, &evidence, &owner.local(&run).await.unwrap(), &source)
        .await
        .unwrap();
    let source_head = git_cmd(&root, &["rev-parse", "HEAD"]).await;
    assert_ne!(source_head, base);
    run.task.state = TaskState::Integrating;
    let approval = Approval {
        id: "t5-approved-v1".into(),
        actor_id: "local-user".into(),
        version: 1,
        source_digest: sealed.source_digest.clone().unwrap(),
        artifact_digest: None,
        approved_at_unix_seconds: 1,
    };
    run.task.deliveries.push(Delivery {
        version: 1,
        attempt: 1,
        evidence: sealed,
        review: Some(ReviewDecision {
            passed: true,
            note: "reviewed".into(),
        }),
        feedback: None,
        approval: None,
    });
    let op = "integrate-t5";
    assert!(matches!(
        owner.integrate(op, &run, &approval).await,
        Err(TeamError::Denied(_))
    ));
    let mut wrong = approval.clone();
    wrong.source_digest = "0".repeat(64);
    run.task.deliveries[0].approval = Some(wrong.clone());
    assert!(matches!(
        owner.integrate(op, &run, &wrong).await,
        Err(TeamError::Denied(_))
    ));
    assert_eq!(git_cmd(&f.checkout, &["rev-parse", "HEAD"]).await, base);
    assert!(!hook_log.exists());
    assert!(owner.read(|state| Ok(state.operations.is_empty())).unwrap());

    run.task.deliveries[0].approval = Some(approval.clone());
    let held = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lease_path)
        .unwrap();
    FileExt::try_lock_exclusive(&held).unwrap();
    assert!(matches!(
        owner.integrate(op, &run, &approval).await,
        Err(TeamError::Adapter(_))
    ));
    assert_eq!(git_cmd(&f.checkout, &["rev-parse", "HEAD"]).await, base);
    assert!(owner.read(|state| Ok(state.operations.is_empty())).unwrap());
    drop(held);
    let commit = owner.integrate(op, &run, &approval).await.unwrap();
    assert_eq!(commit.parent_id, String::from_utf8_lossy(&base).trim());
    assert_eq!(commit.source_digest, approval.source_digest);
    let candidate = owner.read(|state| {
        assert!(matches!(&state.operations[op].phase, git::Phase::Committed { commit: id } if id == &commit.commit_id));
        Ok(state.tasks[&task_key(&run)].candidate.as_ref().unwrap().tree.clone().unwrap())
    }).unwrap();
    assert!(candidate.plan.path.is_dir() && root.is_dir());

    // Reopen before returning the result to the Team state machine. The same
    // persisted intent must return the receipt without another hook or commit.
    drop(owner);
    let owner = register().await;
    assert_eq!(owner.integrate(op, &run, &approval).await.unwrap(), commit);
    assert!(owner
        .integrate("duplicate-t5", &run, &approval)
        .await
        .is_err());

    run.task.state = TaskState::Cleaning;
    run.task.commit = Some(commit.clone());
    fs::write(candidate.plan.path.join("unknown.txt"), "retain\n").unwrap();
    assert!(owner.cleanup("cleanup-t5", &run, &commit).await.is_err());
    assert_eq!(
        fs::read(candidate.plan.path.join("unknown.txt")).unwrap(),
        b"retain\n"
    );
    assert!(root.is_dir());
    fs::remove_file(candidate.plan.path.join("unknown.txt")).unwrap();
    let root_name = root.to_str().unwrap();
    git_cmd(&f.checkout, &["worktree", "lock", root_name]).await;
    assert!(owner.cleanup("cleanup-t5", &run, &commit).await.is_err());
    assert!(!candidate.plan.path.exists() && !candidate.admin_dir.exists());
    assert!(root.is_dir() && source.admin_dir.is_dir());
    drop(owner);
    git_cmd(&f.checkout, &["worktree", "unlock", root_name]).await;
    let owner = register().await;
    owner.cleanup("cleanup-t5", &run, &commit).await.unwrap();
    owner.cleanup("cleanup-t5", &run, &commit).await.unwrap();
    for path in [
        &root,
        &source.admin_dir,
        &candidate.plan.path,
        &candidate.admin_dir,
    ] {
        assert!(
            !path.exists(),
            "retained managed path after verified cleanup: {path:?}"
        );
    }
    assert!(owner.read(|state| Ok(matches!(&state.operations[op].phase, git::Phase::Cleaned { commit: id } if id == &commit.commit_id))).unwrap());

    let archive = format!("refs/jbots/team-deliveries/{handle}/1");
    assert_eq!(
        git_cmd(&f.checkout, &["rev-parse", &archive]).await,
        source_head
    );
    assert_eq!(
        git_cmd(&f.checkout, &["rev-parse", "refs/heads/main"]).await,
        format!("{}\n", commit.commit_id).into_bytes()
    );
    assert_eq!(
        git_cmd(&f.checkout, &["rev-list", "--count", "HEAD"]).await,
        b"2\n"
    );
    assert_eq!(
        git_cmd(
            &f.checkout,
            &["diff-tree", "--no-commit-id", "--name-status", "-r", "HEAD"]
        )
        .await,
        b"A\tnew.txt\nM\ttask.txt\n"
    );
    assert_eq!(
        git_cmd(
            &f.checkout,
            &["ls-files", "-v", "--stage", "--", "user.txt"]
        )
        .await,
        user_index
    );
    assert_eq!(
        git_cmd(&f.checkout, &["show", ":user.txt"]).await,
        b"user staged\n"
    );
    assert_eq!(
        git_cmd(
            &f.checkout,
            &["status", "--porcelain=v1", "--untracked-files=all"]
        )
        .await,
        b"MM user.txt\n?? .jbots/team/TEAM.md\n?? private.txt\n"
    );
    assert_eq!(fs::read(&policy).unwrap(), b"project policy\n");
    for (path, bytes) in [
        ("task.txt", "approved edit\n"),
        ("new.txt", "approved addition\n"),
        ("user.txt", "user unstaged\n"),
        ("private.txt", "user untracked\n"),
    ] {
        assert_eq!(fs::read(f.checkout.join(path)).unwrap(), bytes.as_bytes());
    }
    assert_eq!(fs::read(hook_log).unwrap(), b"candidate\n");
    assert!(git_cmd(&remote, &["for-each-ref"]).await.is_empty());
}
