//! Keeps the desktop host in the session that is on the caller's screen.
//!
//! A login that Windows disconnected, for example because its Remote Desktop
//! connection was closed, has no screen. The physical screen then shows the
//! sign-in screen of another session. The caller sees that one, types the
//! password there, and Windows brings the login back. Every one of these steps
//! needs a host in a different session, because a host only reaches its own.
//!
//! Nothing here unlocks or reconnects a login. A session that belongs to another
//! account is never shown.

use std::time::Duration;

use tokio::io::AsyncWrite;
use tokio::sync::{mpsc, Notify};
use tokio::time::Instant;

use super::relay::{self, End, HostStreams};

/// Tells the caller that the host is being replaced. A new `ready` follows.
const MOVED_LINE: &str = r#"{"type":"hostMoved"}"#;
const IN_USE_LINE: &str = r#"{"type":"error","code":"remote_desktop_screen_in_use"}"#;

/// Short enough to end the picture before the desktop of another account that
/// signs in at the device appears.
const POLL: Duration = Duration::from_millis(100);
/// Windows ends the sign-in session, and the host in it, just before or just
/// after the login is back on the screen.
const SETTLE: Duration = Duration::from_secs(2);
/// A session that was just created may not be able to run a host yet.
const RETRY: Duration = Duration::from_millis(500);
/// Limit for a session change and for the first `ready` after one.
const CHANGE_LIMIT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Occupant {
    Nobody,
    Caller,
    Other,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Seat {
    pub id: u32,
    /// Shown on the physical screen or by a remote desktop client.
    pub active: bool,
    pub occupant: Occupant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    Session(u32),
    /// Windows is between two sessions.
    Changing,
    /// Another account is signed in at the physical screen.
    InUse,
    /// The caller's login has ended.
    Gone,
}

/// The session the caller may see now: the own login while it is on a screen,
/// else the physical screen as long as no other account uses it.
pub(super) fn choose(own: Option<Seat>, console: impl FnOnce() -> Option<Seat>) -> Target {
    let Some(own) = own.filter(|seat| seat.occupant == Occupant::Caller) else {
        return Target::Gone;
    };
    if own.active {
        return Target::Session(own.id);
    }
    match console() {
        Some(seat) if seat.id != own.id => match seat.occupant {
            Occupant::Nobody | Occupant::Caller => Target::Session(seat.id),
            Occupant::Other => Target::InUse,
        },
        _ => Target::Changing,
    }
}

/// What the supervisor needs from Windows.
pub(super) trait Desk {
    type Child;
    fn target(&self) -> Target;
    fn start(&self, session: u32) -> Result<(HostStreams, Self::Child), String>;
    /// Ends the host and everything it started. Returns its exit code.
    async fn finish(&self, child: Self::Child) -> Option<u32>;
    fn secure_attention(&self, session: u32);
}

enum Stop {
    Revoked,
    Moved(Target),
}

/// Resolves once the caller belongs into another session than `session`.
async fn moved(desk: &impl Desk, session: u32) -> Target {
    let mut changing = None;
    loop {
        tokio::time::sleep(POLL).await;
        match desk.target() {
            Target::Session(id) if id == session => changing = None,
            Target::Changing => {
                let since = *changing.get_or_insert_with(Instant::now);
                if since.elapsed() >= CHANGE_LIMIT {
                    return Target::Gone;
                }
            }
            target => return target,
        }
    }
}

/// The session a new caller starts in. Waits for a change that is under way.
pub(super) async fn first_session(desk: &impl Desk) -> Target {
    let deadline = Instant::now() + SETTLE;
    loop {
        match desk.target() {
            Target::Changing if Instant::now() < deadline => tokio::time::sleep(POLL).await,
            target => return target,
        }
    }
}

/// `None` when the caller left or its approval was withdrawn meanwhile.
async fn unless_ended<T>(
    requests: &mut mpsc::Receiver<String>,
    revoked: &Notify,
    wait: impl std::future::Future<Output = T>,
) -> Option<T> {
    let caller_left = async {
        while let Some(line) = requests.recv().await {
            if relay::is_close(&line) {
                break;
            }
        }
    };
    tokio::select! {
        biased;
        () = revoked.notified() => None,
        () = caller_left => None,
        value = wait => Some(value),
    }
}

/// Runs the caller's host until the session ends, in one Windows session after
/// the other. Returns the exit code of the last host.
pub(super) async fn run<W: AsyncWrite + Unpin, D: Desk>(
    desk: &D,
    mut session: u32,
    host: (HostStreams, D::Child),
    requests: &mut mpsc::Receiver<String>,
    client: &mut W,
    revoked: &Notify,
) -> Option<u32> {
    let mut start = None;
    let mut host = Some(host);
    let mut code = None;
    // Set from a session change until the host in the new session was ready.
    let mut change: Option<Instant> = None;
    loop {
        let mut ready = false;
        let end = if let Some((streams, child)) = host.take() {
            let stop = async {
                tokio::select! {
                    biased;
                    () = revoked.notified() => Stop::Revoked,
                    target = moved(desk, session) => Stop::Moved(target),
                }
            };
            let end = relay::run(
                requests,
                client,
                streams,
                &mut start,
                &mut ready,
                stop,
                || {
                    desk.secure_attention(session);
                },
            )
            .await;
            code = desk.finish(child).await;
            end
        } else {
            End::Host
        };
        if ready {
            change = None;
        }
        let target = match end {
            End::Caller | End::Stopped(Stop::Revoked) => return code,
            End::Stopped(Stop::Moved(target)) => target,
            End::Host => {
                let retrying = change.is_some_and(|since| since.elapsed() < CHANGE_LIMIT);
                let limit = if retrying { RETRY } else { SETTLE };
                let next = async { tokio::time::timeout(limit, moved(desk, session)).await };
                match unless_ended(requests, revoked, next).await {
                    None => return code,
                    Some(Ok(target)) => target,
                    Some(Err(_)) if retrying => Target::Session(session),
                    // The host failed by itself.
                    Some(Err(_)) => return code,
                }
            }
        };
        match target {
            Target::Session(id) => {
                if change.is_none() || id != session {
                    change = Some(Instant::now());
                }
                session = id;
            }
            Target::InUse => {
                let _ = relay::send_line(client, IN_USE_LINE).await;
                return code;
            }
            Target::Changing | Target::Gone => return code,
        }
        if relay::send_line(client, MOVED_LINE).await.is_err() {
            return code;
        }
        match desk.start(session) {
            Ok(started) => host = Some(started),
            Err(error) => {
                let _ = relay::send_line(client, &relay::stderr_event(&error)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use tokio::io::{duplex, split, AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};

    fn seat(id: u32, active: bool, occupant: Occupant) -> Option<Seat> {
        Some(Seat {
            id,
            active,
            occupant,
        })
    }

    #[test]
    fn the_own_login_wins_and_another_accounts_screen_is_never_shown() {
        use Occupant::*;
        let never = || -> Option<Seat> { panic!("the physical screen does not matter") };
        assert_eq!(choose(seat(2, true, Caller), never), Target::Session(2));
        assert_eq!(choose(None, never), Target::Gone);
        assert_eq!(choose(seat(2, true, Nobody), never), Target::Gone);
        assert_eq!(choose(seat(2, true, Other), never), Target::Gone);

        let away = || seat(2, false, Caller);
        for (console, expected) in [
            (seat(3, false, Nobody), Target::Session(3)),
            (seat(3, true, Nobody), Target::Session(3)),
            (seat(3, true, Caller), Target::Session(3)),
            (seat(3, true, Other), Target::InUse),
            (seat(3, false, Other), Target::InUse),
            (seat(2, false, Caller), Target::Changing),
            (None, Target::Changing),
        ] {
            assert_eq!(choose(away(), || console), expected);
        }
    }

    struct HostEnd {
        session: u32,
        input: BufReader<DuplexStream>,
        output: DuplexStream,
        _errors: DuplexStream,
    }

    impl HostEnd {
        async fn read(&mut self) -> Option<String> {
            let mut line = String::new();
            let count = self.input.read_line(&mut line).await.unwrap();
            (count > 0).then(|| line.trim_end().to_owned())
        }

        async fn say(&mut self, line: &str) {
            let line = format!("{line}\n");
            self.output.write_all(line.as_bytes()).await.unwrap();
        }
    }

    struct FakeDesk {
        target: Mutex<Target>,
        failures: Mutex<u32>,
        hosts: mpsc::UnboundedSender<HostEnd>,
        attention: mpsc::UnboundedSender<u32>,
    }

    impl Desk for FakeDesk {
        type Child = ();
        fn target(&self) -> Target {
            *self.target.lock().unwrap()
        }
        fn start(&self, session: u32) -> Result<(HostStreams, ()), String> {
            let mut failures = self.failures.lock().unwrap();
            if *failures > 0 {
                *failures -= 1;
                return Err("not yet".into());
            }
            let (stdin, input) = duplex(4096);
            let (stdout, output) = duplex(4096);
            let (stderr, errors) = duplex(4096);
            let _ = self.hosts.send(HostEnd {
                session,
                input: BufReader::new(input),
                output,
                _errors: errors,
            });
            let streams = HostStreams {
                stdin: Box::new(stdin),
                stdout: Box::new(stdout),
                stderr: Box::new(stderr),
            };
            Ok((streams, ()))
        }
        async fn finish(&self, (): ()) -> Option<u32> {
            Some(0)
        }
        fn secure_attention(&self, session: u32) {
            let _ = self.attention.send(session);
        }
    }

    struct Fixture {
        desk: std::sync::Arc<FakeDesk>,
        revoked: std::sync::Arc<Notify>,
        hosts: mpsc::UnboundedReceiver<HostEnd>,
        attention: mpsc::UnboundedReceiver<u32>,
        caller: BufReader<tokio::io::ReadHalf<DuplexStream>>,
        input: tokio::io::WriteHalf<DuplexStream>,
        ended: tokio::task::JoinHandle<()>,
    }

    impl Fixture {
        fn start(session: u32) -> Self {
            let (host_sender, hosts) = mpsc::unbounded_channel();
            let (attention_sender, attention) = mpsc::unbounded_channel();
            let desk = std::sync::Arc::new(FakeDesk {
                target: Mutex::new(Target::Session(session)),
                failures: Mutex::new(0),
                hosts: host_sender,
                attention: attention_sender,
            });
            let revoked = std::sync::Arc::new(Notify::new());
            let (caller, service) = duplex(4096);
            let first = desk.start(session).unwrap();
            let (task_desk, task_revoked) = (desk.clone(), revoked.clone());
            let ended = tokio::spawn(async move {
                let (reader, mut writer) = split(service);
                let mut requests = relay::Requests::read(BufReader::new(reader));
                run(
                    &*task_desk,
                    session,
                    first,
                    &mut requests.lines,
                    &mut writer,
                    &task_revoked,
                )
                .await;
            });
            let (caller, input) = split(caller);
            Self {
                desk,
                revoked,
                hosts,
                attention,
                caller: BufReader::new(caller),
                input,
                ended,
            }
        }

        fn show(&self, target: Target) {
            *self.desk.target.lock().unwrap() = target;
        }

        async fn send(&mut self, line: &str) {
            let line = format!("{line}\n");
            self.input.write_all(line.as_bytes()).await.unwrap();
        }

        async fn hear(&mut self) -> Option<String> {
            let mut line = String::new();
            let count = self.caller.read_line(&mut line).await.unwrap();
            (count > 0).then(|| line.trim_end().to_owned())
        }
    }

    const START: &str = r#"{"protocol":2,"token":"x"}"#;

    fn ready(port: u16) -> String {
        format!(r#"{{"type":"ready","port":{port}}}"#)
    }

    /// Sign-in screen in session 3, then the login of session 2 comes back.
    #[tokio::test(start_paused = true)]
    async fn signing_in_continues_the_same_session_in_the_callers_login() {
        // Windows may end the sign-in session before or after the login is back.
        for host_ends_first in [false, true] {
            let mut f = Fixture::start(3);
            f.send(START).await;
            let mut sign_in = f.hosts.recv().await.unwrap();
            assert_eq!(
                (sign_in.session, sign_in.read().await.unwrap()),
                (3, START.into())
            );
            sign_in.say(&ready(1)).await;
            assert_eq!(f.hear().await.unwrap(), ready(1));
            sign_in.say(relay::SECURE_ATTENTION_LINE).await;
            assert_eq!(f.attention.recv().await, Some(3));

            if host_ends_first {
                drop(sign_in);
                tokio::time::sleep(Duration::from_millis(700)).await;
                f.show(Target::Changing);
                tokio::time::sleep(Duration::from_millis(300)).await;
                f.show(Target::Session(2));
            } else {
                f.show(Target::Session(2));
                assert!(sign_in.read().await.is_none(), "the old host must end");
                drop(sign_in);
            }
            assert_eq!(f.hear().await.unwrap(), MOVED_LINE);
            let mut login = f.hosts.recv().await.unwrap();
            assert_eq!(
                (login.session, login.read().await.unwrap()),
                (2, START.into())
            );
            login.say(&ready(2)).await;
            assert_eq!(f.hear().await.unwrap(), ready(2));
            login.say(relay::SECURE_ATTENTION_LINE).await;
            assert_eq!(f.attention.recv().await, Some(2));

            f.send(relay::CLOSE_LINE).await;
            assert!(login.read().await.is_none());
            drop(login);
            f.ended.await.unwrap();
        }
    }

    #[tokio::test(start_paused = true)]
    async fn another_account_or_the_end_of_the_login_ends_the_session() {
        for (target, last) in [(Target::InUse, Some(IN_USE_LINE)), (Target::Gone, None)] {
            let mut f = Fixture::start(3);
            f.send(START).await;
            let mut host = f.hosts.recv().await.unwrap();
            host.read().await.unwrap();
            let before = Instant::now();
            f.show(target);
            assert!(host.read().await.is_none());
            assert!(before.elapsed() <= POLL * 2);
            drop(host);
            assert_eq!(f.hear().await.as_deref(), last);
            f.ended.await.unwrap();
            assert!(f.hosts.try_recv().is_err());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_session_gets_time_to_run_a_host_but_a_failing_host_does_not_loop() {
        let mut f = Fixture::start(2);
        f.send(START).await;
        let mut host = f.hosts.recv().await.unwrap();
        host.read().await.unwrap();
        host.say(&ready(1)).await;
        f.hear().await.unwrap();

        *f.desk.failures.lock().unwrap() = 1;
        f.show(Target::Session(3));
        assert!(host.read().await.is_none());
        drop(host);
        // Refused once, then a host that dies before it is ready, then a good one.
        drop(f.hosts.recv().await.unwrap());
        let mut host = f.hosts.recv().await.unwrap();
        assert_eq!(
            (host.session, host.read().await.unwrap()),
            (3, START.into())
        );
        host.say(&ready(2)).await;
        while f.hear().await.unwrap() != ready(2) {}
        // It ends by itself while the session stays.
        drop(host);
        f.ended.await.unwrap();
        assert!(f.hosts.try_recv().is_err());

        // A session that never runs a host is given up as well.
        let mut f = Fixture::start(2);
        f.send(START).await;
        f.hosts.recv().await.unwrap().read().await.unwrap();
        *f.desk.failures.lock().unwrap() = u32::MAX;
        f.show(Target::Session(3));
        let begin = Instant::now();
        while f.hear().await.is_some() {}
        f.ended.await.unwrap();
        assert!(begin.elapsed() < CHANGE_LIMIT + SETTLE * 3);
    }

    #[tokio::test(start_paused = true)]
    async fn leaving_or_revoking_between_two_hosts_starts_no_other() {
        for revoke in [false, true] {
            let mut f = Fixture::start(3);
            f.send(START).await;
            let mut host = f.hosts.recv().await.unwrap();
            host.read().await.unwrap();
            drop(host);
            tokio::time::sleep(Duration::from_millis(300)).await;
            if revoke {
                f.revoked.notify_one();
            } else {
                f.send(relay::CLOSE_LINE).await;
            }
            f.ended.await.unwrap();
            assert!(f.hosts.try_recv().is_err());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_caller_waits_for_a_change_that_is_under_way() {
        let f = Fixture::start(3);
        f.show(Target::Changing);
        let desk = f.desk.clone();
        let waiting = tokio::spawn(async move { first_session(&*desk).await });
        tokio::time::sleep(Duration::from_millis(500)).await;
        f.show(Target::Session(4));
        assert_eq!(waiting.await.unwrap(), Target::Session(4));
        f.show(Target::Changing);
        assert_eq!(first_session(&*f.desk).await, Target::Changing);
        f.ended.abort();
    }
}
