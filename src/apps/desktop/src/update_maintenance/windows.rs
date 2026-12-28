//! Windows locks the running bundle. A detached helper waits for clean exit,
//! publishes the already verified bundle, and relaunches as the same user.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use openbitfun_services_core::process_manager::create_detached_command;

use crate::api::update_api::{self, PendingUpdateRecord};

use super::{
    portable::{self, Format},
    PortableHandoff,
};

pub(super) fn handoff(
    archive: &Path,
    version: &str,
    receipt: &Path,
) -> io::Result<PortableHandoff> {
    handoff_zip(archive, version, receipt, None)
}

pub(super) fn jbots_supported() -> bool {
    jbots_installation().is_ok()
}

fn jbots_installation() -> io::Result<(PathBuf, bool)> {
    let invalid = || io::Error::other("Expected a local JBots Windows x64 installation");
    if !crate::jbots::enabled() || !cfg!(target_arch = "x86_64") {
        return Err(invalid());
    }
    let runner = std::env::current_exe()?;
    let target = runner.parent().ok_or_else(invalid)?;
    if !matches!(target.components().next(), Some(std::path::Component::Prefix(prefix))
        if matches!(prefix.kind(), std::path::Prefix::Disk(_)))
        || target.parent().is_none()
        || !runner.ends_with("jbots-desktop.exe")
    {
        return Err(invalid());
    }
    let manifest = target.join("openbitfun-package.json");
    for path in target
        .ancestors()
        .chain([runner.as_path(), manifest.as_path()])
    {
        // FILE_ATTRIBUTE_REPARSE_POINT, including directory junctions.
        if fs::symlink_metadata(path)?.file_attributes() & 0x400 != 0 {
            return Err(invalid());
        }
    }
    let info: serde_json::Value = serde_json::from_slice(&fs::read(manifest)?)?;
    if info["bundleId"] != "com.jbots.desktop"
        || info["productId"] != "jbots"
        || info["dataNamespace"] != "jbots"
        || info["executable"] != "jbots-desktop.exe"
        || info["version"] != crate::VERSION
        || !(info["target"].is_null() || info["target"] == "x86_64-pc-windows-msvc")
    {
        return Err(invalid());
    }
    Ok((target.into(), portable::is_setup_managed(target)?))
}

// Retain the installation lock until the desktop exits or cancels the handoff.
static JBOTS_HANDOFF: std::sync::Mutex<Option<PortableHandoff>> = std::sync::Mutex::new(None);

pub(super) fn jbots_cancel_handoff() -> Result<(), String> {
    let mut active = JBOTS_HANDOFF
        .lock()
        .map_err(|_| "JBots handoff state is unavailable")?;
    if let Some(handoff) = active.as_mut() {
        // Never drop the lock or remove staging while the helper is still alive.
        super::stop_helper(&mut handoff.child).map_err(|error| error.to_string())?;
        handoff.remove_stage()?;
        *active = None;
    }
    Ok(())
}

/// The caller holds the catalog lock and exits only after the helper is ready.
pub(super) async fn jbots_install(path: &Path, version: &str, sha256: &str) -> Result<(), String> {
    if !path.is_absolute() || version.is_empty() {
        return Err("Invalid JBots update request".into());
    }
    let (path, version, sha256) = (path.to_owned(), version.to_owned(), sha256.to_owned());
    tokio::task::spawn_blocking(move || {
        use sha2::{Digest, Sha256};
        let mut active = JBOTS_HANDOFF
            .try_lock()
            .map_err(|_| io::Error::other("Update busy"))?;
        if let Some(previous) = active.as_mut() {
            if previous.child.try_wait()?.is_none() {
                return Err(io::Error::other("JBots update already pending"));
            }
            *active = None;
        }
        let (target, setup) = jbots_installation()?;
        // Deny writes/deletion until the helper has opened its own read handle.
        let verify = |file: &Path| -> io::Result<File> {
            let mut handle = OpenOptions::new().read(true).share_mode(1).open(file)?;
            let mut hash = Sha256::new();
            io::copy(&mut handle, &mut hash)?;
            if !format!("{:x}", hash.finalize()).eq_ignore_ascii_case(&sha256) {
                return Err(io::Error::other("JBots update package digest mismatch"));
            }
            Ok(handle)
        };
        let receipt = path.with_file_name(update_api::RECEIPT_NAME);
        *active = Some(if setup {
            let cache = receipt
                .parent()
                .ok_or_else(|| io::Error::other("Missing update cache"))?;
            let canonical_cache = cache.canonicalize()?;
            let canonical_target = target.canonicalize()?;
            if canonical_cache.starts_with(&canonical_target) {
                return Err(io::Error::other(
                    "The update cache is inside the installation",
                ));
            }
            let (stage, lock, lock_path) = setup_stage(&receipt)?;
            let installer = stage.path().join("JBots-setup.exe");
            fs::copy(&path, &installer)?;
            let _verified = verify(&installer)?;
            validate_setup(&installer)?;
            start_helper(
                stage,
                lock,
                &lock_path,
                &target,
                &version,
                &receipt,
                Payload::JBotsSetup(&installer, &sha256),
            )?
        } else {
            let _verified = verify(&path)?;
            handoff_zip(&path, &version, &receipt, Some(&sha256))?
        });
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())
}

enum Payload<'a> {
    Portable,
    Setup(&'a Path),
    JBotsZip(&'a Path, &'a str),
    JBotsSetup(&'a Path, &'a str),
}

fn handoff_zip(
    archive: &Path,
    version: &str,
    receipt: &Path,
    jbots_digest: Option<&str>,
) -> io::Result<PortableHandoff> {
    let (format, payload) = match jbots_digest {
        Some(digest) => (Format::JBotsZip, Payload::JBotsZip(archive, digest)),
        None => (Format::Zip, Payload::Portable),
    };
    let (stage, lock, target, _) = portable::stage(archive, format, version)?;
    let install_parent = target
        .parent()
        .ok_or_else(|| io::Error::other("Missing install parent"))?;
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::other("Missing install name"))?;
    let lock_path = install_parent.join(format!(".{}.update.lock", name.to_string_lossy()));
    start_helper(stage, lock, &lock_path, &target, version, receipt, payload)
}

pub(super) fn validate_setup(path: &Path) -> io::Result<()> {
    let mut magic = [0; 2];
    File::open(path)?.read_exact(&mut magic)?;
    if &magic != b"MZ" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The Windows setup package is not an executable",
        ));
    }
    Ok(())
}

pub(super) fn handoff_setup(
    archive: &Path,
    record: &PendingUpdateRecord,
    pubkey: &str,
    receipt: &Path,
) -> Result<PortableHandoff, String> {
    let runner = std::env::current_exe().map_err(|error| error.to_string())?;
    let target = runner.parent().ok_or("Missing installation directory")?;
    if !portable::is_setup_managed(target).map_err(|error| error.to_string())? {
        return Err("This application is no longer managed by Windows Setup".into());
    }
    let (stage, lock, lock_path) = setup_stage(receipt).map_err(|error| error.to_string())?;
    let installer = stage.path().join("OpenBitFun-setup.exe");
    fs::copy(archive, &installer).map_err(|error| error.to_string())?;
    // Keep writes and deletion denied until the helper opens its own read handle.
    let _verified = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&installer)
        .map_err(|error| error.to_string())?;
    update_api::verify_package_file(&installer, record, pubkey)?;
    start_helper(
        stage,
        lock,
        &lock_path,
        target,
        &record.version,
        receipt,
        Payload::Setup(&installer),
    )
    .map_err(|error| error.to_string())
}

fn setup_stage(receipt: &Path) -> io::Result<(tempfile::TempDir, File, PathBuf)> {
    let cache = receipt
        .parent()
        .ok_or_else(|| io::Error::other("Missing update cache directory"))?;
    let lock_path = cache.join("setup-update.lock");
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)?;
    lock.try_lock()
        .map_err(|_| io::Error::other("Another application update is running"))?;
    let stage = tempfile::Builder::new()
        .prefix(".openbitfun-setup-")
        .tempdir_in(cache)?;
    Ok((stage, lock, lock_path))
}

fn start_helper(
    stage: tempfile::TempDir,
    lock: File,
    lock_path: &Path,
    target: &Path,
    version: &str,
    receipt: &Path,
    payload: Payload<'_>,
) -> io::Result<PortableHandoff> {
    use base64::Engine;
    let empty = Path::new("");
    let (installer, archive, digest) = match payload {
        Payload::Portable => (empty, empty, ""),
        Payload::Setup(installer) => (installer, empty, ""),
        Payload::JBotsZip(archive, digest) => (empty, archive, digest),
        Payload::JBotsSetup(installer, digest) => (installer, empty, digest),
    };
    let ready = stage.path().join("ready");
    let system_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("Windows system directory is unavailable"))?;
    let powershell = system_root.join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let script: Vec<u8> = include_str!("windows_update.ps1")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let encoded = base64::engine::general_purpose::STANDARD.encode(script);
    let arguments = std::env::args_os()
        .skip(1)
        .map(|argument| quote_argument(&argument.to_string_lossy()))
        .collect::<Vec<_>>()
        .join(" ");
    let mut child = create_detached_command(powershell)
        .args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded])
        .current_dir(
            &target
                .parent()
                .ok_or_else(|| io::Error::other("Missing install parent"))?,
        )
        .env("OBF_UPDATE_PARENT", std::process::id().to_string())
        .env("OBF_UPDATE_STAGE", stage.path())
        .env("OBF_UPDATE_TARGET", target)
        .env("OBF_UPDATE_LOCK", lock_path)
        .env("OBF_UPDATE_INSTALLER", installer)
        .env("JBOTS_UPDATE_ARCHIVE", archive)
        .env("JBOTS_UPDATE_SHA256", digest)
        .env("OBF_UPDATE_RECEIPT", receipt)
        .env("OBF_UPDATE_VERSION", version)
        .env("OBF_UPDATE_CURRENT", crate::VERSION)
        .env("OBF_UPDATE_ARGUMENTS", arguments)
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if ready.is_file() {
            return Ok(PortableHandoff {
                child,
                stage: stage.keep(),
                _lock: lock,
            });
        }
        if child.try_wait()?.is_some() || Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            let detail = fs::read_to_string(stage.path().join("handoff-error"))
                .unwrap_or_else(|_| "The Windows update helper could not start".into());
            return Err(io::Error::other(detail));
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn quote_argument(argument: &str) -> String {
    let mut quoted = String::from("\"");
    let mut slashes = 0;
    for character in argument.chars() {
        if character == '\\' {
            slashes += 1;
            continue;
        }
        if character == '"' {
            quoted.extend(std::iter::repeat_n('\\', slashes + 1));
        }
        quoted.extend(std::iter::repeat_n('\\', slashes));
        quoted.push(character);
        slashes = 0;
    }
    quoted.extend(std::iter::repeat_n('\\', slashes * 2));
    quoted.push('"');
    quoted
}

#[cfg(test)]
fn jbots_test_manifest(version: &str) -> String {
    serde_json::json!({"bundleId": "com.jbots.desktop", "productId": "jbots",
        "dataNamespace": "jbots", "executable": "jbots-desktop.exe", "version": version,
        "target": "x86_64-pc-windows-msvc"})
    .to_string()
}

#[cfg(test)]
fn jbots_test_helper(root: &Path, mock: &str) -> std::process::Command {
    use base64::Engine;
    use openbitfun_services_core::process_manager::create_command;
    let script = format!("{mock}\n{}", include_str!("windows_update.ps1"));
    let script: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let encoded = base64::engine::general_purpose::STANDARD.encode(script);
    let powershell = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let mut command = create_command(powershell);
    command
        .args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded])
        .env("OBF_UPDATE_PARENT", "1")
        .env("OBF_UPDATE_TARGET", root.join("installed"))
        .env("OBF_UPDATE_STAGE", root.join("stage"))
        .env("OBF_UPDATE_LOCK", root.join("lock"))
        .env("OBF_UPDATE_RECEIPT", root.join("result.json"))
        .env("OBF_UPDATE_CURRENT", "2.0.0")
        .env("OBF_UPDATE_VERSION", "2.0.1")
        .env_remove("OBF_UPDATE_INSTALLER")
        .env_remove("JBOTS_UPDATE_ARCHIVE");
    command
}

#[test]
fn jbots_early_exit_restores_the_previous_directory() {
    use sha2::{Digest, Sha256};
    use std::io::Write;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let old = root.join("installed");
    let stage = root.join("stage");
    let archive = root.join("update.zip");
    fs::create_dir(&old).unwrap();
    fs::write(old.join("jbots-desktop.exe"), b"previous").unwrap();
    fs::write(
        old.join("openbitfun-package.json"),
        jbots_test_manifest("2.0.0"),
    )
    .unwrap();
    let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
    for name in [
        "jbots-desktop.exe",
        "openbitfun_desktop_lib.dll",
        "nsh/app.json",
        "nsh/bundle.nshc",
        "openbitfun-package.json",
    ] {
        zip.start_file(
            format!("JBots/{name}"),
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        if name == "openbitfun-package.json" {
            zip.write_all(jbots_test_manifest("2.0.1").as_bytes())
                .unwrap();
        } else {
            zip.write_all(b"candidate").unwrap();
        }
    }
    zip.finish().unwrap();
    portable::verify_layout(&archive, Format::JBotsZip, Some(&stage)).unwrap();
    let sha = format!("{:x}", Sha256::digest(fs::read(&archive).unwrap()));
    // Only the process boundary is simulated; run the actual archive, swap,
    // restore and receipt code against an isolated temporary directory.
    let mock = r#"
function Get-ItemProperty {}
function Get-Process {
    $p = [pscustomobject]@{Handle=1; HasExited=$true; ExitCode=0}
    $p | Add-Member ScriptMethod WaitForExit { return $true }
    return $p
}
function Start-Process { return Get-Process }
"#;
    let receipt = root.join("result.json");
    let result = jbots_test_helper(root, mock)
        .env("JBOTS_UPDATE_ARCHIVE", archive)
        .env("JBOTS_UPDATE_SHA256", sha)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&fs::read(receipt).unwrap()).unwrap();
    assert_eq!(report["success"], false);
    assert_eq!(report["errorCode"], "restartFailed");
    assert_eq!(
        report["error"],
        "The updated application exited with code 0."
    );
    assert_eq!(
        fs::read(old.join("jbots-desktop.exe")).unwrap(),
        b"previous"
    );
}

#[test]
fn jbots_setup_checks_scope_path_and_digest_and_handles_failure_and_reboot() {
    use sha2::{Digest, Sha256};

    let mock = r#"
function Get-Process {
    $p = [pscustomobject]@{Handle=1; HasExited=$true}
    $p | Add-Member ScriptMethod WaitForExit { $true }
    $p
}
function Get-ItemProperty($LiteralPath, $ErrorAction) {
    if ($LiteralPath.StartsWith($env:TEST_HIVE)) {
        $dir = $env:TEST_INSTALL_LOCATION
        @{InstallLocation="$dir\"; UninstallString=('"' + $dir + '\unins000.exe"')}
    }
}
function Start-Process($FilePath, $ArgumentList, $WorkingDirectory, [switch]$Wait, [switch]$PassThru) {
    if ($FilePath -eq $env:OBF_UPDATE_INSTALLER) {
        [IO.File]::WriteAllText($env:TEST_ARGS, $ArgumentList)
        $code = [int]$env:TEST_CODE
        if ($code -eq 0) {
            [IO.File]::WriteAllText((Join-Path $env:OBF_UPDATE_TARGET 'openbitfun-package.json'), $env:TEST_UPDATED)
        }
        return @{ExitCode=$code}
    }
    [IO.File]::WriteAllText($env:TEST_LAUNCH, $FilePath)
    $p = [pscustomobject]@{}
    $p | Add-Member ScriptMethod WaitForExit { $false }
    $p
}
"#;
    for (hive, code, matching_path, correct_hash) in [
        ("HKCU:", 0, true, true),
        ("HKLM:", 0, true, true),
        ("HKCU:", 2, true, true),
        ("HKLM:", 3010, true, true),
        ("HKCU:", 0, true, false),
        ("HKCU:", 0, false, true),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let target = root.join("installed");
        let stage = root.join("stage");
        fs::create_dir(&target).unwrap();
        fs::create_dir(&stage).unwrap();
        for file in ["jbots-desktop.exe", "unins000.exe", "unins000.dat"] {
            fs::write(target.join(file), b"previous").unwrap();
        }
        let manifest = target.join("openbitfun-package.json");
        fs::write(&manifest, jbots_test_manifest("2.0.0")).unwrap();
        let installer = stage.join("JBots-setup.exe");
        fs::write(&installer, b"MZ fixture").unwrap();
        let digest = if correct_hash {
            format!("{:x}", Sha256::digest(b"MZ fixture"))
        } else {
            "0".repeat(64)
        };
        let args = root.join("arguments");
        let launch = root.join("launch");
        let result = jbots_test_helper(root, mock)
            .env("OBF_UPDATE_INSTALLER", installer)
            .env("JBOTS_UPDATE_SHA256", digest)
            .env("TEST_HIVE", hive)
            .env(
                "TEST_INSTALL_LOCATION",
                if matching_path {
                    target.clone()
                } else {
                    root.join("other")
                },
            )
            .env("TEST_CODE", code.to_string())
            .env("TEST_ARGS", &args)
            .env("TEST_LAUNCH", &launch)
            .env("TEST_UPDATED", jbots_test_manifest("2.0.1"))
            .output()
            .unwrap();
        if !matching_path {
            assert!(!result.status.success());
            assert!(stage.join("handoff-error").is_file());
            assert!(!stage.join("ready").exists());
            assert!(!args.exists() && !launch.exists());
            continue;
        }
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let report: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join("result.json")).unwrap()).unwrap();
        assert_eq!(
            report["success"],
            correct_hash && (code == 0 || code == 3010)
        );
        assert_eq!(report["rebootRequired"], code == 3010);
        assert_eq!(
            report["errorCode"].as_str(),
            match (correct_hash, code) {
                (true, 0) => None,
                (true, 3010) => Some("rebootRequired"),
                _ => Some("installFailed"),
            }
        );
        assert_eq!(launch.is_file(), code != 3010);
        let expected = if correct_hash && code == 0 {
            "2.0.1"
        } else {
            "2.0.0"
        };
        assert_eq!(
            fs::read_to_string(manifest).unwrap(),
            jbots_test_manifest(expected)
        );
        if correct_hash {
            let args = fs::read_to_string(args).unwrap();
            let scope = if hive == "HKCU:" {
                "/CURRENTUSER"
            } else {
                "/ALLUSERS"
            };
            assert!(args.ends_with(&format!("/DIR=\"{}\" {scope}", target.display())));
        } else {
            assert!(!args.exists());
            assert_eq!(
                report["error"],
                "The JBots package changed before installation."
            );
        }
    }
}

#[test]
fn jbots_cancel_stops_the_waiting_helper_before_removing_stage() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let target = root.join("installed");
    let stage = root.join("stage");
    let archive = root.join("update.zip");
    fs::create_dir(&target).unwrap();
    fs::create_dir(&stage).unwrap();
    fs::write(&archive, b"unused while waiting for exit").unwrap();
    fs::write(target.join("jbots-desktop.exe"), b"previous").unwrap();
    fs::write(
        target.join("openbitfun-package.json"),
        jbots_test_manifest("2.0.0"),
    )
    .unwrap();
    let mock = r#"
function Get-ItemProperty {}
function Get-Process {
    $p = [pscustomobject]@{Handle=1; HasExited=$false}
    $p | Add-Member ScriptMethod WaitForExit { Start-Sleep -Seconds 60; return $false }
    $p
}
"#;
    let mut child = jbots_test_helper(root, mock)
        .env("JBOTS_UPDATE_ARCHIVE", archive)
        .env("JBOTS_UPDATE_SHA256", "0".repeat(64))
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !stage.join("ready").is_file() {
        if child.try_wait().unwrap().is_some() || Instant::now() >= deadline {
            super::stop_helper(&mut child).unwrap();
            panic!("JBots test helper did not reach the exit gate");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let lock = File::create(root.join("lock")).unwrap();
    lock.try_lock().unwrap();
    *JBOTS_HANDOFF.lock().unwrap() = Some(PortableHandoff {
        child,
        stage: stage.clone(),
        _lock: lock,
    });
    jbots_cancel_handoff().unwrap();
    jbots_cancel_handoff().unwrap();
    assert!(!stage.exists());
    assert!(!root.join("result.json").exists());
    assert_eq!(
        fs::read(target.join("jbots-desktop.exe")).unwrap(),
        b"previous"
    );
    File::options()
        .write(true)
        .open(root.join("lock"))
        .unwrap()
        .try_lock()
        .unwrap();
}
