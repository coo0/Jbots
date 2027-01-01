use super::*;
use std::{
    path::Path,
    sync::{Mutex, MutexGuard},
};

struct Slot<T>(Mutex<T>);

impl<T> Slot<T> {
    fn new(value: T) -> Self {
        Self(Mutex::new(value))
    }
    fn borrow(&self) -> MutexGuard<'_, T> {
        self.0.lock().unwrap()
    }
    fn borrow_mut(&self) -> MutexGuard<'_, T> {
        self.borrow()
    }
    fn replace(&self, value: T) -> T {
        std::mem::replace(&mut *self.borrow(), value)
    }
    fn set(&self, value: T) {
        *self.borrow() = value;
    }
}

impl<T: Copy> Slot<T> {
    fn get(&self) -> T {
        *self.borrow()
    }
}

fn base() -> String {
    "a".repeat(40)
}
fn candidate() -> String {
    "c".repeat(40)
}

fn request() -> Request {
    let root = if cfg!(windows) {
        Path::new("C:/f02-fixture")
    } else {
        Path::new("/f02-fixture")
    };
    let delivery = Delivery {
        tree: TaskTree {
            plan: TreePlan {
                repository: Repository {
                    owner_runtime: "runtime".into(),
                    checkout: root.join("repo"),
                    common_git_dir: root.join("repo/.git"),
                },
                team_id: "team".into(),
                task_id: "task".into(),
                branch: "refs/heads/develop".into(),
                base: base(),
                path: root.join("trees/task"),
            },
            admin_dir: root.join("repo/.git/worktrees/task"),
        },
        attempt: 2,
        version: 18,
        source_commit: "d".repeat(40),
        artifact_digest: "e".repeat(64),
        changes: [Change {
            path: "src/app.bin".into(),
            before_mode: "100644".into(),
            before_oid: "1".repeat(40),
            after_mode: "100755".into(),
            after_oid: "2".repeat(40),
        }]
        .into(),
    };
    Request {
        operation_id: "publish-18".into(),
        lead_epoch: 3,
        branch: "refs/heads/develop".into(),
        approval: Approval {
            id: "accepted-18".into(),
            actor: "user".into(),
            delivery: delivery.clone(),
        },
        delivery,
    }
}

struct Fake {
    request: Request,
    log: Slot<Option<Record>>,
    snapshot: Slot<Snapshot>,
    permitted: Slot<bool>,
    lease: Slot<bool>,
    modified_commit: Slot<bool>,
    fail_publish: Slot<bool>,
    lose_commit_receipt: Slot<bool>,
    fail_cleanup: Slot<bool>,
    builds: Slot<u32>,
    publications: Slot<u32>,
    cleanups: Slot<u32>,
}

impl Fake {
    fn new() -> Self {
        let request = request();
        Self {
            snapshot: Slot::new(Snapshot {
                branch: request.branch.clone(),
                head: base(),
                unrelated: "staged-and-unstaged-users-files".into(),
                task_paths_clean: true,
            }),
            request,
            log: Slot::new(None),
            permitted: Slot::new(true),
            lease: Slot::new(true),
            modified_commit: Slot::new(false),
            fail_publish: Slot::new(false),
            lose_commit_receipt: Slot::new(false),
            fail_cleanup: Slot::new(false),
            builds: Slot::new(0),
            publications: Slot::new(0),
            cleanups: Slot::new(0),
        }
    }
}

#[async_trait::async_trait]
impl IntegrationPort for Fake {
    async fn require_write_lease(&self, _: &Repository) -> Result<()> {
        if !self.lease.get() {
            return Err(Error::Unsupported("lease unavailable"));
        }
        Ok(())
    }

    async fn authorize(&self, request: &Request) -> Result<()> {
        if !self.permitted.get()
            || request.approval != self.request.approval
            || request.lead_epoch != self.request.lead_epoch
        {
            return Err(Error::Refused("untrusted or stale permission"));
        }
        Ok(())
    }

    async fn load(&self, request: &Request) -> Result<Option<Record>> {
        Ok(self
            .log
            .borrow()
            .as_ref()
            .filter(|r| r.request.operation_id == request.operation_id)
            .cloned())
    }

    async fn save(&self, previous: Option<&Record>, next: &Record) -> Result<()> {
        if self.log.borrow().as_ref() != previous {
            return Err(Error::Refused("repository or approval already reserved"));
        }
        if matches!(&next.phase, Phase::Committed { .. }) && self.lose_commit_receipt.replace(false)
        {
            return Err(Error::Provider("receipt not saved".into()));
        }
        self.log.replace(Some(next.clone()));
        Ok(())
    }

    async fn snapshot(&self, _: &Request) -> Result<Snapshot> {
        Ok(self.snapshot.borrow().clone())
    }

    async fn candidate(&self, _: &Record) -> Result<String> {
        self.builds.set(self.builds.get() + 1);
        Ok(candidate())
    }

    async fn inspect(&self, _: &Repository, _: &str) -> Result<CommitEvidence> {
        let changes = if self.modified_commit.get() {
            BTreeSet::new()
        } else {
            self.request.delivery.changes.clone()
        };
        Ok(CommitEvidence {
            parents: vec![base()],
            changes,
        })
    }

    async fn publish(&self, record: &Record, commit: &str) -> Result<()> {
        assert_eq!(self.log.borrow().as_ref(), Some(record));
        assert_eq!(
            record.phase,
            Phase::Publishing {
                commit: commit.into()
            }
        );
        self.publications.set(self.publications.get() + 1);
        if self.fail_publish.get() {
            self.snapshot.borrow_mut().task_paths_clean = false;
            return Err(Error::Recovery("index modified, ref not published"));
        }
        self.snapshot.borrow_mut().head = commit.into();
        Ok(())
    }

    async fn cleanup(&self, record: &Record) -> Result<()> {
        assert_eq!(self.log.borrow().as_ref(), Some(record));
        assert!(matches!(&record.phase, Phase::Committed { .. }));
        self.cleanups.set(self.cleanups.get() + 1);
        if self.fail_cleanup.replace(false) {
            return Err(Error::Recovery("retained unknown file"));
        }
        Ok(())
    }
}

#[tokio::test]
async fn stale_or_untrusted_acceptance_and_missing_lease_do_not_write() {
    let port = Fake::new();
    let mut newer = port.request.clone();
    newer.delivery.version += 1;
    assert!(matches!(
        integrate(&port, &newer).await,
        Err(Error::Refused(_))
    ));
    let mut wrong_artifact = port.request.clone();
    wrong_artifact.delivery.artifact_digest = "f".repeat(64);
    assert!(matches!(
        integrate(&port, &wrong_artifact).await,
        Err(Error::Refused(_))
    ));
    let mut old_lead = port.request.clone();
    old_lead.lead_epoch -= 1;
    assert!(matches!(
        integrate(&port, &old_lead).await,
        Err(Error::Refused(_))
    ));
    port.permitted.set(false);
    assert!(integrate(&port, &port.request).await.is_err());
    port.lease.set(false);
    assert!(matches!(
        integrate(&port, &port.request).await,
        Err(Error::Unsupported(_))
    ));
    assert!(port.log.borrow().is_none());
    assert_eq!(port.publications.get(), 0);
}

#[tokio::test]
async fn dirty_overlap_head_movement_and_hook_drift_do_not_publish() {
    let port = Fake::new();
    port.snapshot.borrow_mut().task_paths_clean = false;
    assert!(integrate(&port, &port.request).await.is_err());
    port.snapshot.borrow_mut().task_paths_clean = true;
    port.snapshot.borrow_mut().head = "b".repeat(40);
    assert!(integrate(&port, &port.request).await.is_err());
    assert_eq!(port.builds.get(), 0);
    port.snapshot.borrow_mut().head = base();
    port.modified_commit.set(true);
    assert!(integrate(&port, &port.request).await.is_err());
    assert_eq!(port.builds.get(), 1);
    assert_eq!(port.publications.get(), 0);
    assert_eq!(port.cleanups.get(), 0);
}

#[tokio::test]
async fn published_receipt_recovered_and_cleanup_retried_without_second_commit() {
    let port = Fake::new();
    port.lose_commit_receipt.set(true);
    port.fail_cleanup.set(true);
    assert!(integrate(&port, &port.request).await.is_err());
    assert_eq!(port.cleanups.get(), 0);
    assert!(matches!(
        integrate(&port, &port.request).await.unwrap(),
        Outcome::CommittedPendingCleanup { .. }
    ));
    let expected = Outcome::Complete {
        commit: candidate(),
    };
    assert_eq!(integrate(&port, &port.request).await.unwrap(), expected);
    assert_eq!(integrate(&port, &port.request).await.unwrap(), expected);
    let mut replay = port.request.clone();
    replay.operation_id = "replay".into();
    assert!(integrate(&port, &replay).await.is_err());
    assert_eq!(port.builds.get(), 1);
    assert_eq!(port.publications.get(), 1);
    assert_eq!(port.cleanups.get(), 2);
    assert_eq!(
        port.snapshot.borrow().unrelated,
        "staged-and-unstaged-users-files"
    );
}

#[tokio::test]
async fn partial_publication_retains_evidence_and_is_never_replayed() {
    let port = Fake::new();
    port.fail_publish.set(true);
    assert!(matches!(
        integrate(&port, &port.request).await,
        Err(Error::Recovery(_))
    ));
    assert!(matches!(
        integrate(&port, &port.request).await,
        Err(Error::Recovery(_))
    ));
    assert_eq!(port.publications.get(), 1);
    assert_eq!(port.cleanups.get(), 0);
    assert!(matches!(
        &port.log.borrow().as_ref().unwrap().phase,
        Phase::Publishing { .. }
    ));
}

#[test]
fn git_raw_manifest_covers_modes_and_both_rename_ends_and_refuses_special_paths() {
    let old = "1".repeat(40);
    let new = "2".repeat(40);
    let zero = "0".repeat(40);
    let raw = format!(
        ":100644 000000 {old} {zero} D\0old.bin\0:000000 100755 {zero} {new} A\0new file.bin\0"
    );
    let parsed = local::parse_diff(&raw).unwrap();
    assert_eq!(parsed.len(), 2);
    assert!(parsed.iter().any(|entry| entry.after_mode == "100755"));
    assert!(local::parse_diff(raw.trim_end_matches('\0')).is_err());
    for path in [
        "a/../b",
        "a/.git/config",
        "a/.gitattributes",
        "a\\b",
        "file:stream",
        "a\u{fffd}",
    ] {
        assert!(local::parse_diff(&format!(":100644 100755 {old} {new} M\0{path}\0")).is_err());
    }
    assert!(local::parse_diff(&format!(":100644 120000 {old} {new} T\0link\0")).is_err());
}
