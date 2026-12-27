//! JBots policy for the shared native macOS archive installer.
use openbitfun_services_core::process_manager::create_command;
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs, io,
    io::{Read, Seek},
    os::{
        fd::AsRawFd,
        unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    },
    path::{Path, PathBuf},
    process::{Command, Output},
};

const APP: &str = "JBots.app";
const RUNNER: &str = "Contents/MacOS/JBots";
const BACKEND: &str = "Contents/Frameworks/libopenbitfun_desktop_lib.dylib";
const INFO: &str = "Contents/Info.plist";
const UI: &str = "Contents/Resources/nsh/bundle.nshc";
const BUNDLE_ID: &str = "com.jbots.desktop";
const QUARANTINE: &std::ffi::CStr = c"com.apple.quarantine";

pub(super) fn installed_bundle() -> io::Result<PathBuf> {
    if !crate::jbots::enabled() || mach_cpu(std::env::consts::ARCH).is_none() {
        return Err(manual());
    }
    let exe = std::env::current_exe()?.canonicalize()?;
    let bundle = super::bundle_of_executable(&exe)?;
    let parent = bundle.parent().ok_or_else(manual)?;
    if bundle.extension().is_none_or(|ext| ext != "app")
        || exe != bundle.join(RUNNER)
        || bundle.starts_with("/Volumes")
        || bundle
            .components()
            .any(|part| part.as_os_str() == "AppTranslocation")
    {
        return Err(manual());
    }
    let parent = CString::new(parent.as_os_str().as_bytes())?;
    // The C string lives until access returns. Reject protected installs instead
    // of asking a privileged process to copy from a user-controlled stage.
    if unsafe { libc::access(parent.as_ptr(), libc::W_OK | libc::X_OK) } != 0 {
        return Err(manual());
    }
    check_plist(&bundle, "CFBundleIdentifier", BUNDLE_ID)?;
    Ok(bundle)
}

pub(super) fn install(path: &Path, version: &str, sha256: &str) -> io::Result<()> {
    require_newer(version, crate::VERSION)?;
    if !path.is_absolute() {
        return Err(io::Error::other("Invalid JBots update archive path"));
    }
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::Error::other("Invalid JBots update digest"));
    }
    let target = installed_bundle()?;
    let parent = target.parent().ok_or_else(manual)?;
    let stage = tempfile::Builder::new()
        .prefix(".jbots-update-")
        .tempdir_in(parent)?;
    let mut archive = fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !archive.metadata()?.is_file() {
        return Err(io::Error::other(
            "JBots update archive is not a regular file",
        ));
    }
    // Verify and unpack the same private snapshot, not the mutable cache path.
    let mut snapshot = tempfile::tempfile_in(stage.path())?;
    io::copy(&mut archive, &mut snapshot)?;
    snapshot.rewind()?;
    check_sha256(&mut snapshot, sha256)?;
    snapshot.rewind()?;
    let app = super::unpack_bundle(io::BufReader::new(snapshot), stage.path(), Some(APP))?;
    check_candidate(&app, version)?;

    // If the previous restart failed or the app was updated while we staged,
    // do not replace an already-current (or newer) app on disk.
    if target.canonicalize()? != target {
        return Err(manual());
    }
    check_plist(&target, "CFBundleIdentifier", BUNDLE_ID)?;
    require_newer(version, &read_plist(&target, "CFBundleShortVersionString")?)?;
    preserve_quarantine(&archive, &target, &app)?;
    verify_signing(&target, &app)?;
    // Use the upstream rollback path. The local shell restarts through
    // LaunchServices, which applies normal macOS policy to the new bundle.
    super::super::publication::replace_bundle(&target, &app, stage)
}

fn manual() -> io::Error {
    io::Error::other("This macOS installation requires a manual JBots update")
}

fn checked(command: &mut Command, operation: &str) -> io::Result<String> {
    Ok(String::from_utf8_lossy(&checked_output(command, operation)?.stdout).into_owned())
}

fn checked_output(command: &mut Command, operation: &str) -> io::Result<Output> {
    let output = command
        .output()
        .map_err(|error| io::Error::other(format!("{operation}: {error}")))?;
    if output.status.success() {
        Ok(output)
    } else {
        Err(io::Error::other(format!(
            "{operation} ({}): {} {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim(),
            String::from_utf8_lossy(&output.stdout).trim(),
        )))
    }
}

fn check_sha256(mut reader: impl Read, expected: &str) -> io::Result<()> {
    let mut digest = Sha256::new();
    io::copy(&mut reader, &mut digest)?;
    if !format!("{:x}", digest.finalize()).eq_ignore_ascii_case(expected) {
        return Err(io::Error::other("JBots update archive SHA-256 mismatch"));
    }
    Ok(())
}

fn quarantine(file: &fs::File) -> io::Result<Option<Vec<u8>>> {
    let read = |ptr, len| {
        // The descriptor and any non-null buffer remain valid for the call.
        let size =
            unsafe { libc::fgetxattr(file.as_raw_fd(), QUARANTINE.as_ptr(), ptr, len, 0, 0) };
        usize::try_from(size).map_err(|_| io::Error::last_os_error())
    };
    let len = match read(std::ptr::null_mut(), 0) {
        Err(error) if error.raw_os_error() == Some(libc::ENOATTR) => return Ok(None),
        result => result?,
    };
    if len == 0 {
        return Ok(Some(Vec::new()));
    }
    let mut value = vec![0; len];
    let len = read(value.as_mut_ptr().cast(), value.len())?;
    value.truncate(len);
    Ok(Some(value))
}

fn set_quarantine(file: &fs::File, value: &[u8]) -> io::Result<()> {
    // The file and value remain valid until fsetxattr returns.
    let result = unsafe {
        libc::fsetxattr(
            file.as_raw_fd(),
            QUARANTINE.as_ptr(),
            value.as_ptr().cast(),
            value.len(),
            0,
            libc::XATTR_CREATE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn preserve_quarantine(archive: &fs::File, target: &Path, app: &Path) -> io::Result<()> {
    let app = fs::File::open(app)?;
    if quarantine(&app)?.is_some() {
        return Ok(());
    }
    // Read the archive attribute from the same opened file used for the snapshot.
    let value = match quarantine(archive)? {
        some @ Some(_) => some,
        None => quarantine(&fs::File::open(target)?)?,
    };
    if let Some(value) = value {
        set_quarantine(&app, &value)?;
    }
    Ok(())
}

fn require_newer(version: &str, current: &str) -> io::Result<()> {
    let parse = |value| semver::Version::parse(value).map_err(io::Error::other);
    if !parse(version)?.cmp_precedence(&parse(current)?).is_gt() {
        return Err(io::Error::other(
            "JBots update is not newer than the running application",
        ));
    }
    Ok(())
}

fn bundle_file(app: &Path, relative: &str) -> io::Result<PathBuf> {
    let path = app.join(relative);
    if !fs::symlink_metadata(&path)?.is_file()
        || path.canonicalize()? != app.canonicalize()?.join(relative)
    {
        return Err(io::Error::other(format!(
            "Invalid JBots bundle file: {relative}"
        )));
    }
    Ok(path)
}

fn read_plist(app: &Path, key: &str) -> io::Result<String> {
    let value = checked(
        create_command("/usr/bin/plutil")
            .args(["-extract", key, "raw", "-expect", "string", "-n", "-o", "-"])
            .arg(bundle_file(app, INFO)?),
        "Read JBots bundle metadata",
    )?;
    Ok(value)
}

fn check_plist(app: &Path, key: &str, expected: &str) -> io::Result<()> {
    if read_plist(app, key)? != expected {
        return Err(io::Error::other(format!("Unexpected JBots bundle {key}")));
    }
    Ok(())
}

fn mach_cpu(arch: &str) -> Option<u32> {
    match arch {
        "aarch64" => Some(0x0100_000c),
        "x86_64" => Some(0x0100_0007),
        _ => None,
    }
}

fn check_mach_o(mut reader: impl Read, cpu: u32, kind: u32) -> io::Result<()> {
    // The released runner and backend are thin, little-endian Mach-O 64.
    // Read the header directly: a normal install needn't have Xcode or lipo.
    let mut header = [0; 32];
    reader.read_exact(&mut header)?;
    let word = |offset: usize| u32::from_le_bytes(header[offset..offset + 4].try_into().unwrap());
    if word(0) != 0xfeed_facf || word(4) != cpu || word(12) != kind {
        return Err(io::Error::other(
            "Unexpected JBots Mach-O architecture or type",
        ));
    }
    Ok(())
}

fn check_candidate(app: &Path, version: &str) -> io::Result<()> {
    for (key, expected) in [
        ("CFBundleIdentifier", BUNDLE_ID),
        ("CFBundleExecutable", "JBots"),
        ("CFBundlePackageType", "APPL"),
        ("CFBundleShortVersionString", version),
        ("CFBundleVersion", version),
    ] {
        check_plist(app, key, expected)?;
    }
    bundle_file(app, UI)?;
    // Use the running slice: an Intel JBots under Rosetta must remain Intel.
    let cpu = mach_cpu(std::env::consts::ARCH).ok_or_else(manual)?;
    for (file, kind) in [(RUNNER, 2), (BACKEND, 6)] {
        check_mach_o(fs::File::open(bundle_file(app, file)?)?, cpu, kind)?;
    }

    Ok(())
}

fn verify_signing(installed: &Path, candidate: &Path) -> io::Result<()> {
    // Official ad-hoc bundles have no team; their publisher is authenticated
    // by the independent catalog and package signature, not by codesign.
    // A team-signed install must not be changed to ad-hoc or another team.
    let installed_team = signing_team(installed)?;
    let candidate_team = signing_team(candidate)?;
    if installed_team.is_some() && installed_team != candidate_team {
        return Err(io::Error::other(
            "JBots update changed the installed signing team",
        ));
    }
    let mut verify = create_command("/usr/bin/codesign");
    verify.args(["--verify", "--deep", "--strict"]);
    if let Some(team) = candidate_team {
        verify.arg("-R").arg(format!(
            "anchor apple generic and certificate leaf[subject.OU] = \"{team}\" and identifier \"{BUNDLE_ID}\""
        ));
    }
    checked(
        verify.arg(candidate),
        "Verify original JBots code signature",
    )?;
    Ok(())
}

fn signing_team(app: &Path) -> io::Result<Option<String>> {
    let output = checked_output(
        create_command("/usr/bin/codesign")
            .args(["--display", "--verbose=4"])
            .arg(app),
        "Read JBots code signing identity",
    )?;
    let report = String::from_utf8_lossy(&output.stderr);
    parse_signing_team(&report).map(|team| team.map(str::to_owned))
}

fn parse_signing_team(report: &str) -> io::Result<Option<&str>> {
    let field = |key| report.lines().find_map(|line| line.strip_prefix(key));
    if field("Identifier=") != Some(BUNDLE_ID) {
        return Err(io::Error::other("Unexpected JBots code signing identifier"));
    }
    match (field("Signature="), field("TeamIdentifier=")) {
        (Some("adhoc"), None | Some("not set")) => Ok(None),
        (_, Some(team))
            if team.len() == 10
                && team
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) =>
        {
            Ok(Some(team))
        }
        _ => Err(io::Error::other("Unrecognized JBots code signing identity")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_archive_requires_one_real_jbots_app_at_the_root() {
        for (dirs, link, valid) in [
            (&[APP][..], false, true),
            (&["OpenBitFun.app"][..], false, false),
            (&["jbots.app"][..], false, false),
            (&["nested/JBots.app"][..], false, false),
            (&[APP, "other.app"][..], false, false),
            (&[][..], true, false),
        ] {
            let stage = tempfile::tempdir().unwrap();
            let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
                Vec::new(),
                flate2::Compression::default(),
            ));
            for dir in dirs {
                tar.append_dir(dir, stage.path()).unwrap();
            }
            if link {
                let mut header = tar::Header::new_ustar();
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_size(0);
                tar.append_link(&mut header, APP, "/Applications").unwrap();
            }
            let archive = tar.into_inner().unwrap().finish().unwrap();
            let result = super::super::unpack_bundle(&archive[..], stage.path(), Some(APP));
            assert_eq!(result.is_ok(), valid, "{dirs:?}, symlink: {link}");
        }
    }

    #[test]
    fn bundle_metadata_must_not_be_a_symlink() {
        let root = tempfile::tempdir().unwrap();
        let app = root.path().join(APP);
        fs::create_dir_all(app.join("Contents")).unwrap();
        let fake = root.path().join("fake.plist");
        fs::write(&fake, b"not bundle metadata").unwrap();
        std::os::unix::fs::symlink(&fake, app.join(INFO)).unwrap();
        assert!(bundle_file(&app, INFO).is_err());
    }

    #[test]
    fn bundle_plist_checks_identity_and_both_versions() {
        let root = tempfile::tempdir().unwrap();
        let app = root.path().join(APP);
        fs::create_dir_all(app.join("Contents")).unwrap();
        fs::write(
            app.join(INFO),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
    <key>CFBundleIdentifier</key><string>com.jbots.desktop</string>
    <key>CFBundleShortVersionString</key><string>2.0.2</string>
    <key>CFBundleVersion</key><string>2.0.1</string>
</dict></plist>"#,
        )
        .unwrap();
        assert!(check_plist(&app, "CFBundleIdentifier", BUNDLE_ID).is_ok());
        assert!(check_plist(&app, "CFBundleIdentifier", "com.example.desktop").is_err());
        assert!(check_plist(&app, "CFBundleShortVersionString", "2.0.2").is_ok());
        assert!(check_plist(&app, "CFBundleVersion", "2.0.2").is_err());
    }

    #[test]
    fn quarantine_copies_from_archive_or_install_without_overwriting_candidate() {
        let root = tempfile::tempdir().unwrap();
        let archive = tempfile::NamedTempFile::new_in(root.path()).unwrap();
        let installed = root.path().join("old.app");
        let candidate = root.path().join(APP);
        let other = root.path().join("other.app");
        for path in [&installed, &candidate, &other] {
            fs::create_dir(path).unwrap();
        }
        let finder = b"0081;12345678;Finder;";
        let safari = b"0083;12345678;Safari;";
        set_quarantine(&fs::File::open(&installed).unwrap(), finder).unwrap();
        let scenario = |app: &Path, expected: &[u8]| {
            preserve_quarantine(archive.as_file(), &installed, app).unwrap();
            let file = fs::File::open(app).unwrap();
            assert_eq!(quarantine(&file).unwrap().as_deref(), Some(expected));
        };
        scenario(&candidate, finder);
        set_quarantine(archive.as_file(), safari).unwrap();
        scenario(&candidate, finder);
        scenario(&other, safari);
    }

    #[test]
    fn signing_identity_accepts_released_ad_hoc_and_recognizes_signed_teams() {
        let identity = "Identifier=com.jbots.desktop\n";
        let ad_hoc = format!("{identity}Signature=adhoc\nTeamIdentifier=not set\n");
        assert_eq!(parse_signing_team(&ad_hoc).unwrap(), None);
        let signed = format!("{identity}TeamIdentifier=ABC123DE45\n");
        assert_eq!(parse_signing_team(&signed).unwrap(), Some("ABC123DE45"));
        assert!(parse_signing_team(&ad_hoc.replace(BUNDLE_ID, "com.example.desktop")).is_err());
        assert!(parse_signing_team(&format!("{identity}TeamIdentifier=not set\n")).is_err());
    }

    #[test]
    fn archive_digest_detects_changed_bytes() {
        let sha = "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD";
        assert!(check_sha256(&b"abc"[..], sha).is_ok());
        assert!(check_sha256(&b"abd"[..], sha).is_err());
    }

    #[test]
    fn newer_version_excludes_same_version_build_metadata_and_downgrade() {
        assert!(require_newer("2.0.3", "2.0.2").is_ok());
        for version in ["2.0.2", "2.0.2+other", "2.0.1", "2.0.3/../JBots", ""] {
            assert!(require_newer(version, "2.0.2").is_err(), "{version}");
        }
    }

    #[test]
    fn checks_both_mach_o_architectures_and_roles() {
        for (arch, other) in [("aarch64", "x86_64"), ("x86_64", "aarch64")] {
            let cpu = mach_cpu(arch).unwrap();
            for kind in [2_u32, 6] {
                let mut header = [0; 32];
                header[..4].copy_from_slice(&0xfeed_facf_u32.to_le_bytes());
                header[4..8].copy_from_slice(&cpu.to_le_bytes());
                header[12..16].copy_from_slice(&kind.to_le_bytes());
                assert!(check_mach_o(&header[..], cpu, kind).is_ok());
                assert!(check_mach_o(&header[..], mach_cpu(other).unwrap(), kind).is_err());
                assert!(check_mach_o(&header[..], cpu, 1).is_err());
                assert!(check_mach_o(&header[..16], cpu, kind).is_err());
                header[..4].copy_from_slice(&[0xca, 0xfe, 0xba, 0xbe]);
                assert!(check_mach_o(&header[..], cpu, kind).is_err());
            }
        }
    }
}
