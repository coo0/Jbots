//! `openbitfun remote-control desktop [status|on|off]`.
//!
//! Presentation of this device's "Allow remote desktop control" switch, which
//! the desktop app on this machine shares. `openbitfun-remote-desktop` owns the
//! rules and the password check. Nothing typed here is stored.

use std::io::{IsTerminal, Write};

use anyhow::{anyhow, bail, Context, Result};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use openbitfun_product_domains::remote_desktop::{
    RemoteDesktopSetUnlockRequest, RemoteDesktopUnlockStatusResponse,
};
use openbitfun_remote_desktop::unlock::RemoteUnlockManager;
use zeroize::Zeroizing;

use crate::management::RawModeGuard;

pub(crate) async fn run(action: crate::DesktopAccessAction) -> Result<()> {
    if option_env!("JBOTS_SERVICES") == Some("1") {
        bail!("Remote desktop is not supported by this build");
    }
    let manager = RemoteUnlockManager::new();
    let status = match action {
        crate::DesktopAccessAction::Status => manager.status().await,
        crate::DesktopAccessAction::Off => {
            let request = RemoteDesktopSetUnlockRequest::default();
            manager.configure(request).await.map_err(explain)?
        }
        crate::DesktopAccessAction::On => {
            // Windows asks an administrator instead of a password.
            let password = if cfg!(target_os = "windows") {
                println!("Confirm the Windows administrator prompt if one appears.");
                None
            } else {
                let username = manager.status().await.username;
                Some(read_password(&format!(
                    "Password of {username} on this device: "
                ))?)
            };
            let request = RemoteDesktopSetUnlockRequest {
                enabled: true,
                password: password.map(|password| password.to_string()),
                username: None,
            };
            manager.configure(request).await.map_err(explain)?
        }
    };
    print!("{}", describe(&status));
    #[cfg(target_os = "macos")]
    if matches!(action, crate::DesktopAccessAction::On) {
        permissions::guide().await;
    }
    Ok(())
}

/// The two macOS permissions a remote desktop session needs.
#[cfg(target_os = "macos")]
mod permissions {
    use std::path::Path;

    use openbitfun_agent_tools::computer_use_permissions::ComputerPermissionKind as Kind;
    use openbitfun_computer_use::macos_grant;
    use openbitfun_services_core::process_manager::create_tokio_command;

    pub(super) async fn guide() {
        let here = macos_grant::file_to_grant();
        // A running daemon hosts the session and may belong to another program
        // than this terminal, whose own access then says nothing about it.
        let daemon = crate::daemon::pid::running_daemon_pid();
        let file = match daemon.and_then(macos_grant::file_to_grant_for) {
            Some(file) => file,
            None => match &here {
                Some(file) => file.clone(),
                None => return,
            },
        };
        let access = if here.as_ref() == Some(&file) {
            openbitfun_remote_desktop::local_access().await.ok()
        } else {
            None
        };
        let missing: Vec<Kind> = [
            (Kind::Accessibility, access.map(|(_, input)| input)),
            (Kind::ScreenRecording, access.map(|(screen, _)| screen)),
        ]
        .into_iter()
        .filter(|(_, granted)| *granted != Some(true))
        .map(|(kind, _)| kind)
        .collect();
        let Some(first) = missing.first().copied() else {
            return;
        };
        print!("{}", steps(&missing, &file));
        if crate::ui::github_login::is_ssh_session() {
            println!("Do this at the Mac itself or through its screen sharing.");
            return;
        }
        if let Err(error) = macos_grant::open_settings(first).await {
            println!("Open System Settings yourself ({error}).");
        }
        let shown = create_tokio_command("/usr/bin/open")
            .arg("-R")
            .arg(&file)
            .status()
            .await;
        if shown.is_ok_and(|status| status.success()) {
            println!("System Settings is open, and Finder shows the file to drag.");
        }
    }

    pub(super) fn steps(missing: &[Kind], file: &Path) -> String {
        let mut text = format!(
            "\nmacOS must allow {} to show and control this screen:\n",
            file.display()
        );
        for (index, kind) in missing.iter().enumerate() {
            let list = match kind {
                Kind::Accessibility => "Accessibility",
                _ => "Screen & System Audio Recording",
            };
            text.push_str(&format!(
                "  {}. System Settings > Privacy & Security > {list}: drag the file into the list, or switch it on if it is already there.\n",
                index + 1
            ));
        }
        text
    }
}

fn describe(status: &RemoteDesktopUnlockStatusResponse) -> String {
    let mut text = format!(
        "Remote desktop control: {}\n",
        if status.enabled { "on" } else { "off" }
    );
    if !status.enabled {
        text.push_str(
            "Your other devices cannot open this desktop. Turn it on with `openbitfun remote-control desktop on`.\n",
        );
        return text;
    }
    if let Some(reason) = &status.setup_reason {
        text.push_str(&format!("{}\n", hint(reason)));
    }
    if status.update_available {
        text.push_str(
            "The installed Windows service is older than this version. Run `openbitfun remote-control desktop on` to update it.\n",
        );
    }
    text
}

fn explain(error: String) -> anyhow::Error {
    anyhow!("{} ({error})", hint(&error))
}

fn hint(reason: &str) -> &'static str {
    match reason.split(':').next().unwrap_or_default().trim() {
        "unlock_password_required" => "The login password of this device is required.",
        "unlock_invalid_password" => "This device rejected the password.",
        "unlock_invalid_username" => "Only the signed-in account of this device can turn this on.",
        "unlock_auth_failed" => "This device could not check the password.",
        "unlock_not_confirmed" => {
            "Unlock this device's screen, then run `openbitfun remote-control desktop on` again."
        }
        "remote_desktop_screen_in_use" => {
            "Another account is using this device's screen. Sign it out or switch to your account, then try again."
        }
        "unlock_disabled" => "Remote desktop control was turned off meanwhile.",
        "unlock_windows_setup_required" => {
            "The OpenBitFun Windows service is not ready. Run `openbitfun remote-control desktop on` to install it."
        }
        "unlock_windows_install_failed" => {
            "The OpenBitFun Windows service was not installed. Confirm the administrator prompt and try again."
        }
        "unlock_linux_loginctl_required" => {
            "Remote desktop needs a graphical session registered with systemd-logind."
        }
        "unlock_unsupported_platform" => "This system cannot be controlled by remote desktop.",
        _ => "Remote desktop control is not completely set up.",
    }
}

enum Input {
    Edited,
    Done,
    Cancelled,
}

fn apply_key(password: &mut Zeroizing<String>, key: KeyEvent) -> Input {
    let control = key.modifiers.contains(KeyModifiers::CONTROL);
    // Windows reports AltGr characters as Ctrl+Alt.
    let command = control && !key.modifiers.contains(KeyModifiers::ALT);
    match key.code {
        KeyCode::Enter => return Input::Done,
        KeyCode::Esc => return Input::Cancelled,
        KeyCode::Char('c' | 'd') if command => return Input::Cancelled,
        KeyCode::Char('u') if command => password.clear(),
        KeyCode::Backspace => drop(password.pop()),
        KeyCode::Char(c) if !command => push(password, c),
        _ => {}
    }
    Input::Edited
}

/// Growing a `String` leaves the old buffer behind, so replace it instead.
fn push(password: &mut Zeroizing<String>, c: char) {
    if password.capacity() < password.len() + c.len_utf8() {
        let mut larger = Zeroizing::new(String::with_capacity((password.len() + 4) * 2));
        larger.push_str(password);
        *password = larger;
    }
    password.push(c);
}

/// Nothing typed here is echoed, and no argument or pipe is accepted: both end
/// up in shell history, process lists or scripts.
fn read_password(prompt: &str) -> Result<Zeroizing<String>> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        bail!("Run this command in a terminal: the password is typed there and never passed as an argument");
    }
    print!("{prompt}");
    std::io::stdout().flush()?;
    crossterm::terminal::enable_raw_mode().context("Failed to hide the password input")?;
    let guard = RawModeGuard;
    let mut password = Zeroizing::new(String::with_capacity(128));
    let done = loop {
        match event::read().context("Failed to read the password")? {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                match apply_key(&mut password, key) {
                    Input::Edited => {}
                    Input::Done => break true,
                    Input::Cancelled => break false,
                }
            }
            _ => {}
        }
    };
    drop(guard);
    println!();
    if !done {
        bail!("Cancelled. Nothing was changed");
    }
    if password.is_empty() {
        bail!("The login password of this device is required");
    }
    Ok(password)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn password_input_edits_and_never_mistakes_shortcuts_for_text() {
        let mut password = Zeroizing::new(String::new());
        for c in "aé密🔑x".chars() {
            apply_key(&mut password, key(KeyCode::Char(c), KeyModifiers::NONE));
        }
        apply_key(&mut password, key(KeyCode::Backspace, KeyModifiers::NONE));
        let alt_gr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        apply_key(&mut password, key(KeyCode::Char('@'), alt_gr));
        apply_key(
            &mut password,
            key(KeyCode::Char('v'), KeyModifiers::CONTROL),
        );
        assert_eq!(password.as_str(), "aé密🔑@");
        for code in [KeyCode::Char('c'), KeyCode::Char('d')] {
            assert!(matches!(
                apply_key(&mut password, key(code, KeyModifiers::CONTROL)),
                Input::Cancelled
            ));
        }
        apply_key(
            &mut password,
            key(KeyCode::Char('u'), KeyModifiers::CONTROL),
        );
        assert!(password.is_empty());
        assert!(matches!(
            apply_key(&mut password, key(KeyCode::Enter, KeyModifiers::NONE)),
            Input::Done
        ));
    }

    #[test]
    fn status_adds_what_is_missing_only_while_the_switch_is_on() {
        let mut status = RemoteDesktopUnlockStatusResponse {
            setup_reason: Some("unlock_windows_setup_required".into()),
            ..Default::default()
        };
        let off = describe(&status);
        assert!(off.starts_with("Remote desktop control: off\n"));
        assert!(!off.contains("not ready"));
        status.enabled = true;
        status.update_available = true;
        let on = describe(&status);
        assert!(on.starts_with("Remote desktop control: on\n"));
        assert!(on.contains("not ready") && on.contains("older"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_steps_name_the_file_and_only_the_missing_lists() {
        use openbitfun_agent_tools::computer_use_permissions::ComputerPermissionKind as Kind;
        let file = std::path::Path::new("/usr/local/bin/openbitfun");
        let both = permissions::steps(&[Kind::Accessibility, Kind::ScreenRecording], file);
        assert!(both.contains("/usr/local/bin/openbitfun"));
        assert!(both.contains("1. System Settings > Privacy & Security > Accessibility"));
        assert!(both.contains("2. System Settings > Privacy & Security > Screen"));
        let one = permissions::steps(&[Kind::ScreenRecording], file);
        assert!(one.contains("1. System Settings > Privacy & Security > Screen"));
        assert!(!one.contains("Accessibility"));
    }
}
