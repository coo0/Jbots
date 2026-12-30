//! Accounts approved to use the LocalSystem desktop host.
//!
//! The list lives in the protected service directory. Adding an account takes
//! an administrator (the UAC prompt of the installer). An account can only
//! remove itself.

use std::io::Write;
use std::path::Path;

pub(super) const FILE_NAME: &str = "desktop-users";

/// A string SID such as `S-1-5-21-…-1001`. It is passed on a command line and
/// stored one per line, so nothing else is accepted.
pub(super) fn valid_sid(sid: &str) -> bool {
    sid.len() <= 184
        && sid.strip_prefix("S-1-").is_some_and(|rest| {
            rest.split('-')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        })
}

fn read(dir: &Path) -> std::io::Result<Vec<String>> {
    match std::fs::read_to_string(dir.join(FILE_NAME)) {
        Ok(text) => Ok(text
            .lines()
            .map(str::trim)
            .filter(|line| valid_sid(line))
            .map(str::to_owned)
            .collect()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

fn write(dir: &Path, users: &[String]) -> std::io::Result<()> {
    let mut staged = tempfile::NamedTempFile::new_in(dir)?;
    for sid in users {
        writeln!(staged, "{sid}")?;
    }
    staged.persist(dir.join(FILE_NAME))?;
    Ok(())
}

pub(super) fn is_authorized(dir: &Path, sid: &str) -> bool {
    valid_sid(sid) && read(dir).is_ok_and(|users| users.iter().any(|user| user == sid))
}

pub(super) fn authorize(dir: &Path, sid: &str) -> std::io::Result<()> {
    if !valid_sid(sid) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid account identifier",
        ));
    }
    let mut users = read(dir)?;
    if users.iter().any(|user| user == sid) {
        return Ok(());
    }
    users.push(sid.to_owned());
    write(dir, &users)
}

pub(super) fn revoke(dir: &Path, sid: &str) -> std::io::Result<()> {
    let mut users = read(dir)?;
    let before = users.len();
    users.retain(|user| user != sid);
    if users.len() == before {
        return Ok(());
    }
    write(dir, &users)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts_are_approved_and_withdrawn_independently() {
        let dir = tempfile::tempdir().unwrap();
        let (alice, bob) = ("S-1-5-21-1-2-3-1001", "S-1-12-1-9-8-7-6");
        assert!(!is_authorized(dir.path(), alice));
        revoke(dir.path(), alice).unwrap();
        authorize(dir.path(), alice).unwrap();
        authorize(dir.path(), alice).unwrap();
        authorize(dir.path(), bob).unwrap();
        assert_eq!(read(dir.path()).unwrap(), [alice, bob]);
        assert!(!is_authorized(dir.path(), "S-1-5-21-1-2-3-100"));
        revoke(dir.path(), alice).unwrap();
        assert!(!is_authorized(dir.path(), alice));
        assert!(is_authorized(dir.path(), bob));
    }

    #[test]
    fn malformed_accounts_never_match_or_reach_the_file() {
        let dir = tempfile::tempdir().unwrap();
        for sid in [
            "",
            "S-1-",
            "S-1-5--1",
            "S-1-5-21\nS-1-5-18",
            "S-1-5-21 --log x",
            "alice",
        ] {
            assert!(!valid_sid(sid), "accepted {sid:?}");
            assert!(authorize(dir.path(), sid).is_err());
        }
        std::fs::write(dir.path().join(FILE_NAME), "garbage\n\n").unwrap();
        assert!(!is_authorized(dir.path(), "garbage"));
        assert!(!is_authorized(dir.path(), ""));
    }
}
