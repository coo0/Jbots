//! Guided macOS privacy grants. macOS has no API to grant these: the user adds
//! the right file to a list in System Settings. The backend decides what is
//! missing and which file that is; the UI only shows it.

use serde::{Deserialize, Serialize};

/// What the user is setting up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionGuideScope {
    /// Everything a remote desktop session needs on this Mac.
    RemoteDesktop,
    /// Desktop control by agents: reading and operating applications.
    Accessibility,
    /// Desktop control by agents: seeing windows.
    ScreenRecording,
}

/// Request for `permission_guide` (`ControllerLocal`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionGuideRequest {
    pub scope: PermissionGuideScope,
    /// Also open the System Settings list of the first missing grant.
    #[serde(default)]
    pub open_settings: bool,
}

/// The System Settings list a file belongs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionGuideList {
    Accessibility,
    ScreenRecording,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionGuideStep {
    pub list: PermissionGuideList,
    /// The application or executable macOS attributes the access to. In a
    /// development build this is the program that started OpenBitFun.
    pub file_path: String,
    /// Its name as System Settings lists it.
    pub file_name: String,
    pub granted: bool,
    /// Granted, but this process only sees it after a restart.
    #[serde(default)]
    pub restart_required: bool,
}

/// Screen rectangle in points from the top left of the main display.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PermissionGuideBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionGuideStatus {
    pub steps: Vec<PermissionGuideStep>,
    /// Index of the first missing grant; `None` once everything is granted.
    pub current: Option<usize>,
    /// Where System Settings is, to place the guide beside it.
    pub settings_window: Option<PermissionGuideBounds>,
}

impl PermissionGuideStatus {
    pub fn new(
        steps: Vec<PermissionGuideStep>,
        settings_window: Option<PermissionGuideBounds>,
    ) -> Self {
        Self {
            current: steps.iter().position(|step| !step.granted),
            steps,
            settings_window,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_missing_grant_is_current() {
        let step = |granted| PermissionGuideStep {
            list: PermissionGuideList::Accessibility,
            file_path: "/Applications/OpenBitFun.app".into(),
            file_name: "OpenBitFun".into(),
            granted,
            restart_required: false,
        };
        let status = PermissionGuideStatus::new(vec![step(true), step(false), step(false)], None);
        assert_eq!(status.current, Some(1));
        let status = PermissionGuideStatus::new(vec![step(true)], None);
        assert_eq!(status.current, None);
        assert_eq!(PermissionGuideStatus::new(vec![], None).current, None);
    }

    #[test]
    fn asking_for_the_status_does_not_open_anything() {
        let request: PermissionGuideRequest =
            serde_json::from_str(r#"{"scope":"remote_desktop"}"#).unwrap();
        assert!(!request.open_settings);
    }
}
