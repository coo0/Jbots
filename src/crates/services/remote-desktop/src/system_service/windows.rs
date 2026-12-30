//! Native Windows System Service (`OpenBitFunRemoteDesktopService`, `NT AUTHORITY\SYSTEM`).
//!
//! Installed via an explicit local UAC prompt, which also approves the account
//! that may start the desktop host (see [`desktop`]). The service takes no
//! password: a locked screen is unlocked by typing there. The client verifies
//! that the pipe owner is the service registered with SCM. It launches no caller-specified executable and changes no policy
//! beyond the moment described at [`SasPermission`].

use std::ffi::c_void;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use openbitfun_services_core::process_manager::{create_command, create_tokio_command};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient, ServerOptions};
use tokio::sync::Notify;
use windows::core::{w, HSTRING, PCSTR, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, FreeLibrary, LocalFree, ERROR_CALL_NOT_IMPLEMENTED, ERROR_CANCELLED,
    ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, ERROR_SERVICE_ALREADY_RUNNING,
    ERROR_SERVICE_DOES_NOT_EXIST, HANDLE, HLOCAL, HWND, NO_ERROR, WAIT_OBJECT_0,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    DuplicateTokenEx, GetTokenInformation, SecurityImpersonation, SetTokenInformation,
    TokenElevation, TokenPrimary, TokenSessionId, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
    TOKEN_ALL_ACCESS, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_DELAY_UNTIL_REBOOT};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_LOCAL_MACHINE, REG_DWORD, RRF_RT_ANY,
};
use windows::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
    CreateServiceW, DeleteService, OpenSCManagerW, OpenServiceW, QueryServiceStatus,
    QueryServiceStatusEx, RegisterServiceCtrlHandlerExW, SetServiceStatus,
    StartServiceCtrlDispatcherW, StartServiceW, SC_ACTION, SC_ACTION_RESTART,
    SC_MANAGER_ALL_ACCESS, SC_MANAGER_CONNECT, SC_STATUS_PROCESS_INFO, SERVICE_ACCEPT_PRESHUTDOWN,
    SERVICE_ACCEPT_STOP, SERVICE_ALL_ACCESS, SERVICE_AUTO_START, SERVICE_CONFIG_FAILURE_ACTIONS,
    SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_PRESHUTDOWN, SERVICE_CONTROL_STOP,
    SERVICE_ERROR_NORMAL, SERVICE_FAILURE_ACTIONSW, SERVICE_QUERY_STATUS, SERVICE_RUNNING,
    SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_HANDLE,
    SERVICE_STATUS_PROCESS, SERVICE_STOPPED, SERVICE_STOP_PENDING, SERVICE_TABLE_ENTRYW,
    SERVICE_WIN32_OWN_PROCESS,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, OpenProcess, OpenProcessToken, TerminateProcess,
    WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows::Win32::UI::Shell::{
    FOLDERID_ProgramFiles, SHGetKnownFolderPath, ShellExecuteExW, KF_FLAG_DEFAULT,
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SW_SHOWNORMAL};

use super::{find_service_binary, ServiceRequest, ServiceResponse, SERVICE_BINARY_BASENAME};

pub(crate) mod desktop;

const SERVICE_NAME: &str = "OpenBitFunRemoteDesktopService";
const SERVICE_DISPLAY_NAME: &str = "OpenBitFun Remote Desktop Service";
const SERVICE_PIPE_NAME: &str = r"\\.\pipe\OpenBitFunRemoteDesktopService";
/// Grants local pipe access to LocalSystem (`SY`), Administrators (`BA`), and local
/// interactive users. Remote clients are rejected by the kernel.
const SERVICE_PIPE_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)";

static SERVICE_STATUS_HANDLE_RAW: AtomicIsize = AtomicIsize::new(0);
static SERVICE_STOP_NOTIFY: OnceLock<Arc<Notify>> = OnceLock::new();
static WINDOWS_INSTALL_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Below Program Files, where only administrators can write at any level. The
/// folder comes from the system, not from a variable the caller could set.
fn installed_service_dir() -> PathBuf {
    // SAFETY: the shell allocates the string. CoTaskMemFree owns it afterwards.
    let base = unsafe {
        SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None)
            .ok()
            .and_then(|path| {
                let text = path.to_string().ok();
                CoTaskMemFree(Some(path.0.cast()));
                text
            })
    };
    PathBuf::from(base.unwrap_or_else(|| r"C:\Program Files".into()))
        .join("OpenBitFun Remote Desktop Service")
}

/// Releases up to 2.0.0 installed below ProgramData, where any user may own
/// the parent directory.
fn legacy_service_dir() -> PathBuf {
    let base = std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".to_string());
    PathBuf::from(base).join("OpenBitFun").join("service")
}

fn installed_service_exe() -> PathBuf {
    installed_service_dir().join(SERVICE_BINARY_BASENAME)
}

fn is_process_elevated() -> bool {
    // SAFETY: the output matches the size passed for this class.
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elev = TOKEN_ELEVATION::default();
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elev as *mut TOKEN_ELEVATION as *mut c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elev.TokenIsElevated != 0
    }
}

// ---------------------------------------------------------------------------
// Client side (called by OpenBitFun Desktop / CLI host process)
// ---------------------------------------------------------------------------

async fn send_request(
    req: &ServiceRequest,
    timeout: Duration,
    expected_pid: Option<u32>,
    allowed: &(dyn Fn() -> bool + Sync),
) -> Result<ServiceResponse, String> {
    exchange(req, timeout, expected_pid, allowed)
        .await
        .map(|(response, _)| response)
}

/// One request and its reply. The connection stays usable for operations that
/// continue after the reply.
async fn exchange(
    req: &ServiceRequest,
    timeout: Duration,
    expected_pid: Option<u32>,
    allowed: &(dyn Fn() -> bool + Sync),
) -> Result<(ServiceResponse, BufReader<NamedPipeClient>), String> {
    let mut payload = serde_json::to_vec(req).map_err(|_| "service_ipc_encode_failed")?;
    payload.push(b'\n');
    tokio::time::timeout(timeout, async move {
        let mut client = None;
        let mut last_err = None;
        for attempt in 0..20 {
            match ClientOptions::new().open(SERVICE_PIPE_NAME) {
                Ok(pipe) => {
                    client = Some(pipe);
                    break;
                }
                Err(err)
                    if err.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) && attempt < 19 =>
                {
                    last_err = Some(err);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(err) => {
                    return Err(format!("failed to connect to {SERVICE_NAME}: {err}"));
                }
            }
        }
        let mut client = client.ok_or_else(|| {
            format!(
                "failed to connect to {SERVICE_NAME}: {}",
                last_err
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| "pipe busy".to_string())
            )
        })?;
        let mut pid = 0;
        // SAFETY: `client` keeps the pipe handle open for the call.
        unsafe { GetNamedPipeServerProcessId(HANDLE(client.as_raw_handle()), &mut pid) }
            .map_err(|_| "cannot verify the remote desktop service")?;
        if pid == 0 || verified_service_pid() != Some(pid) || expected_pid.is_some_and(|p| p != pid)
        {
            return Err("unverified remote desktop service".into());
        }
        if !allowed() {
            return Err("unlock_disabled".into());
        }
        client
            .write_all(&payload)
            .await
            .map_err(|e| format!("failed to send request to {SERVICE_NAME}: {e}"))?;
        let _ = client.flush().await;
        let mut reader = BufReader::new(client);
        let line = super::read_frame(&mut reader).await?;
        let response: ServiceResponse =
            serde_json::from_str(line.trim()).map_err(|_| "invalid service response")?;
        if matches!(req, ServiceRequest::Ping) && response.pid != Some(pid) {
            return Err("unexpected service identity".into());
        }
        Ok((response, reader))
    })
    .await
    .map_err(|_| format!("timed out communicating with {SERVICE_NAME}"))?
}

fn verified_service_pid() -> Option<u32> {
    let name = HSTRING::from(SERVICE_NAME);
    // SAFETY: the output slice covers exactly one properly aligned SCM status
    // structure. SCM handles are closed before either result is returned.
    unsafe {
        let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT).ok()?;
        let svc = OpenServiceW(scm, PCWSTR(name.as_ptr()), SERVICE_QUERY_STATUS);
        let _ = CloseServiceHandle(scm);
        let svc = svc.ok()?;
        let mut status = SERVICE_STATUS_PROCESS::default();
        let output = std::slice::from_raw_parts_mut(
            std::ptr::from_mut(&mut status).cast::<u8>(),
            std::mem::size_of::<SERVICE_STATUS_PROCESS>(),
        );
        let mut needed = 0;
        let ok =
            QueryServiceStatusEx(svc, SC_STATUS_PROCESS_INFO, Some(output), &mut needed).is_ok();
        let _ = CloseServiceHandle(svc);
        (ok && status.dwCurrentState == SERVICE_RUNNING && status.dwProcessId != 0)
            .then_some(status.dwProcessId)
    }
}

pub fn is_running() -> bool {
    verified_service_pid().is_some()
}

pub async fn ping_service() -> Result<ServiceResponse, String> {
    send_request(&ServiceRequest::Ping, Duration::from_secs(2), None, &|| {
        true
    })
    .await
}

pub async fn ensure_installed(_username: &str) -> Result<(), String> {
    let _install_guard = WINDOWS_INSTALL_LOCK.lock().await;
    let ready = |r: ServiceResponse| r.supports_desktop() && r.follows_session;
    if ping_service().await.is_ok_and(ready) && !desktop::host_outdated() {
        return Ok(());
    }
    // The UAC prompt approves this account for the LocalSystem desktop host.
    let account = desktop::current_user_sid()
        .ok_or("unlock_windows_install_failed: this account could not be identified")?;

    let source_exe = find_service_binary().ok_or_else(|| {
        "unlock_windows_install_failed: openbitfun-rd-service.exe was not found next to OpenBitFun; rebuild or reinstall OpenBitFun"
            .to_string()
    })?;

    // Pre-create the install log as the current user so this process can always read and remove it
    // even when UAC elevates under a separate Administrator account.
    let log_path = std::env::temp_dir().join(format!(
        "obf-rd-svc-install-{}.log",
        uuid::Uuid::new_v4().simple()
    ));
    let _ = std::fs::write(&log_path, b"");

    let run_result = if is_process_elevated() {
        log::info!(
            "Installing {SERVICE_NAME} directly from elevated OpenBitFun process ({})",
            source_exe.display()
        );
        let mut cmd = create_tokio_command(&source_exe);
        cmd.args(["--install", "--authorize", &account, "--log"])
            .arg(&log_path);
        match tokio::time::timeout(Duration::from_secs(90), cmd.output()).await {
            Ok(Ok(out)) if out.status.success() => Ok(()),
            Ok(Ok(out)) => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                Err(format!(
                    "unlock_windows_install_failed: installer exited with {} ({})",
                    out.status, stderr
                ))
            }
            Ok(Err(e)) => Err(format!(
                "unlock_windows_install_failed: failed to run installer ({e})"
            )),
            Err(_) => {
                Err("unlock_windows_install_failed: timed out installing service".to_string())
            }
        }
    } else {
        log::info!(
            "Requesting Windows UAC elevation to install {SERVICE_NAME} via {}",
            source_exe.display()
        );
        let exe_for_uac = source_exe.clone();
        let log_for_uac = log_path.clone();
        tokio::task::spawn_blocking(move || {
            run_elevated_install(&exe_for_uac, &account, &log_for_uac)
        })
        .await
        .map_err(|e| format!("unlock_windows_install_failed: UAC worker failed ({e})"))?
    };

    let detail = std::fs::read_to_string(&log_path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let _ = std::fs::remove_file(&log_path);

    if let Err(err) = run_result {
        if let Some(d) = detail {
            if !err.contains(&d) {
                return Err(format!("{err}: {d}"));
            }
        }
        return Err(err);
    }

    for _ in 0..24 {
        if ping_service().await.is_ok_and(ready) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    Err(format!(
        "unlock_windows_install_failed: {SERVICE_NAME} installed but did not respond on local pipe{}",
        detail.map(|d| format!(" ({d})")).unwrap_or_default()
    ))
}

// windows-rs has already captured GetLastError() into this HRESULT.
// Reading the thread's last error again can lose a user's UAC cancellation.
fn installation_error(error: &windows::core::Error) -> String {
    if error.code() == ERROR_CANCELLED.to_hresult() {
        "unlock_windows_setup_required: administrator authorization (UAC) was cancelled".into()
    } else {
        format!("unlock_windows_install_failed: Windows ShellExecuteExW(runas) failed (HRESULT {:#010x})", error.code().0)
    }
}

/// Calls Win32 `ShellExecuteExW` directly from our active GUI process (with COM STA initialized
/// and `hwnd = GetForegroundWindow()`) so Windows always presents the UAC consent prompt cleanly
/// in the foreground.
fn run_elevated_install(service_exe: &Path, account: &str, log_path: &Path) -> Result<(), String> {
    let verb = HSTRING::from("runas");
    let file = HSTRING::from(service_exe.as_os_str());
    let dir = service_exe.parent().map(|p| HSTRING::from(p.as_os_str()));
    let params = HSTRING::from(format!(
        "--install --authorize {account} --log \"{}\"",
        log_path.to_string_lossy().replace('"', "\\\"")
    ));

    // SAFETY: every string referenced by `sei` lives until the call returns, and COM is
    // released on the thread that initialized it.
    unsafe {
        let com_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let hwnd: HWND = GetForegroundWindow();

        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
            hwnd,
            lpVerb: PCWSTR(verb.as_ptr()),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: PCWSTR(params.as_ptr()),
            lpDirectory: dir
                .as_ref()
                .map_or_else(PCWSTR::null, |d| PCWSTR(d.as_ptr())),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };

        if let Err(error) = ShellExecuteExW(&mut sei) {
            if com_init.is_ok() {
                CoUninitialize();
            }
            return Err(installation_error(&error));
        }

        let proc_handle = sei.hProcess;
        let result = if !proc_handle.is_invalid() {
            let wait_res = WaitForSingleObject(proc_handle, 90_000);
            let mut exit_code = 1u32;
            let got_exit = GetExitCodeProcess(proc_handle, &mut exit_code).is_ok();
            let _ = CloseHandle(proc_handle);
            if wait_res != WAIT_OBJECT_0 {
                Err("unlock_windows_install_failed: timed out waiting for elevated service installer".to_string())
            } else if !got_exit || exit_code != 0 {
                Err(format!(
                    "unlock_windows_install_failed: elevated service installer exited with code {exit_code}"
                ))
            } else {
                Ok(())
            }
        } else {
            Ok(())
        };

        if com_init.is_ok() {
            CoUninitialize();
        }
        result
    }
}

// ---------------------------------------------------------------------------
// Service executable CLI (`--install`, `--service`, `--revoke`, `--remove`)
// ---------------------------------------------------------------------------

pub fn run_cli(args: &[String]) -> Result<(), String> {
    let mut log_path: Option<PathBuf> = None;
    let mut account: Option<&str> = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--log" {
            if let Some(p) = args.get(i + 1) {
                log_path = Some(PathBuf::from(p));
                i += 2;
                continue;
            }
        } else if args[i] == "--authorize" {
            if let Some(sid) = args.get(i + 1) {
                account = Some(sid);
                i += 2;
                continue;
            }
        }
        i += 1;
    }

    let mode = args.first().map(String::as_str).unwrap_or("--service");
    let res = match mode {
        "--install" => install_windows_service(account),
        // A per-user uninstall withdraws that user. It needs no administrator.
        "--revoke" => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())
            .and_then(|runtime| runtime.block_on(desktop::revoke())),
        // Uninstalling for all users, as administrator, takes the service along.
        "--remove" => remove_windows_service(),
        "--service" => run_windows_service_dispatcher(),
        other => Err(format!("unknown argument: {other}")),
    };

    if let Err(ref err) = res {
        if let Some(ref lp) = log_path {
            let _ = std::fs::write(lp, err.as_bytes());
        }
    }
    res
}

fn install_windows_service(account: Option<&str>) -> Result<(), String> {
    let current_exe = std::env::current_exe()
        .map_err(|e| format!("failed to locate current service executable: {e}"))?;
    let target_dir = installed_service_dir();
    let target_exe = installed_service_exe();

    std::fs::create_dir_all(&target_dir).map_err(|e| {
        format!(
            "failed to create service directory {}: {e}",
            target_dir.display()
        )
    })?;

    // Apply language-independent well-known SID ACLs (`SYSTEM:F`, `Administrators:F`, `Users:RX`)
    // so non-admin users can verify installation but can never tamper with the SYSTEM binary.
    let mut icacls_dir = create_command("icacls.exe");
    icacls_dir.args([
        target_dir.to_string_lossy().as_ref(),
        "/inheritance:r",
        "/grant:r",
        "*S-1-5-18:(OI)(CI)F",
        "*S-1-5-32-544:(OI)(CI)F",
        "*S-1-5-32-545:(OI)(CI)RX",
    ]);
    let dir_acl = icacls_dir
        .output()
        .map_err(|e| format!("icacls failed on service directory: {e}"))?;
    if !dir_acl.status.success() {
        return Err(format!(
            "icacls failed on service directory (status {})",
            dir_acl.status
        ));
    }

    // Stop any running instance of the service AND wait for its OS process to exit so Windows
    // releases the executable image mapping before replacement.
    stop_existing_service_if_running();

    if super::same_executable_path(&current_exe, &target_exe) {
        apply_service_exe_acl(&target_exe)?;
    } else {
        super::replace_service_binary_staged(
            &current_exe,
            &target_exe,
            SERVICE_BINARY_BASENAME,
            20,
            Duration::from_millis(150),
            apply_service_exe_acl,
            |from, to| std::fs::rename(from, to),
            schedule_delete_on_reboot,
        )?;
        // Re-apply explicit ACL on the final target path to ensure consistent ownership/ACEs.
        apply_service_exe_acl(&target_exe)?;
    }
    desktop::install_host(&target_dir)?;
    if let Some(sid) = account {
        super::access::authorize(&target_dir, sid)
            .map_err(|e| format!("failed to approve this account: {e}"))?;
    }

    // Register or update the LocalSystem Windows Service and start it immediately.
    let bin_path = HSTRING::from(format!("\"{}\" --service", target_exe.to_string_lossy()));
    let svc_name = HSTRING::from(SERVICE_NAME);
    let display_name = HSTRING::from(SERVICE_DISPLAY_NAME);

    // SAFETY: all strings outlive the calls and each SCM handle is closed on every path.
    unsafe {
        let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS)
            .map_err(|e| format!("OpenSCManagerW failed: {e}"))?;

        let svc = match OpenServiceW(scm, PCWSTR(svc_name.as_ptr()), SERVICE_ALL_ACCESS) {
            Ok(existing) => {
                ChangeServiceConfigW(
                    existing,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    PCWSTR(bin_path.as_ptr()),
                    PCWSTR::null(),
                    None,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    PCWSTR(display_name.as_ptr()),
                )
                .map_err(|e| {
                    let _ = CloseServiceHandle(existing);
                    let _ = CloseServiceHandle(scm);
                    format!("ChangeServiceConfigW failed: {e}")
                })?;
                existing
            }
            Err(_) => CreateServiceW(
                scm,
                PCWSTR(svc_name.as_ptr()),
                PCWSTR(display_name.as_ptr()),
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                PCWSTR(bin_path.as_ptr()),
                PCWSTR::null(),
                None,
                PCWSTR::null(),
                PCWSTR::null(), // LocalSystem (`NT AUTHORITY\SYSTEM`)
                PCWSTR::null(),
            )
            .map_err(|e| {
                let _ = CloseServiceHandle(scm);
                format!("CreateServiceW failed: {e}")
            })?,
        };

        // Configure SCM automatic restart recovery so the service self-heals on any failure.
        let mut actions = [
            SC_ACTION {
                Type: SC_ACTION_RESTART,
                Delay: 2_000,
            },
            SC_ACTION {
                Type: SC_ACTION_RESTART,
                Delay: 5_000,
            },
            SC_ACTION {
                Type: SC_ACTION_RESTART,
                Delay: 10_000,
            },
        ];
        let failure_actions = SERVICE_FAILURE_ACTIONSW {
            dwResetPeriod: 86_400,
            lpRebootMsg: PWSTR::null(),
            lpCommand: PWSTR::null(),
            cActions: actions.len() as u32,
            lpsaActions: actions.as_mut_ptr(),
        };
        let _ = ChangeServiceConfig2W(
            svc,
            SERVICE_CONFIG_FAILURE_ACTIONS,
            Some(&failure_actions as *const SERVICE_FAILURE_ACTIONSW as *const c_void),
        );

        if let Err(e) = StartServiceW(svc, None) {
            if e.code() != ERROR_SERVICE_ALREADY_RUNNING.to_hresult() {
                let _ = CloseServiceHandle(svc);
                let _ = CloseServiceHandle(scm);
                return Err(format!("StartServiceW failed: {e}"));
            }
        }

        // Wait up to 8 seconds for SCM to report SERVICE_RUNNING.
        let mut status = SERVICE_STATUS::default();
        for _ in 0..32 {
            if QueryServiceStatus(svc, &mut status).is_ok()
                && status.dwCurrentState == SERVICE_RUNNING
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        let running = status.dwCurrentState == SERVICE_RUNNING;
        let _ = CloseServiceHandle(svc);
        let _ = CloseServiceHandle(scm);

        if !running {
            return Err(format!(
                "{SERVICE_NAME} did not enter SERVICE_RUNNING state (state={})",
                status.dwCurrentState.0
            ));
        }
    }

    // The registered service no longer refers to the previous location.
    let legacy = legacy_service_dir();
    let _ = std::fs::remove_file(legacy.join(SERVICE_BINARY_BASENAME));
    super::cleanup_stale_service_files(&legacy, SERVICE_BINARY_BASENAME);
    let _ = std::fs::remove_dir(&legacy);

    Ok(())
}

fn remove_windows_service() -> Result<(), String> {
    if !is_process_elevated() {
        return Err("removing the remote desktop service needs an administrator".into());
    }
    // Stopping the service also ends every desktop host it started.
    stop_existing_service_if_running();
    let svc_name = HSTRING::from(SERVICE_NAME);
    // SAFETY: the name outlives the calls and each SCM handle is closed on every path.
    let deleted = unsafe {
        let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS)
            .map_err(|e| format!("OpenSCManagerW failed: {e}"))?;
        let deleted = match OpenServiceW(scm, PCWSTR(svc_name.as_ptr()), SERVICE_ALL_ACCESS) {
            Ok(svc) => {
                let deleted = DeleteService(svc).map_err(|e| format!("DeleteService failed: {e}"));
                let _ = CloseServiceHandle(svc);
                deleted
            }
            Err(e) if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => Ok(()),
            Err(e) => Err(format!("OpenServiceW failed: {e}")),
        };
        let _ = CloseServiceHandle(scm);
        deleted
    };
    // The approvals go first: a leftover file must not approve anybody later.
    let directory = installed_service_dir();
    if let Err(e) = std::fs::remove_file(directory.join(super::access::FILE_NAME)) {
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(format!("failed to withdraw the approved accounts: {e}"));
        }
    }
    if let Ok(entries) = std::fs::read_dir(&directory) {
        for entry in entries.flatten() {
            if std::fs::remove_file(entry.path()).is_err() {
                schedule_delete_on_reboot(&entry.path());
            }
        }
        if std::fs::remove_dir(&directory).is_err() {
            schedule_delete_on_reboot(&directory);
        }
    }
    deleted
}

fn apply_service_exe_acl(path: &Path) -> Result<(), String> {
    let mut icacls_exe = create_command("icacls.exe");
    icacls_exe.args([
        path.to_string_lossy().as_ref(),
        "/inheritance:r",
        "/grant:r",
        "*S-1-5-18:F",
        "*S-1-5-32-544:F",
        "*S-1-5-32-545:RX",
    ]);
    let exe_acl = icacls_exe
        .output()
        .map_err(|e| format!("icacls failed on service executable: {e}"))?;
    if !exe_acl.status.success() {
        return Err(format!(
            "icacls failed on service executable (status {})",
            exe_acl.status
        ));
    }
    Ok(())
}

fn schedule_delete_on_reboot(path: &Path) {
    let wide = HSTRING::from(path.as_os_str());
    // SAFETY: the path is NUL-terminated and outlives the call.
    unsafe {
        let _ = MoveFileExW(
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            MOVEFILE_DELAY_UNTIL_REBOOT,
        );
    }
}

fn query_service_status_process(
    svc: windows::Win32::System::Services::SC_HANDLE,
) -> Option<SERVICE_STATUS_PROCESS> {
    let mut status = SERVICE_STATUS_PROCESS::default();
    let mut needed = 0u32;
    // SAFETY: the slice covers exactly one aligned status structure.
    unsafe {
        let output = std::slice::from_raw_parts_mut(
            std::ptr::from_mut(&mut status).cast::<u8>(),
            std::mem::size_of::<SERVICE_STATUS_PROCESS>(),
        );
        QueryServiceStatusEx(svc, SC_STATUS_PROCESS_INFO, Some(output), &mut needed)
            .ok()
            .map(|()| status)
    }
}

fn stop_existing_service_if_running() {
    let svc_name = HSTRING::from(SERVICE_NAME);
    let mut tracked_proc: Option<HANDLE> = None;
    let mut tracked_pid = 0u32;
    let current_pid = std::process::id();

    let capture_proc = |pid: u32, proc_slot: &mut Option<HANDLE>, pid_slot: &mut u32| {
        if pid == 0 || pid == current_pid || pid == *pid_slot {
            return;
        }
        // SAFETY: a replaced handle is closed once. The caller closes the last one.
        unsafe {
            if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, pid) {
                if let Some(prev) = proc_slot.replace(handle) {
                    let _ = CloseHandle(prev);
                }
                *pid_slot = pid;
            }
        }
    };

    // SAFETY: service and process handles are closed after their last use.
    unsafe {
        let Ok(scm) = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS) else {
            return;
        };
        if let Ok(svc) = OpenServiceW(scm, PCWSTR(svc_name.as_ptr()), SERVICE_ALL_ACCESS) {
            if let Some(ssp) = query_service_status_process(svc) {
                capture_proc(ssp.dwProcessId, &mut tracked_proc, &mut tracked_pid);
                if ssp.dwCurrentState != SERVICE_STOPPED {
                    let mut ctrl_status = SERVICE_STATUS::default();
                    let _ = ControlService(svc, SERVICE_CONTROL_STOP, &mut ctrl_status);
                    for _ in 0..32 {
                        let Some(cur) = query_service_status_process(svc) else {
                            break;
                        };
                        capture_proc(cur.dwProcessId, &mut tracked_proc, &mut tracked_pid);
                        if cur.dwCurrentState == SERVICE_STOPPED {
                            break;
                        }
                        if cur.dwCurrentState == SERVICE_RUNNING {
                            let _ = ControlService(svc, SERVICE_CONTROL_STOP, &mut ctrl_status);
                        }
                        std::thread::sleep(Duration::from_millis(250));
                    }
                }
            }
            let _ = CloseServiceHandle(svc);
        }
        let _ = CloseServiceHandle(scm);

        // SCM reports SERVICE_STOPPED before the service process finishes unwinding and unmapping
        // its executable image. Wait on the actual OS process handle so the file lock is released.
        if let Some(proc_handle) = tracked_proc {
            let wait_res = WaitForSingleObject(proc_handle, 8_000);
            if wait_res != WAIT_OBJECT_0 {
                let _ = TerminateProcess(proc_handle, 1);
                let _ = WaitForSingleObject(proc_handle, 2_000);
            }
            let _ = CloseHandle(proc_handle);
        }
    }
}

fn run_windows_service_dispatcher() -> Result<(), String> {
    let mut name_wide: Vec<u16> = SERVICE_NAME
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(name_wide.as_mut_ptr()),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR::null(),
            lpServiceProc: None,
        },
    ];
    // SAFETY: the table is terminated by a null entry and outlives this blocking call.
    unsafe {
        StartServiceCtrlDispatcherW(table.as_ptr())
            .map_err(|e| format!("StartServiceCtrlDispatcherW failed: {e}"))
    }
}

fn set_scm_status(state: SERVICE_STATUS_CURRENT_STATE, controls_accepted: u32, exit_code: u32) {
    let raw = SERVICE_STATUS_HANDLE_RAW.load(Ordering::SeqCst);
    if raw == 0 {
        return;
    }
    let handle = SERVICE_STATUS_HANDLE(raw as *mut c_void);
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: controls_accepted,
        dwWin32ExitCode: exit_code,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: if state == SERVICE_START_PENDING || state == SERVICE_STOP_PENDING {
            10_000
        } else {
            0
        },
    };
    // SAFETY: the handle comes from RegisterServiceCtrlHandlerExW and is never closed.
    unsafe {
        let _ = SetServiceStatus(handle, &status);
    }
}

unsafe extern "system" fn service_control_handler(
    control: u32,
    _event_type: u32,
    _event_data: *mut c_void,
    _context: *mut c_void,
) -> u32 {
    match control {
        SERVICE_CONTROL_INTERROGATE => NO_ERROR.0,
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_PRESHUTDOWN => {
            set_scm_status(SERVICE_STOP_PENDING, 0, NO_ERROR.0);
            if let Some(notify) = SERVICE_STOP_NOTIFY.get() {
                notify.notify_waiters();
            }
            NO_ERROR.0
        }
        _ => ERROR_CALL_NOT_IMPLEMENTED.0,
    }
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    let svc_name = HSTRING::from(SERVICE_NAME);
    // SAFETY: the handler is a static function without context.
    let Ok(handle) = (unsafe {
        RegisterServiceCtrlHandlerExW(
            PCWSTR(svc_name.as_ptr()),
            Some(service_control_handler),
            None,
        )
    }) else {
        return;
    };
    SERVICE_STATUS_HANDLE_RAW.store(handle.0 as isize, Ordering::SeqCst);
    set_scm_status(SERVICE_START_PENDING, 0, NO_ERROR.0);

    let stop_notify = SERVICE_STOP_NOTIFY
        .get_or_init(|| Arc::new(Notify::new()))
        .clone();

    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(_) => {
            set_scm_status(SERVICE_STOPPED, 0, 1);
            return;
        }
    };

    set_scm_status(
        SERVICE_RUNNING,
        SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_PRESHUTDOWN,
        NO_ERROR.0,
    );

    // Best-effort cleanup of any `.old.*` / `.new.*` binaries left behind by prior upgrades.
    super::cleanup_stale_service_files(&installed_service_dir(), SERVICE_BINARY_BASENAME);
    super::cleanup_stale_service_files(
        &installed_service_dir(),
        &crate::binaries::rustdesk_binary_name(),
    );

    rt.block_on(run_pipe_server(stop_notify));
    // Tear down pipe handles and desktop hosts BEFORE reporting SERVICE_STOPPED to SCM.
    // Reads from a host end with its process. Do not wait for a stuck one.
    rt.shutdown_timeout(Duration::from_secs(3));

    set_scm_status(SERVICE_STOPPED, 0, NO_ERROR.0);
}

fn create_service_pipe_instance(
    first: bool,
) -> Result<tokio::net::windows::named_pipe::NamedPipeServer, String> {
    let mut sd = PSECURITY_DESCRIPTOR::default();
    let sddl_wide = HSTRING::from(SERVICE_PIPE_SDDL);
    // SAFETY: on success `sd` owns an allocation that is freed below.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl_wide.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .map_err(|e| format!("ConvertStringSecurityDescriptorToSecurityDescriptorW failed: {e}"))?;
    }
    let mut sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    };
    // SAFETY: `sa` and its descriptor stay valid during the call.
    let pipe_res = unsafe {
        ServerOptions::new()
            .first_pipe_instance(first)
            .max_instances(254)
            .reject_remote_clients(true)
            .access_inbound(true)
            .access_outbound(true)
            .create_with_security_attributes_raw(
                SERVICE_PIPE_NAME,
                &mut sa as *mut SECURITY_ATTRIBUTES as *mut c_void,
            )
    };
    // SAFETY: the descriptor was allocated by the conversion above.
    unsafe {
        if !sd.0.is_null() {
            let _ = LocalFree(Some(HLOCAL(sd.0)));
        }
    }
    pipe_res.map_err(|e| format!("failed to create service named pipe: {e}"))
}

async fn run_pipe_server(stop_notify: Arc<Notify>) {
    let mut server = None;
    for _ in 0..20 {
        match create_service_pipe_instance(true) {
            Ok(s) => {
                server = Some(s);
                break;
            }
            Err(_) => {
                tokio::select! {
                    _ = stop_notify.notified() => return,
                    _ = tokio::time::sleep(Duration::from_millis(150)) => {}
                }
            }
        }
    }
    let mut server = match server {
        Some(s) => s,
        None => return,
    };

    loop {
        tokio::select! {
            _ = stop_notify.notified() => break,
            accept_res = server.connect() => {
                let connected = server;
                if accept_res.is_ok() {
                    tokio::spawn(async move {
                        handle_pipe_client(connected).await;
                    });
                } else {
                    drop(connected);
                }
                // Never exit the Windows Service on transient pipe creation errors:
                // retry until a new listening instance is ready or SCM asks us to stop.
                loop {
                    match create_service_pipe_instance(false) {
                        Ok(next) => {
                            server = next;
                            break;
                        }
                        Err(_) => {
                            tokio::select! {
                                _ = stop_notify.notified() => return,
                                _ = tokio::time::sleep(Duration::from_millis(100)) => {}
                            }
                        }
                    }
                }
            }
        }
    }
}

async fn handle_pipe_client(pipe: tokio::net::windows::named_pipe::NamedPipeServer) {
    let mut reader = BufReader::new(pipe);
    let Ok(Ok(line)) =
        tokio::time::timeout(Duration::from_secs(5), super::read_frame(&mut reader)).await
    else {
        return;
    };

    let caller = desktop::Caller::of(HANDLE(reader.get_ref().as_raw_handle()));
    let response = match serde_json::from_str::<ServiceRequest>(line.trim()) {
        Ok(ServiceRequest::HostDesktop { follow_session }) => {
            return desktop::serve(reader, caller, follow_session).await
        }
        Ok(ServiceRequest::RevokeDesktop) => desktop::revoke_caller(caller),
        Ok(ServiceRequest::Ping) => ServiceResponse {
            ok: true,
            as_system: true,
            pid: Some(std::process::id()),
            // Clients from before this version look for both before they open a
            // desktop. An unlock request of theirs is refused as unsupported.
            session_bound_unlock: true,
            disconnected_session_unlock: true,
            desktop_host: desktop::installed_host().is_file(),
            desktop_authorized: caller.is_some_and(|caller| caller.is_authorized()),
            follows_session: true,
            ..Default::default()
        },
        _ => ServiceResponse {
            ok: false,
            error: Some("unsupported_service_operation".into()),
            as_system: true,
            ..Default::default()
        },
    };

    let mut pipe = reader.into_inner();
    if let Ok(mut out) = serde_json::to_string(&response) {
        out.push('\n');
        if pipe.write_all(out.as_bytes()).await.is_ok() {
            // Tokio's NamedPipeServer::flush is a no-op. Dropping the pipe
            // here can discard a queued reply before a slow client reads it.
            // A request uses one connection. Current and legacy clients close
            // after reading a line. Bound the wait for abandoned connections
            // instead of blocking a worker in FlushFileBuffers.
            let _ = tokio::time::timeout(Duration::from_secs(2), pipe.read(&mut [0])).await;
        }
    }
}

/// This service's own LocalSystem token, moved into an interactive session.
fn system_token_for_session(session_id: u32) -> Result<HANDLE, String> {
    // SAFETY: the caller owns the returned token. Others are closed on every path.
    unsafe {
        let mut cur_token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut cur_token)
            .map_err(|e| format!("OpenProcessToken failed: {e}"))?;
        let mut dup_token = HANDLE::default();
        let dup_res = DuplicateTokenEx(
            cur_token,
            TOKEN_ALL_ACCESS,
            None,
            SecurityImpersonation,
            TokenPrimary,
            &mut dup_token,
        );
        let _ = CloseHandle(cur_token);
        dup_res.map_err(|e| format!("DuplicateTokenEx failed: {e}"))?;

        if let Err(e) = SetTokenInformation(
            dup_token,
            TokenSessionId,
            &session_id as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        ) {
            let _ = CloseHandle(dup_token);
            return Err(format!("SetTokenInformation(TokenSessionId) failed: {e}"));
        }
        Ok(dup_token)
    }
}

const SAS_POLICY_KEY: PCWSTR = w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System");
const SAS_POLICY_VALUE: PCWSTR = w!("SoftwareSASGeneration");

/// Lets this service simulate Ctrl+Alt+Delete while it is held.
///
/// Windows silently ignores the request from a service unless this policy allows
/// it, and most computers never set it. Those that require the keys before
/// sign-in could then not be signed in to remotely. A value chosen by an administrator is
/// respected, even when it forbids the request.
struct SasPermission {
    restore: bool,
}

impl SasPermission {
    fn acquire() -> Self {
        // SAFETY: the names are static and no output buffer is requested.
        let configured = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                SAS_POLICY_KEY,
                SAS_POLICY_VALUE,
                RRF_RT_ANY,
                None,
                None,
                None,
            )
        };
        if configured != ERROR_FILE_NOT_FOUND {
            return Self { restore: false };
        }
        let services = 1u32;
        // SAFETY: the data pointer and length describe `services`.
        let set = unsafe {
            RegSetKeyValueW(
                HKEY_LOCAL_MACHINE,
                SAS_POLICY_KEY,
                SAS_POLICY_VALUE,
                REG_DWORD.0,
                Some(std::ptr::from_ref(&services).cast()),
                size_of::<u32>() as u32,
            )
        };
        Self {
            restore: set == NO_ERROR,
        }
    }
}

impl Drop for SasPermission {
    fn drop(&mut self) {
        if self.restore {
            // SAFETY: the names are static.
            let removed =
                unsafe { RegDeleteKeyValueW(HKEY_LOCAL_MACHINE, SAS_POLICY_KEY, SAS_POLICY_VALUE) };
            if removed != NO_ERROR {
                log::warn!("Could not restore the Ctrl+Alt+Delete policy: {removed:?}");
            }
        }
    }
}

fn invoke_send_sas_as_system() {
    // Overlapping requests would restore the policy under each other.
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let _permission = SasPermission::acquire();
    // SAFETY: SendSAS takes one BOOL and returns nothing. The library stays loaded
    // during the call.
    unsafe {
        if let Ok(hmod) = LoadLibraryW(&HSTRING::from("sas.dll")) {
            if let Some(proc) = GetProcAddress(hmod, PCSTR(c"SendSAS".as_ptr().cast())) {
                let send_sas: unsafe extern "system" fn(i32) = std::mem::transmute(proc);
                send_sas(0);
            }
            let _ = FreeLibrary(hmod);
        }
    }
    // Winlogon answers asynchronously. Keep the permission until it has.
    std::thread::sleep(Duration::from_millis(500));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn delayed_pipe_reader_gets_the_complete_ping_reply() {
        let name = format!(r"\\.\pipe\OpenBitFun-rd-test-{}", uuid::Uuid::new_v4());
        let server = ServerOptions::new()
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .create(&name)
            .unwrap();
        let mut client = ClientOptions::new().open(&name).unwrap();
        server.connect().await.unwrap();
        let handler = tokio::spawn(handle_pipe_client(server));
        let mut request = serde_json::to_vec(&ServiceRequest::Ping).unwrap();
        request.push(b'\n');
        client.write_all(&request).await.unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(!handler.is_finished());
        let mut reader = BufReader::new(client);
        let reply = tokio::time::timeout(
            Duration::from_secs(2),
            super::super::read_frame(&mut reader),
        )
        .await
        .unwrap()
        .unwrap();
        let status: ServiceResponse = serde_json::from_str(&reply).unwrap();
        assert!(status.is_service());
        assert_eq!(status.pid, Some(std::process::id()));
        drop(reader);
        tokio::time::timeout(Duration::from_secs(1), handler)
            .await
            .unwrap()
            .unwrap();
    }

    #[test]
    fn uac_cancellation_and_install_errors_remain_distinct() {
        use windows::Win32::Foundation::ERROR_ACCESS_DENIED;
        let cancelled = installation_error(&ERROR_CANCELLED.into());
        assert!(cancelled.starts_with("unlock_windows_setup_required:"));
        let denied = installation_error(&ERROR_ACCESS_DENIED.into());
        assert!(denied.starts_with("unlock_windows_install_failed:"));
    }

    #[tokio::test]
    #[ignore = "read-only; requires an isolated Windows VM with the current service installed"]
    async fn installed_service_identity_and_cancellation_on_real_pipe() {
        let helper = ping_service().await.unwrap();
        assert!(helper.is_service());
        assert_eq!(helper.pid, verified_service_pid());
        for (expected, allowed, error) in [
            (Some(0), true, "unverified remote desktop service"),
            (helper.pid, false, "unlock_disabled"),
        ] {
            assert_eq!(
                send_request(
                    &ServiceRequest::Ping,
                    Duration::from_secs(2),
                    expected,
                    &|| allowed
                )
                .await
                .unwrap_err(),
                error
            );
        }
        assert_eq!(ping_service().await.unwrap().pid, helper.pid);
    }

    #[tokio::test]
    #[ignore = "read-only; requires a clean Windows VM with no desktop service installed"]
    async fn fresh_guest_never_reports_a_ready_service() {
        assert!(!is_running());
        assert!(ping_service().await.is_err());
    }
}
