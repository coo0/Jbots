//! The running `openbitfun-rustdesk --host` of one session.
//!
//! macOS and Linux start it as a child of this process. Windows asks the local
//! OpenBitFun service for it, because only a LocalSystem host reaches
//! administrator windows, UAC prompts and the lock screen. There is no
//! user-level fallback on Windows: a session that silently stops responding at
//! the next elevated window is worse than a clear setup message.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

/// Time for a host to restore the display and release held keys.
const EXIT_GRACE: Duration = Duration::from_millis(1500);

type StderrTail = Arc<Mutex<VecDeque<String>>>;

pub(crate) struct HostProcess {
    input: Box<dyn AsyncWrite + Send + Sync + Unpin>,
    owner: Owner,
    stderr: StderrTail,
}

enum Owner {
    #[cfg(not(windows))]
    Child(tokio::process::Child),
    /// Resolves when the service has closed the connection.
    #[cfg(windows)]
    Service(tokio::task::JoinHandle<()>),
}

/// The host's JSON lines. The channel closes when the host has ended.
pub(crate) type HostLines = mpsc::Receiver<String>;

impl HostProcess {
    #[cfg(not(windows))]
    pub(crate) async fn start(
        _allowed: &(dyn Fn() -> bool + Sync),
    ) -> Result<(Self, HostLines), String> {
        let bin = crate::binaries::find_rustdesk_binary().ok_or_else(|| {
            "rustdesk_not_installed: openbitfun-rustdesk sidecar is not installed on this device"
                .to_string()
        })?;
        let mut cmd =
            openbitfun_services_core::process_manager::create_tokio_command(&bin.executable);
        cmd.arg("--host").current_dir(&bin.work_dir);
        Self::spawn(cmd).inspect_err(|e| {
            log::error!(
                "Failed to spawn openbitfun-rustdesk host ({}): {e}",
                bin.executable.display()
            );
        })
    }

    #[cfg(not(windows))]
    pub(crate) fn spawn(mut cmd: tokio::process::Command) -> Result<(Self, HostLines), String> {
        use std::process::Stdio;

        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("rustdesk_spawn_failed: {e}"))?;
        let (Some(input), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err("rustdesk_spawn_failed: missing standard streams".into());
        };
        let tail = StderrTail::default();
        let (lines, received) = mpsc::channel(64);
        tokio::spawn(forward_lines(stdout, lines));
        let stderr_tail = Arc::clone(&tail);
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                record_stderr(&stderr_tail, &line);
            }
        });
        Ok((
            Self {
                input: Box::new(input),
                owner: Owner::Child(child),
                stderr: tail,
            },
            received,
        ))
    }

    #[cfg(windows)]
    pub(crate) async fn start(
        allowed: &(dyn Fn() -> bool + Sync),
    ) -> Result<(Self, HostLines), String> {
        let connection = crate::system_service::windows::desktop::open(allowed)
            .await
            .inspect_err(|error| log::error!("Windows desktop host did not start: {error}"))?;
        // Reading through the buffered half keeps lines that arrived together
        // with the service's reply.
        let (output, input) = tokio::io::split(connection);
        let tail = StderrTail::default();
        let (lines, received) = mpsc::channel(64);
        let stderr_tail = Arc::clone(&tail);
        let reader = tokio::spawn(async move {
            let mut output = BufReader::new(output).lines();
            while let Ok(Some(line)) = output.next_line().await {
                match service_event(&line) {
                    Some(ServiceEvent::Stderr(line)) => record_stderr(&stderr_tail, &line),
                    Some(ServiceEvent::Exit(code)) => {
                        log::info!("Windows desktop host ended with code {code:?}");
                    }
                    // A closing session no longer reads its lines.
                    None => drop(lines.send(line).await),
                }
            }
        });
        Ok((
            Self {
                input: Box::new(input),
                owner: Owner::Service(reader),
                stderr: tail,
            },
            received,
        ))
    }

    pub(crate) async fn send(&mut self, line: &str) -> Result<(), String> {
        async {
            self.input.write_all(line.as_bytes()).await?;
            self.input.write_all(b"\n").await?;
            self.input.flush().await
        }
        .await
        .map_err(|e: std::io::Error| format!("rustdesk_stdin_failed: {e}"))
    }

    /// Orderly end. Closing its input makes the host restore the display and
    /// exit. It is ended when it does not.
    pub(crate) async fn shutdown(self) {
        match self.owner {
            #[cfg(not(windows))]
            Owner::Child(mut child) => {
                drop(self.input);
                if tokio::time::timeout(EXIT_GRACE, child.wait())
                    .await
                    .is_err()
                {
                    let _ = child.kill().await;
                }
            }
            #[cfg(windows)]
            Owner::Service(mut reader) => {
                let mut input = self.input;
                let line = format!("{}\n", crate::system_service::CLOSE_LINE);
                let _ = input.write_all(line.as_bytes()).await;
                // The service applies the same grace, then ends the host.
                let limit = EXIT_GRACE + Duration::from_secs(3);
                if tokio::time::timeout(limit, &mut reader).await.is_err() {
                    // Dropping both halves disconnects, which also ends it.
                    reader.abort();
                }
            }
        }
    }

    /// Ends a host that failed to start and returns what it reported.
    pub(crate) async fn abandon(self) -> String {
        let tail = Arc::clone(&self.stderr);
        self.shutdown().await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        let Ok(lines) = tail.lock() else {
            return String::new();
        };
        let joined = lines.iter().cloned().collect::<Vec<_>>().join(" | ");
        joined.chars().take(400).collect()
    }
}

#[cfg(not(windows))]
async fn forward_lines(stdout: tokio::process::ChildStdout, lines: mpsc::Sender<String>) {
    let mut output = BufReader::new(stdout).lines();
    while let Ok(Some(line)) = output.next_line().await {
        // Keep draining for a session that no longer reads.
        let _ = lines.send(line).await;
    }
}

#[cfg(any(windows, test))]
#[derive(Debug, PartialEq)]
enum ServiceEvent {
    Stderr(String),
    Exit(Option<u64>),
}

#[cfg(any(windows, test))]
fn service_event(line: &str) -> Option<ServiceEvent> {
    // Statistics arrive several times a second. Only the service's own lines
    // are decoded here.
    if !line.contains(r#""type":"host"#) {
        return None;
    }
    let event: serde_json::Value = serde_json::from_str(line).ok()?;
    match event["type"].as_str()? {
        "hostStderr" => Some(ServiceEvent::Stderr(event["line"].as_str()?.to_owned())),
        "hostExit" => Some(ServiceEvent::Exit(event["code"].as_u64())),
        _ => None,
    }
}

fn record_stderr(tail: &StderrTail, line: &str) {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return;
    }
    let clipped: String = trimmed.chars().take(240).collect();
    log::warn!("openbitfun-rustdesk host stderr: {clipped}");
    if let Ok(mut lines) = tail.lock() {
        if lines.len() >= 12 {
            lines.pop_front();
        }
        lines.push_back(clipped);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_services_own_lines_are_taken_out_of_the_stream() {
        assert_eq!(
            service_event(r#"{"line":"no display","type":"hostStderr"}"#),
            Some(ServiceEvent::Stderr("no display".into()))
        );
        assert_eq!(
            service_event(r#"{"code":3,"type":"hostExit"}"#),
            Some(ServiceEvent::Exit(Some(3)))
        );
        assert_eq!(
            service_event(r#"{"code":null,"type":"hostExit"}"#),
            Some(ServiceEvent::Exit(None))
        );
        for host in [r#"{"type":"ready","port":1}"#, r#"{"type":"stats"}"#, "x"] {
            assert_eq!(service_event(host), None);
        }
    }

    /// Starts a host the way a session does and waits until it is ready.
    #[cfg(windows)]
    async fn start_ready() -> (HostProcess, HostLines) {
        let (mut process, mut lines) = HostProcess::start(&|| true).await.unwrap();
        let token = "0123456789abcdef".repeat(4);
        let start = serde_json::json!({
            "protocol": 2, "token": token, "viewOnly": true, "hostViewer": true,
        });
        process.send(&start.to_string()).await.unwrap();
        loop {
            let line = tokio::time::timeout(Duration::from_secs(30), lines.recv())
                .await
                .expect("the host did not become ready")
                .expect("the host ended before it was ready");
            if line.contains(r#""type":"ready""#) {
                return (process, lines);
            }
        }
    }

    #[cfg(windows)]
    async fn wait_until_ended(lines: &mut HostLines) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while lines.recv().await.is_some() {}
        })
        .await
        .expect("the host is still running");
    }

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "installs and removes the system service; requires an isolated Windows VM, an elevated process and the packaged binaries next to this test"]
    async fn approval_controls_the_protected_host_on_a_real_service() {
        use crate::system_service::windows::{desktop, ensure_installed};
        let refused = || async {
            let error = HostProcess::start(&|| true).await.err().unwrap();
            assert!(
                error.starts_with("unlock_windows_setup_required"),
                "{error}"
            );
        };

        refused().await;
        ensure_installed("").await.unwrap();

        let (process, mut lines) = start_ready().await;
        process.shutdown().await;
        wait_until_ended(&mut lines).await;

        // Access withdrawn before the request reaches the service.
        assert!(HostProcess::start(&|| false).await.is_err());

        let (_kept, mut open) = start_ready().await;
        desktop::revoke().await.unwrap();
        wait_until_ended(&mut open).await;
        refused().await;

        // Approving again also replaces the files of a running service.
        ensure_installed("").await.unwrap();
        let (process, mut again) = start_ready().await;
        process.shutdown().await;
        wait_until_ended(&mut again).await;
    }
}
