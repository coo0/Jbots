use super::{
    local::{admin_dir, head, read_git, relative_path},
    Error, Request, Result, Snapshot,
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};

/// Capture the exact index flags/entries and bytes of user changes outside the
/// approved paths. Caller holds the host's worktree and Git writer lease.
pub async fn snapshot(request: &Request) -> Result<Snapshot> {
    let path = &request.delivery.tree.plan.repository.checkout;
    let branch = read_git(path, &["symbolic-ref", "--quiet", "HEAD"])
        .await?
        .trim_end()
        .to_owned();
    let head = head(path).await?;
    let git_dir = admin_dir(path).await?;
    for state in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-apply",
        "rebase-merge",
        "sequencer",
        "BISECT_START",
        "index.lock",
    ] {
        match tokio::fs::symlink_metadata(git_dir.join(state)).await {
            Ok(_) => return Err(Error::Refused("another Git operation is in progress")),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(io(e)),
        }
    }
    let index = read_git(path, &["ls-files", "-v", "--stage", "-z"]).await?;
    let status = read_git(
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
    )
    .await?;
    let targets: BTreeSet<String> = request
        .delivery
        .changes
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    let mut attr_args = vec![
        "check-attr",
        "-z",
        "filter",
        "working-tree-encoding",
        "ident",
        "text",
        "eol",
        "--",
    ];
    attr_args.extend(targets.iter().map(String::as_str));
    let attributes = read_git(path, &attr_args).await?;
    let attributes = fields(&attributes)?;
    let mut attrs = attributes.chunks_exact(3);
    if attributes.len() != targets.len() * 15
        || !attrs.remainder().is_empty()
        || attrs.any(|entry| !matches!(entry[2], "unspecified" | "unset"))
    {
        return Err(Error::Unsupported(
            "task path uses a Git checkout filter or conversion",
        ));
    }
    let root = path.clone();
    let (task_paths_clean, unrelated) =
        tokio::task::spawn_blocking(move || fingerprint(&root, &targets, &index, &status))
            .await
            .map_err(io)??;
    Ok(Snapshot {
        branch,
        head,
        unrelated,
        task_paths_clean,
    })
}

fn fields(raw: &str) -> Result<Vec<&str>> {
    if !raw.is_empty() && !raw.ends_with('\0') {
        return Err(Error::Refused("truncated Git snapshot"));
    }
    Ok(raw.split_terminator('\0').collect())
}

fn overlaps(a: &str, b: &str) -> bool {
    let a = a.to_lowercase();
    let b = b.to_lowercase();
    a == b
        || a.strip_prefix(b.as_str())
            .is_some_and(|tail| tail.starts_with('/'))
        || b.strip_prefix(a.as_str())
            .is_some_and(|tail| tail.starts_with('/'))
}

fn fingerprint(
    root: &Path,
    targets: &BTreeSet<String>,
    index: &str,
    status: &str,
) -> Result<(bool, String)> {
    let mut clean = true;
    let mut digest = Sha256::new();
    let mut budget = 64 * 1024 * 1024;
    for entry in fields(index)? {
        let (meta, name) = entry
            .split_once('\t')
            .ok_or(Error::Refused("invalid Git index entry"))?;
        if name.contains('\u{fffd}') {
            return Err(Error::Unsupported("index path is not losslessly encoded"));
        }
        let names = meta.split_ascii_whitespace().collect::<Vec<_>>();
        if names.len() != 4
            || names[0] != "H"
            || names[3] != "0"
            || !matches!(names[1], "100644" | "100755")
        {
            return Err(Error::Unsupported(
                "sparse, special or conflicted index entries",
            ));
        }
        if targets.iter().any(|path| overlaps(path, name)) {
            if !targets.contains(name) {
                return Err(Error::Unsupported("task path aliases another indexed path"));
            }
        } else {
            hash_field(&mut digest, entry.as_bytes());
        }
    }
    hash_field(&mut digest, b"status");
    for row in fields(status)? {
        let kind = row
            .get(..3)
            .filter(|code| code.ends_with(' '))
            .ok_or(Error::Refused("invalid Git status record"))?;
        let name = row[3..].trim_end_matches('/');
        if !relative_path(name) {
            return Err(Error::Unsupported("cannot safely inspect a dirty path"));
        }
        if targets.iter().any(|path| overlaps(path, name)) {
            clean = false;
            continue;
        }
        hash_field(&mut digest, kind.as_bytes());
        hash_field(&mut digest, name.as_bytes());
        hash_file(root, name, &mut budget, &mut digest)?;
    }
    for name in targets {
        checked_path(root, name)?;
    }
    Ok((clean, format!("{:x}", digest.finalize())))
}

fn checked_path(root: &Path, name: &str) -> Result<(PathBuf, Option<fs::Metadata>)> {
    if !relative_path(name) {
        return Err(Error::Refused("invalid repository relative path"));
    }
    let mut path = root.to_path_buf();
    let mut components = name.split('/').peekable();
    while let Some(component) = components.next() {
        path.push(component);
        match fs::symlink_metadata(&path) {
            Ok(meta) if components.peek().is_none() && meta.is_file() => {
                return Ok((path, Some(meta)))
            }
            Ok(meta) if components.peek().is_some() && meta.is_dir() => {
                match fs::symlink_metadata(path.join(".git")) {
                    Ok(_) => {
                        return Err(Error::Unsupported(
                            "nested repository on task or dirty path",
                        ))
                    }
                    Err(e) if e.kind() == ErrorKind::NotFound => {}
                    Err(e) => return Err(io(e)),
                }
            }
            Ok(_) => return Err(Error::Unsupported("non-regular task or dirty path")),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok((path, None)),
            Err(e) => return Err(io(e)),
        }
    }
    Err(Error::Refused("empty repository relative path"))
}

fn hash_file(root: &Path, name: &str, budget: &mut u64, digest: &mut Sha256) -> Result<()> {
    let (path, metadata) = checked_path(root, name)?;
    let Some(meta) = metadata else {
        hash_field(digest, b"absent");
        return Ok(());
    };
    *budget = budget.checked_sub(meta.len()).ok_or(Error::Unsupported(
        "dirty files exceed the verification budget",
    ))?;
    hash_field(digest, b"file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        hash_field(digest, &meta.permissions().mode().to_le_bytes());
    }
    #[cfg(not(unix))]
    hash_field(digest, &[u8::from(meta.permissions().readonly())]);
    let mut reader = fs::File::open(path).map_err(io)?.take(meta.len() + 1);
    let mut file_hash = Sha256::new();
    let mut size = 0;
    let mut buffer = [0u8; 16384];
    loop {
        let n = reader.read(&mut buffer).map_err(io)?;
        if n == 0 {
            break;
        }
        file_hash.update(&buffer[..n]);
        size += n as u64;
    }
    if size != meta.len() {
        return Err(Error::Refused("worktree file changed while checking"));
    }
    hash_field(digest, &file_hash.finalize());
    Ok(())
}

fn hash_field(digest: &mut Sha256, field: &[u8]) {
    digest.update((field.len() as u64).to_le_bytes());
    digest.update(field);
}

fn io(error: impl std::fmt::Display) -> Error {
    Error::Provider(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_keeps_unrelated_index_and_dirty_bytes_but_not_task_changes() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::write(root.join("other"), b"first").unwrap();
        let targets = BTreeSet::from(["task".into()]);
        let index = "H 100644 aaa 0\tother\0H 100644 bbb 0\ttask\0";
        let (clean, before) = fingerprint(root, &targets, index, "MM other\0").unwrap();
        assert!(clean);
        let (clean, intermediate) = fingerprint(
            root,
            &targets,
            &index.replace("bbb", "ccc"),
            "MM other\0M  task\0",
        )
        .unwrap();
        assert!(!clean);
        assert_eq!(before, intermediate);
        fs::write(root.join("other"), b"second").unwrap();
        assert_ne!(
            before,
            fingerprint(root, &targets, index, "MM other\0").unwrap().1
        );
    }

    #[test]
    fn fingerprint_refuses_case_aliases_and_conflicted_index() {
        let directory = tempfile::tempdir().unwrap();
        let targets = BTreeSet::from(["dir/task".into()]);
        for index in ["H 100644 aaa 0\tDIR/Task\0", "M 100644 aaa 2\tother\0"] {
            assert!(fingerprint(directory.path(), &targets, index, "").is_err());
        }
        assert!(
            !fingerprint(directory.path(), &targets, "", "!! DIR/\0")
                .unwrap()
                .0
        );
    }
}
