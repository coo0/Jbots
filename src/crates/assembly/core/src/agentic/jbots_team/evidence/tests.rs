use super::*;
use crate::agentic::jbots_team::{Delivery, DeliveryEvidence, TaskExecution, TeamGitPort};
use openbitfun_services_core::process_manager::create_tokio_command;
use std::fs;

#[test]
fn pagination_does_not_split_utf8_or_accept_empty_tail() {
    let text = format!("{}用户", "a".repeat(16383));
    let (left, next) = page(&text, 0).unwrap();
    let (right, end) = page(&text, next.unwrap()).unwrap();
    assert_eq!(format!("{left}{right}"), text);
    assert_eq!(right, "用户");
    assert_eq!(end, None);
    assert!(page(&text, 16384).is_err());
    assert!(page(&text, text.len()).is_err());
    assert!(page(&text, usize::MAX).is_err());
}

#[tokio::test]
async fn combined_review_reads_sealed_objects_not_live_or_unrelated_paths() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let checkout = root.join("project");
    fs::create_dir(&checkout).unwrap();
    fs::write(checkout.join("main.txt"), "baseline\n").unwrap();
    for args in [
        vec!["init", "-b", "main"],
        vec!["add", "main.txt"],
        vec!["commit", "-m", "initial"],
    ] {
        let mut command = create_tokio_command("git");
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                command.env_remove(key);
            }
        }
        let output = command
            .current_dir(&checkout)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@localhost",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "init.templateDir=",
            ])
            .args(args)
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let mut view: TeamView = serde_json::from_value(json!({
        "id":"team", "project":{"ownerRuntimeId":"host","canonicalWorkspaceId":"workspace","repoIdentity":checkout.join(".git")},
        "lead":{"sessionId":"lead","epoch":1}, "originalMode":"standard", "revision":4,
        "dissolved":false, "members":{}, "tasks":{}
    })).unwrap();
    let owner = NativeGit::open(&root.join("private")).unwrap();
    owner
        .register_local_checkout(view.project.clone(), &checkout)
        .await
        .unwrap();
    let index = fs::read(checkout.join(".git/index")).unwrap();
    let mut targets = vec![];
    for (id, path) in [
        ("one", "alpha.txt"),
        ("two", "beta.txt"),
        ("three", "alpha.txt"),
    ] {
        let mut run = TaskExecution {
            team_id: view.id.clone(), project: view.project.clone(), lead: view.lead.clone(), member: view.lead.clone(),
            task: serde_json::from_value(json!({
                "id":id, "state":"preparing", "attempt":1, "changedAt":3, "deliveries":[],
                "spec":{"memberId":"member", "requestRef":"request", "objective":"change", "dependencies":[], "scope":[path], "checks":[], "kind":"code"}
            })).unwrap()
        };
        run.task.worktree = Some(owner.prepare(id, &run).await.unwrap());
        run.task.state = TaskState::Running;
        run.task.turn_id = Some(format!("turn-{id}"));
        let work = owner.execution_path(&run).await.unwrap();
        fs::write(work.join(path), format!("sealed {id}\n")).unwrap();
        let tree = owner
            .source(&run, &owner.project(&view.project).unwrap())
            .unwrap();
        let local = owner.local(&run).await.unwrap();
        let report = DeliveryEvidence {
            summary: "delivery".into(),
            checks: vec![],
            artifacts: vec![],
            artifact_digest: None,
            change_ref: None,
            source_digest: None,
        };
        let evidence = owner
            .seal_source(&run, &report, &local, &tree)
            .await
            .unwrap();
        fs::write(work.join(path), "unsealed\n").unwrap();
        run.task.deliveries.push(Delivery {
            version: 1,
            attempt: 1,
            evidence,
            review: None,
            approval: None,
            feedback: None,
        });
        run.task.state = TaskState::TechnicalReview;
        view.tasks.insert(id.into(), run.task);
        targets.push((id.into(), 1));
    }
    let diff = owner
        .inspect_evidence(&view, &targets[..2], None, 0)
        .await
        .unwrap();
    let patch = diff["content"].as_str().unwrap();
    assert!(patch.contains("+sealed one") && patch.contains("+sealed two"));
    assert!(!patch.contains("unsealed"));
    let file = owner
        .inspect_evidence(&view, &targets[..2], Some("alpha.txt"), 0)
        .await
        .unwrap();
    assert_eq!(file["candidateDigest"], diff["candidateDigest"]);
    assert_eq!(file["content"], "sealed one\n");
    assert_eq!(file["runtimeTestsRun"], false);
    // A downstream task can inspect its reviewed inputs before the user approves
    // publication; a stale or inconsistent review record is not sufficient.
    view.tasks.get_mut("one").unwrap().state = TaskState::AwaitingUser;
    assert!(owner
        .inspect_evidence(&view, &targets[..1], None, 0)
        .await
        .is_err());
    view.tasks.get_mut("one").unwrap().deliveries[0].review =
        Some(crate::agentic::jbots_team::ReviewDecision {
            passed: true,
            note: "Reviewed sealed diff".into(),
        });
    let reviewed = owner
        .inspect_evidence(&view, &targets[..1], None, 0)
        .await
        .unwrap();
    assert!(reviewed["content"].as_str().unwrap().contains("+sealed one"));
    assert!(view.tasks["one"].deliveries[0].approval.is_none());
    for path in ["main.txt", "../main.txt", "beta.txt", ".git/config"] {
        assert!(owner
            .inspect_evidence(&view, &targets[..1], Some(path), 0)
            .await
            .is_err());
    }
    assert!(owner
        .inspect_evidence(&view, &targets, None, 0)
        .await
        .is_err());
    assert!(owner
        .inspect_evidence(&view, &[("one".into(), 2)], None, 0)
        .await
        .is_err());
    view.tasks.get_mut("one").unwrap().deliveries[0]
        .evidence
        .source_digest = None;
    assert!(owner
        .inspect_evidence(&view, &targets[..1], None, 0)
        .await
        .is_err());
    assert_eq!(fs::read(checkout.join(".git/index")).unwrap(), index);
    assert!(!checkout.join("alpha.txt").exists());
}
