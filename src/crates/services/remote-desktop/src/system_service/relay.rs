//! Carries a desktop host's JSON lines over one service connection.
//!
//! Client to service: the host's own input lines, then `close` for an orderly
//! end. A lost connection has the same effect. Service to client: the host's
//! output lines unchanged, plus `hostStderr` and `hostExit` events. The host's
//! own [`SECURE_ATTENTION_LINE`] is for the service and is not passed on.
//! [`super::follow`] runs one host after the other over the same connection.

use std::future::Future;
use std::time::Duration;

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

/// Sent instead of closing the connection when the caller wants to know that
/// the host has restored the display and released held keys.
pub(crate) const CLOSE_LINE: &str = "close";
/// The host asks for Ctrl+Alt+Delete, which Windows accepts only from a service.
pub(super) const SECURE_ATTENTION_LINE: &str = r#"{"type":"secureAttention"}"#;
const READY_MARK: &str = r#""type":"ready""#;
/// Time a host has to clean up before it is ended.
const GRACE: Duration = Duration::from_millis(1500);

pub(super) struct HostStreams {
    pub stdin: Box<dyn AsyncWrite + Send + Unpin>,
    pub stdout: Box<dyn AsyncRead + Send + Unpin>,
    pub stderr: Box<dyn AsyncRead + Send + Unpin>,
}

/// The caller's lines. Reading them in a task of its own keeps a half-received
/// line when one host ends and the next one starts. The channel closes when the
/// connection is lost or carries anything but complete lines.
pub(super) struct Requests {
    pub lines: mpsc::Receiver<String>,
    reader: tokio::task::JoinHandle<()>,
}

impl Requests {
    pub(super) fn read(mut connection: impl AsyncBufRead + Send + Unpin + 'static) -> Self {
        let (sender, lines) = mpsc::channel(16);
        let reader = tokio::spawn(async move {
            while let Ok(line) = super::read_frame(&mut connection).await {
                if sender.send(line).await.is_err() {
                    break;
                }
            }
        });
        Self { lines, reader }
    }
}

impl Drop for Requests {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

pub(super) fn is_close(line: &str) -> bool {
    line.trim() == CLOSE_LINE
}

pub(super) enum End<T> {
    /// The host closed its output or its input.
    Host,
    /// The caller asked for the end or is gone.
    Caller,
    Stopped(T),
}

pub(super) fn stderr_event(line: &str) -> String {
    let line: String = line.trim().chars().take(400).collect();
    serde_json::json!({ "type": "hostStderr", "line": line }).to_string()
}

#[cfg(target_os = "windows")]
pub(super) fn exit_event(code: Option<u32>) -> String {
    serde_json::json!({ "type": "hostExit", "code": code }).to_string()
}

pub(super) async fn send_line<W: AsyncWrite + Unpin>(
    client: &mut W,
    line: &str,
) -> std::io::Result<()> {
    client.write_all(format!("{line}\n").as_bytes()).await?;
    client.flush().await
}

/// Serves one host. Returns when the host closed its output, or when the caller,
/// the connection or `stop` ended it and the grace period is over. The owner
/// must then end the host process.
///
/// `start` holds the caller's first line, which every host needs. It is recorded
/// from the first host and repeated to later ones. `ready` reports whether this
/// host became ready.
pub(super) async fn run<W: AsyncWrite + Unpin, T>(
    requests: &mut mpsc::Receiver<String>,
    client: &mut W,
    host: HostStreams,
    start: &mut Option<String>,
    ready: &mut bool,
    stop: impl Future<Output = T>,
    secure_attention: impl Fn(),
) -> End<T> {
    let HostStreams {
        mut stdin,
        stdout,
        stderr,
    } = host;
    // Owns stdin: finishing for any reason closes it, which ends the host.
    let forward = async move {
        let mut repeated = start.clone();
        loop {
            let line = match repeated.take() {
                Some(line) => line,
                None => match requests.recv().await {
                    Some(line) if !is_close(&line) => line,
                    _ => return End::Caller,
                },
            };
            if start.is_none() {
                *start = Some(line.clone());
            }
            if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                return End::Host;
            }
        }
    };
    let output = async {
        let mut stdout = BufReader::new(stdout).lines();
        let mut stderr = BufReader::new(stderr).lines();
        let (mut out_open, mut err_open, mut connected) = (true, true, true);
        while out_open || err_open {
            let line = tokio::select! {
                line = stdout.next_line(), if out_open => match line {
                    Ok(Some(line)) if line == SECURE_ATTENTION_LINE => {
                        secure_attention();
                        continue;
                    }
                    Ok(Some(line)) => {
                        *ready = *ready || line.contains(READY_MARK);
                        line
                    }
                    _ => { out_open = false; continue; }
                },
                line = stderr.next_line(), if err_open => match line {
                    Ok(Some(line)) => stderr_event(&line),
                    _ => { err_open = false; continue; }
                },
            };
            // Keep draining after a disconnect. A host blocked on a full pipe
            // could not restore the display.
            connected = connected && send_line(client, &line).await.is_ok();
        }
    };
    tokio::pin!(output);
    let end = {
        let ended = async {
            tokio::select! {
                end = forward => end,
                value = stop => End::Stopped(value),
            }
        };
        tokio::select! {
            () = &mut output => return End::Host,
            end = ended => end,
        }
    };
    let _ = tokio::time::timeout(GRACE, output).await;
    end
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{duplex, split, AsyncReadExt, DuplexStream};

    struct Fixture {
        caller: DuplexStream,
        host_in: DuplexStream,
        host_out: DuplexStream,
        host_err: DuplexStream,
        stop: tokio::sync::oneshot::Sender<()>,
        attention: tokio::sync::mpsc::UnboundedReceiver<()>,
        relay: tokio::task::JoinHandle<()>,
    }

    fn start() -> Fixture {
        let (caller, service) = duplex(4096);
        let (stdin, host_in) = duplex(4096);
        let (stdout, host_out) = duplex(4096);
        let (stderr, host_err) = duplex(4096);
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let (requested, attention) = tokio::sync::mpsc::unbounded_channel();
        let relay = tokio::spawn(async move {
            let (reader, mut writer) = split(service);
            let mut requests = Requests::read(BufReader::new(reader));
            let host = HostStreams {
                stdin: Box::new(stdin),
                stdout: Box::new(stdout),
                stderr: Box::new(stderr),
            };
            let stop = async {
                let _ = stopped.await;
            };
            let (lines, mut start, mut ready) = (&mut requests.lines, None, false);
            run(
                lines,
                &mut writer,
                host,
                &mut start,
                &mut ready,
                stop,
                || requested.send(()).unwrap(),
            )
            .await;
        });
        Fixture {
            caller,
            host_in,
            host_out,
            host_err,
            stop,
            attention,
            relay,
        }
    }

    #[tokio::test]
    async fn only_the_host_can_ask_for_secure_attention_and_the_caller_never_sees_it() {
        let mut f = start();
        let line = format!("{SECURE_ATTENTION_LINE}\n");
        // From the caller it is ordinary input for the host.
        f.caller.write_all(line.as_bytes()).await.unwrap();
        let mut host_in = BufReader::new(f.host_in).lines();
        assert_eq!(
            host_in.next_line().await.unwrap().unwrap(),
            SECURE_ATTENTION_LINE
        );
        assert!(f.attention.try_recv().is_err());

        f.host_out.write_all(line.as_bytes()).await.unwrap();
        f.host_out.write_all(b"next\n").await.unwrap();
        let mut caller = BufReader::new(f.caller).lines();
        assert_eq!(caller.next_line().await.unwrap().unwrap(), "next");
        assert!(f.attention.try_recv().is_ok());
        assert!(f.attention.try_recv().is_err());
        drop((caller, f.host_out, f.host_err));
        f.relay.await.unwrap();
        drop(f.stop);
    }

    #[tokio::test]
    async fn lines_pass_through_and_close_waits_for_the_hosts_last_words() {
        let mut f = start();
        f.caller.write_all(b"{\"protocol\":2}\n").await.unwrap();
        let mut host_in = BufReader::new(f.host_in).lines();
        assert_eq!(
            host_in.next_line().await.unwrap().unwrap(),
            r#"{"protocol":2}"#
        );
        f.host_out
            .write_all(b"{\"type\":\"ready\"}\n")
            .await
            .unwrap();
        let (reader, mut writer) = split(f.caller);
        let mut caller = BufReader::new(reader).lines();
        assert_eq!(
            caller.next_line().await.unwrap().unwrap(),
            r#"{"type":"ready"}"#
        );
        f.host_err.write_all(b"warn \"x\"\n").await.unwrap();
        assert_eq!(
            caller.next_line().await.unwrap().unwrap(),
            r#"{"line":"warn \"x\"","type":"hostStderr"}"#
        );
        writer.write_all(b"close\n").await.unwrap();
        assert!(
            host_in.next_line().await.unwrap().is_none(),
            "stdin must close"
        );
        f.host_out.write_all(b"restored\n").await.unwrap();
        assert_eq!(caller.next_line().await.unwrap().unwrap(), "restored");
        drop((f.host_out, f.host_err));
        f.relay.await.unwrap();
        drop(f.stop);
    }

    #[tokio::test(start_paused = true)]
    async fn disconnect_and_revocation_close_the_host_within_the_grace_period() {
        for revoke in [false, true] {
            let mut f = start();
            let caller = if revoke {
                f.stop.send(()).unwrap();
                Some(f.caller)
            } else {
                drop(f.caller);
                None
            };
            let mut rest = Vec::new();
            f.host_in.read_to_end(&mut rest).await.unwrap();
            assert!(rest.is_empty());
            // This host never exits by itself.
            f.relay.await.unwrap();
            drop((caller, f.host_out, f.host_err));
        }
    }
}
