//! Windows locks the running bundle. A detached helper waits for clean exit,
//! publishes the already verified bundle, and relaunches as the same user.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::windows::fs::OpenOptionsExt;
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

/// The caller holds the catalog lock and exits only after the helper is ready.
pub(super) async fn jbots_install(path: &Path, version: &str, sha256: &str) -> Result<(), String> {
    if !crate::jbots::enabled() || !cfg!(target_arch = "x86_64") {
        return Err("JBots portable update is unavailable".into());
    }
    let (path, version, sha256) = (path.to_owned(), version.to_owned(), sha256.to_owned());
    tokio::task::spawn_blocking(move || {
        use sha2::{Digest, Sha256};
        use std::sync::Mutex;
        // Keep the installation lock until process exit. A helper which timed
        // out waiting for a cancelled exit must not prevent a later retry.
        static HANDOFF: Mutex<Option<PortableHandoff>> = Mutex::new(None);
        let mut active = HANDOFF
            .try_lock()
            .map_err(|_| io::Error::other("Update busy"))?;
        if let Some(previous) = active.as_mut() {
            if previous.child.try_wait()?.is_none() {
                return Err(io::Error::other("JBots update already pending"));
            }
            *active = None;
        }
        // Deny writes/deletion while hashing and unpacking, until the helper has
        // opened its own read handle. Do not trust a previous check by filename.
        let mut archive = OpenOptions::new().read(true).share_mode(1).open(&path)?;
        let mut hash = Sha256::new();
        io::copy(&mut archive, &mut hash)?;
        if !format!("{:x}", hash.finalize()).eq_ignore_ascii_case(&sha256) {
            return Err(io::Error::other("JBots portable archive digest mismatch"));
        }
        let receipt = path.with_file_name("jbots-windows-receipt.json");
        *active = Some(handoff_zip(&path, &version, &receipt, Some(&sha256))?);
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())
}

enum Payload<'a> {
    Portable,
    Setup(&'a Path),
    JBots(&'a Path, &'a str),
}

fn handoff_zip(
    archive: &Path,
    version: &str,
    receipt: &Path,
    jbots_digest: Option<&str>,
) -> io::Result<PortableHandoff> {
    let (format, payload) = match jbots_digest {
        Some(digest) => (Format::JBotsZip, Payload::JBots(archive, digest)),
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
    let cache = receipt.parent().ok_or("Missing update cache directory")?;
    let lock_path = cache.join("setup-update.lock");
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .map_err(|error| error.to_string())?;
    lock.try_lock()
        .map_err(|_| "Another application update is running")?;
    let stage = tempfile::Builder::new()
        .prefix(".openbitfun-setup-")
        .tempdir_in(cache)
        .map_err(|error| error.to_string())?;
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
        Payload::JBots(archive, digest) => (empty, archive, digest),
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
            return Err(io::Error::other(
                "The Windows update helper could not start",
            ));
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

#[test]
fn jbots_early_exit_restores_the_previous_directory() {
    use base64::Engine;
    use openbitfun_services_core::process_manager::create_command;
    use sha2::{Digest, Sha256};
    use std::io::Write;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let old = root.join("installed");
    let stage = root.join("stage");
    let archive = root.join("update.zip");
    fs::create_dir(&old).unwrap();
    fs::write(old.join("jbots-desktop.exe"), b"previous").unwrap();
    fs::write(old.join("openbitfun-package.json"), br#"{"bundleId":"com.jbots.desktop","version":"2.0.0","productId":"jbots","dataNamespace":"jbots","executable":"jbots-desktop.exe"}"#).unwrap();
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
        zip.write_all(b"candidate").unwrap();
    }
    zip.finish().unwrap();
    portable::verify_layout(&archive, Format::JBotsZip, Some(&stage)).unwrap();
    let sha = format!("{:x}", Sha256::digest(fs::read(&archive).unwrap()));
    // Only the process boundary is simulated; run the actual archive, swap,
    // restore and receipt code against an isolated temporary directory.
    let script = concat!(
        r#"
function Get-Process {
    $p = [pscustomobject]@{Handle=1; HasExited=$true; ExitCode=0}
    $p | Add-Member ScriptMethod WaitForExit { return $true }
    return $p
}
function Start-Process { return Get-Process }
"#,
        include_str!("windows_update.ps1")
    );
    let script: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let powershell = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let receipt = root.join("result.json");
    let result = create_command(powershell)
        .args(["-NoProfile", "-NonInteractive", "-EncodedCommand"])
        .arg(base64::engine::general_purpose::STANDARD.encode(script))
        .env("OBF_UPDATE_PARENT", "1")
        .env("OBF_UPDATE_TARGET", &old)
        .env("OBF_UPDATE_STAGE", &stage)
        .env("OBF_UPDATE_LOCK", root.join("lock"))
        .env("OBF_UPDATE_RECEIPT", &receipt)
        .env("OBF_UPDATE_CURRENT", "2.0.0")
        .env("OBF_UPDATE_VERSION", "2.0.1")
        .env_remove("OBF_UPDATE_INSTALLER")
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
    assert_eq!(
        report["error"],
        "The updated application exited with code 0."
    );
    assert_eq!(
        fs::read(old.join("jbots-desktop.exe")).unwrap(),
        b"previous"
    );
}
