//! Desktop-only inputs and local status for JBots update discovery.

use openbitfun_services_core::jbots_updates::{self, InstalledVersion, Target};
pub(crate) use openbitfun_services_core::jbots_updates::{configured, Report};

fn target_for(
    os: &str,
    arch: &str,
    windows_setup: impl FnOnce() -> Result<bool, String>,
) -> Result<Target, String> {
    match (os, arch) {
        ("linux", "x86_64") => Ok(Target::LinuxX64),
        ("macos", "aarch64") => Ok(Target::MacosArm64),
        ("macos", "x86_64") => Ok(Target::MacosX64),
        ("windows", "x86_64") => Ok(if windows_setup()? {
            Target::WindowsX64Setup
        } else {
            Target::WindowsX64Portable
        }),
        _ => Err("No JBots desktop update package is available for this platform".into()),
    }
}

fn local_target() -> Result<Target, String> {
    if cfg!(target_env = "ohos") {
        return Err("HarmonyOS updates are managed by the system".into());
    }
    target_for(std::env::consts::OS, std::env::consts::ARCH, || {
        #[cfg(windows)]
        return crate::update_maintenance::windows_setup_managed();
        #[cfg(not(windows))]
        Err("Windows package detection is unavailable on this platform".into())
    })
}

fn directory() -> Result<std::path::PathBuf, &'static str> {
    let paths =
        openbitfun_core::infrastructure::try_get_path_manager_arc().map_err(|_| "storage")?;
    // The catalog's checkpoint and rollout seed must survive restarts and cache eviction.
    Ok(paths.user_data_dir().join("jbots-update-discovery"))
}

pub(crate) async fn native_offer(
    url: &str,
    retrying: impl Fn() + Send + Sync,
) -> Result<jbots_updates::NativeOffer, &'static str> {
    jbots_updates::native_offer(
        &directory()?,
        local_target().map_err(|_| "installed")?,
        InstalledVersion::Semver(crate::VERSION),
        url,
        retrying,
    )
    .await
}

pub(crate) async fn prepare(
    url: &str,
    install: bool,
    progress: impl Fn(u64, u64) + Send + Sync,
    before_persist: impl FnOnce() -> Result<(), &'static str> + Send,
) -> Result<jbots_updates::Prepared, &'static str> {
    jbots_updates::prepare_with_commit(
        &directory()?,
        local_target().map_err(|_| "installed")?,
        InstalledVersion::Semver(crate::VERSION),
        url,
        install,
        progress,
        before_persist,
    )
    .await
}

async fn check_local() -> Result<Report, &'static str> {
    Ok(jbots_updates::check(
        &directory()?,
        local_target().map_err(|_| "installed")?,
        InstalledVersion::Semver(crate::VERSION),
        // The native desktop scheduler already enforces the six-hour interval.
        true,
    )
    .await)
}

pub(crate) async fn check() -> Report {
    if !configured() {
        return Report::disabled();
    }
    let report = check_local().await.unwrap_or_else(Report::failed);
    if let Some(code) = report.error {
        log::warn!("JBots update check failed: {code}");
    }
    report
}

/// Synchronous and offline; callers must use a blocking worker.
pub(crate) fn cached_native_offer() -> Result<Option<jbots_updates::NativeOffer>, &'static str> {
    jbots_updates::cached_native_offer(
        &directory()?,
        local_target().map_err(|_| "installed")?,
        InstalledVersion::Semver(crate::VERSION),
    )
}

/// Check current activity, not a persisted "running" flag left by an earlier process.
pub(crate) async fn ensure_idle(host: &crate::host::NativeHost) -> Result<(), &'static str> {
    use crate::runtime::{DesktopRuntimeContext, DesktopSessionScopeRequest};
    use openbitfun_core::agentic::coordination::get_global_scheduler;
    use openbitfun_core::agentic::tools::implementations::exec_command::{
        background_command_output_capture, ListBackgroundCommandOutputRequest,
    };

    let state = host
        .try_state::<crate::api::app_state::AppState>()
        .ok_or("activity")?;
    let runtime = host
        .try_state::<DesktopRuntimeContext>()
        .ok_or("activity")?;
    let scheduler = get_global_scheduler().ok_or("activity")?;
    for workspace in state.workspace_service.get_opened_workspaces().await {
        let scope = DesktopSessionScopeRequest {
            // The session resolver owns remote storage and SSH bindings by id.
            workspace_id: Some(workspace.id),
            workspace_path: String::new(),
            remote_connection_id: None,
            remote_ssh_host: None,
        };
        let sessions = runtime
            .session_application()
            .list_persisted_sessions(scope)
            .await
            .map_err(|_| "activity")?;
        if sessions.iter().any(|session| {
            scheduler.is_session_busy_or_queued(&session.session_id)
                || state
                    .acp_client_service
                    .as_ref()
                    .is_some_and(|acp| acp.running_turn_id(&session.session_id).is_some())
        }) {
            return Err("tasks");
        }
    }
    let commands = background_command_output_capture()
        .list(ListBackgroundCommandOutputRequest {
            agent_session_id: None,
        })
        .await;
    if commands
        .activities
        .iter()
        .any(|activity| activity.ended_at.is_none())
        || !state
            .active_transfers
            .lock()
            .map_err(|_| "activity")?
            .is_empty()
    {
        return Err("tasks");
    }
    if let Some(server) = crate::backend_protocol::ws::global_server() {
        let status = server.status();
        if status.owner_connections != 0
            || status.paired_connections != 0
            || status.account_device_connections != 0
        {
            return Err("connections");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_the_running_architecture_and_windows_package_kind() {
        let not_windows = || panic!("must not probe a Windows installation");
        for (os, arch, target) in [
            ("linux", "x86_64", Target::LinuxX64),
            ("macos", "x86_64", Target::MacosX64),
            ("macos", "aarch64", Target::MacosArm64),
        ] {
            assert_eq!(target_for(os, arch, not_windows), Ok(target));
        }
        assert_eq!(
            target_for("windows", "x86_64", || Ok(true)),
            Ok(Target::WindowsX64Setup)
        );
        assert_eq!(
            target_for("windows", "x86_64", || Ok(false)),
            Ok(Target::WindowsX64Portable)
        );
        assert!(target_for("windows", "x86_64", || Err("unreadable".into())).is_err());
        assert!(target_for("windows", "aarch64", not_windows).is_err());
        assert!(target_for("linux", "aarch64", not_windows).is_err());
    }
}
