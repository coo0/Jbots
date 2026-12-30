//! `permission_guide` (`ControllerLocal`): what the user still has to add to
//! the privacy lists of this Mac, for the guide beside System Settings.

use openbitfun_product_domains::permission_guide::{PermissionGuideRequest, PermissionGuideStatus};

/// Reads the missing grants and, when asked, opens the list of the first one.
// @backend-command
pub async fn permission_guide(
    request: PermissionGuideRequest,
) -> Result<PermissionGuideStatus, String> {
    #[cfg(target_os = "macos")]
    return macos::guide(request).await;
    #[cfg(not(target_os = "macos"))]
    {
        let _ = request;
        Err("permission_guide_unsupported: only macOS keeps these lists".to_string())
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::path::{Path, PathBuf};

    use openbitfun_agent_tools::computer_use_permissions::ComputerPermissionKind as Kind;
    use openbitfun_computer_use::macos_grant;
    use openbitfun_product_domains::permission_guide::{
        PermissionGuideBounds, PermissionGuideList, PermissionGuideRequest, PermissionGuideScope,
        PermissionGuideStatus, PermissionGuideStep,
    };
    use openbitfun_services_integrations::remote_connect::device;

    pub(super) async fn guide(
        request: PermissionGuideRequest,
    ) -> Result<PermissionGuideStatus, String> {
        let steps = match request.scope {
            PermissionGuideScope::RemoteDesktop => remote_desktop_steps().await?,
            PermissionGuideScope::Accessibility => vec![step(
                PermissionGuideList::Accessibility,
                &this_app()?,
                macos_grant::is_granted(Kind::Accessibility),
            )],
            PermissionGuideScope::ScreenRecording => vec![screen_recording_step().await?],
        };
        let missing = steps.iter().find(|step| !step.granted);
        if let Some(step) = missing.filter(|_| request.open_settings) {
            macos_grant::open_settings(match step.list {
                PermissionGuideList::Accessibility => Kind::Accessibility,
                PermissionGuideList::ScreenRecording => Kind::ScreenRecording,
            })
            .await?;
        }
        let window = macos_grant::settings_window().map(|bounds| PermissionGuideBounds {
            x: bounds.left,
            y: bounds.top,
            width: bounds.width,
            height: bounds.height,
        });
        Ok(PermissionGuideStatus::new(steps, window))
    }

    /// Screen Recording comes last, because macOS may offer to quit the app after it.
    async fn remote_desktop_steps() -> Result<Vec<PermissionGuideStep>, String> {
        if !crate::jbots::remote_desktop_enabled() {
            return Err(crate::host::unsupported_in_native_host("remote_desktop"));
        }
        if !device::remote_control_allowed().unwrap_or(false) {
            return Err("remote_control_disabled".into());
        }
        let app = this_app()?;
        let (screen, input) = openbitfun_remote_desktop::local_access().await?;
        Ok(vec![
            step(PermissionGuideList::Accessibility, &app, input),
            step(PermissionGuideList::ScreenRecording, &app, screen),
        ])
    }

    /// A running process may keep the answer it got first, so a new one is
    /// asked as well while this one is refused.
    async fn screen_recording_step() -> Result<PermissionGuideStep, String> {
        let here = macos_grant::is_granted(Kind::ScreenRecording);
        let granted = if here || !crate::jbots::remote_desktop_enabled() {
            here
        } else {
            match openbitfun_remote_desktop::local_access().await {
                Ok((screen, _)) => screen,
                Err(error) => {
                    log::debug!("Screen Recording was only checked in this process: {error}");
                    false
                }
            }
        };
        let mut step = step(PermissionGuideList::ScreenRecording, &this_app()?, granted);
        step.restart_required = granted && !here;
        Ok(step)
    }

    fn this_app() -> Result<PathBuf, String> {
        macos_grant::file_to_grant().ok_or_else(|| "permission_guide_file_unknown".to_string())
    }

    fn step(list: PermissionGuideList, file: &Path, granted: bool) -> PermissionGuideStep {
        // System Settings lists an app without its extension.
        let name = if file.extension().is_some_and(|ext| ext == "app") {
            file.file_stem()
        } else {
            file.file_name()
        };
        PermissionGuideStep {
            list,
            file_path: file.to_string_lossy().into_owned(),
            file_name: name.unwrap_or_default().to_string_lossy().into_owned(),
            granted,
            restart_required: false,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn files_are_named_as_system_settings_lists_them() {
            for (path, name) in [
                ("/Applications/OpenBitFun.app", "OpenBitFun"),
                ("/usr/local/bin/openbitfun", "openbitfun"),
            ] {
                let step = step(PermissionGuideList::Accessibility, Path::new(path), false);
                assert_eq!(step.file_name, name);
                assert_eq!(step.file_path, path);
            }
        }

        #[tokio::test]
        async fn reading_the_status_opens_nothing_and_names_a_real_file() {
            let status = guide(PermissionGuideRequest {
                scope: PermissionGuideScope::Accessibility,
                open_settings: false,
            })
            .await
            .unwrap();
            assert_eq!(status.steps.len(), 1);
            assert!(Path::new(&status.steps[0].file_path).exists());
        }
    }
}
