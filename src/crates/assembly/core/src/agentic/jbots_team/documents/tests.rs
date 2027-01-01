use super::super::{Member, ProjectKey, RoleBinding};
use super::*;
use std::{fs, os::unix::fs::symlink};

fn view() -> TeamView {
    let binding = |id: &str| RoleBinding {
        session_id: id.into(),
        epoch: 1,
    };
    let members = [("a", "甲"), ("b", "乙")]
        .into_iter()
        .map(|(id, name)| {
            (
                id.into(),
                Member {
                    id: id.into(),
                    name: name.into(),
                    responsibility: format!("work-{id}"),
                    binding: binding(id),
                    ready: true,
                    retired: false,
                    provisioning_error: None,
                },
            )
        })
        .collect();
    TeamView {
        id: "team".into(),
        project: ProjectKey {
            owner_runtime_id: "local".into(),
            canonical_workspace_id: "project".into(),
            repo_identity: "repo".into(),
        },
        lead: binding("lead"),
        original_mode: "agent".into(),
        revision: 3,
        dissolved: false,
        members,
        tasks: Default::default(),
    }
}

#[test]
fn project_then_profile_then_factory_and_no_silent_edits() {
    let root = tempfile::tempdir().unwrap();
    let profile = tempfile::tempdir().unwrap();
    let view = view();
    assert_eq!(context(root.path(), &view, None).unwrap(), "");
    assert!(!root.path().join(PROJECT).exists());
    let templates = profile.path().join("team-templates");
    fs::create_dir_all(templates.join("members")).unwrap();
    fs::write(templates.join("TEAM.md"), "profile").unwrap();
    fs::write(templates.join("members/甲.md"), "custom {{name}}").unwrap();
    write(root.path(), "WORKFLOW.md", "project", None).unwrap();
    initialize(root.path(), &view, profile.path()).unwrap();
    fs::write(templates.join("TEAM.md"), "later").unwrap();
    initialize(root.path(), &view, profile.path()).unwrap();
    assert_eq!(read(root.path(), "TEAM.md").unwrap().content, "profile");
    assert_eq!(read(root.path(), "WORKFLOW.md").unwrap().content, "project");
    let a = read(root.path(), "members/a.md").unwrap().content;
    assert!(a.contains("custom 甲") && a.contains("work-a"));
    assert!(read(root.path(), "members/b.md")
        .unwrap()
        .content
        .contains("work-b"));
    let next = tempfile::tempdir().unwrap();
    initialize(next.path(), &view, profile.path()).unwrap();
    assert_eq!(read(next.path(), "TEAM.md").unwrap().content, "later");
    assert_eq!(read(next.path(), "WORKFLOW.md").unwrap().content, WORKFLOW);
}

#[test]
fn member_projection_excludes_other_profiles_and_unaddressed_documents() {
    let root = tempfile::tempdir().unwrap();
    let view = view();
    let profile = tempfile::tempdir().unwrap();
    initialize(root.path(), &view, profile.path()).unwrap();
    write(root.path(), "shared/all.md", "all-content", None).unwrap();
    let scoped = write(
        root.path(),
        "shared/contract.md",
        "<!-- members: a -->\nrestricted-content",
        None,
    )
    .unwrap();
    let a = context(root.path(), &view, Some("a")).unwrap();
    assert!(a.contains("all-content") && a.contains(&scoped.digest) && a.contains("work-a"));
    assert!(!a.contains("work-b"));
    let b = context(root.path(), &view, Some("b")).unwrap();
    assert!(!b.contains("restricted-content") && !b.contains(&scoped.digest));
    assert!(context(root.path(), &view, None)
        .unwrap()
        .contains("restricted-content"));
    assert!(context(root.path(), &view, Some("unknown")).is_err());
}

#[test]
fn non_clobber_digest_guard_and_external_edits() {
    let root = tempfile::tempdir().unwrap();
    let file = "shared/test.md";
    let initial = write(root.path(), file, "first", None).unwrap();
    assert!(write(root.path(), file, "duplicate", None).is_err());
    let updated = write(root.path(), file, "second", Some(&initial.digest)).unwrap();
    fs::write(root.path().join(PROJECT).join(file), "external").unwrap();
    assert!(matches!(
        write(root.path(), file, "third", Some(&updated.digest)),
        Err(TeamError::Conflict(_))
    ));
    assert_eq!(read(root.path(), file).unwrap().content, "external");
    assert!(write(root.path(), "TEAM.md", &"x".repeat(MAX_BYTES + 1), None).is_err());
}

#[test]
fn path_escape_and_nonregular_files_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    let profile = tempfile::tempdir().unwrap();
    for path in [
        "../TEAM.md",
        "/TEAM.md",
        "shared/../file.md",
        "shared/a\\b.md",
        "members/.git.md",
        "shared/nested/doc.md",
        "TEAM.txt",
    ] {
        assert!(write(root.path(), path, "unsafe", None).is_err(), "{path}");
    }
    let dir = root.path().join(PROJECT);
    fs::create_dir_all(&dir).unwrap();
    symlink(profile.path(), dir.join("shared")).unwrap();
    assert!(write(root.path(), "shared/doc.md", "unsafe", None).is_err());
    assert!(!profile.path().join("doc.md").exists());
    let outside = profile.path().join("external.md");
    fs::write(&outside, "external").unwrap();
    symlink(&outside, dir.join("TEAM.md")).unwrap();
    fs::hard_link(&outside, dir.join("WORKFLOW.md")).unwrap();
    assert!(read(root.path(), "TEAM.md").is_err());
    assert!(read(root.path(), "WORKFLOW.md").is_err());
}

#[test]
fn edited_role_updates_untouched_member_only() {
    let root = tempfile::tempdir().unwrap();
    let profile = tempfile::tempdir().unwrap();
    let view = view();
    initialize(root.path(), &view, profile.path()).unwrap();
    let original = &view.members["a"];
    let mut after = original.clone();
    after.name = "new name".into();
    after.responsibility = "new work".into();
    sync_member_in(root.path(), original, &after, profile.path()).unwrap();
    let updated = read(root.path(), "members/a.md").unwrap();
    assert!(updated.content.contains("new name") && updated.content.contains("new work"));
    assert!(!updated.content.contains("work-a"));
    assert!(sync_member_in(root.path(), &after, &view.members["b"], profile.path()).is_err());
    let manual = format!("{}\nmanual instructions", updated.content);
    fs::write(root.path().join(PROJECT).join("members/a.md"), &manual).unwrap();
    assert!(matches!(
        sync_member_in(root.path(), &after, original, profile.path()),
        Err(TeamError::Conflict(_))
    ));
    assert_eq!(read(root.path(), "members/a.md").unwrap().content, manual);
}
