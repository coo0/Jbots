//! The account-driven Link lifecycle every host embeds (desktop backend,
//! CLI host): join the account's network after sign-in, keep the join token
//! fresh, restart a node that stopped, leave on sign-out or shutdown, and
//! hand the host inbound OBP streams and outbound streams to devices.
//!
//! Credentials are cached per account (0600) so a restart works while the
//! issuer is unreachable; they are never logged or shown.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch, Notify};

use crate::config::DeviceNodeConfig;
use crate::credentials::{MeshCredentials, DEFAULT_MESH_API_URL};
use crate::issuer::{issue_credentials, FetchError, Issuance, Issuer};
use crate::node::LinkNode;
use crate::status::{MeshState, MeshStatus, NodeRole};
use crate::stream::LinkStream;
use crate::udp::LinkUdpSocket;
use crate::{MESH_OBP_PORT_FIRST, MESH_OBP_PORT_LAST};

const CREDENTIALS_FILE: &str = "credentials.json";
// Older builds do not understand fixed certificates; never give them NAS tickets.
const NAS_CREDENTIALS_FILE: &str = "nas-credentials.json";

fn credentials_file(issuer: &Issuer) -> &'static str {
    match issuer {
        Issuer::Nas(_) => NAS_CREDENTIALS_FILE,
        Issuer::Configured(_) => CREDENTIALS_FILE,
    }
}

fn rejection_file(issuer: &Issuer) -> &'static str {
    match issuer {
        Issuer::Nas(_) => "nas-credentials.rejected",
        Issuer::Configured(_) => "credentials.rejected",
    }
}

/// Physical TCP and UDP listeners for desktop, CLI and mobile. Leave the
/// standalone EasyTier client's default port (11010) available in either
/// startup order. Peers discover the selected port through the relay.
pub const DEFAULT_LISTENER_PORT: u16 = 19731;
/// Refresh the join token when less than this much validity remains.
const TOKEN_REFRESH_MARGIN_SECS: i64 = 10 * 60;
/// Inbound OBP streams waiting for the host.
const ACCEPT_QUEUE: usize = 64;
const MIN_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(60);

/// A boxed future (object-safe session callbacks).
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The signed-in account, as Link needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountIdentity {
    /// The verified account id (the relay `user_id`).
    pub user_id: String,
    /// This device's account device id (its Link hostname).
    pub device_id: String,
}

/// The host's account session.
pub trait AccountSession: Send + Sync + 'static {
    /// An embedded controller may own its pin instead of using the desktop profile.
    fn pinned_nas(&self) -> Option<openbitfun_services_core::tls_provider::NasEndpoint> {
        None
    }
    /// Secure-store-only hosts must not persist a second, plaintext ticket cache.
    fn allow_file_cache(&self) -> bool {
        true
    }
    /// The signed-in account; `None` while signed out.
    fn identity(&self) -> BoxFuture<'_, Option<AccountIdentity>>;
    /// A current OpenBitFun identity access token (`None`: signed out).
    fn access_token(&self) -> BoxFuture<'_, Result<Option<String>, String>>;

    /// Retire host resources that can outlive the transport. Only an explicit
    /// identity rejection reaches this hook, never an offline retry.
    fn credentials_rejected<'a>(&'a self, _account: &'a AccountIdentity) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }
}

/// How a host runs Link.
#[derive(Debug, Clone)]
pub struct LinkOptions {
    /// Private directory for the credential cache (`<data>/mesh`).
    pub data_dir: PathBuf,
    /// Configured issuer base URL. A bound JBots NAS overrides it at runtime.
    pub issuer_url: String,
    pub client_version: String,
    /// Preferred direct-connection port (TCP+UDP, IPv4 and IPv6); `None`
    /// runs without listeners.
    pub preferred_listener_port: Option<u16>,
    /// Relay only (`OPENBITFUN_MESH_DISABLE_P2P=1`); diagnostics.
    pub disable_p2p: bool,
    /// `Device` for hosts that serve OBP (desktop backend, CLI host);
    /// `Controller` for ends that only open streams to devices (the phone
    /// app). A controller runs no OBP listener, admits no inbound streams,
    /// forwards no other device's data, and is listed by devices as a
    /// controller.
    pub role: NodeRole,
    /// The name advertised to the account's other members (the phone app's
    /// device name); desktops prefer the account directory's name.
    pub display_name: Option<String>,
    /// HTTPS roots for the account issuer: the platform verifier, or the
    /// bundled Mozilla roots where the platform verifier needs setup this
    /// host does not do (Android without its Java-side initialisation).
    pub tls_roots: crate::issuer::TlsRoots,
    /// How often the account is re-checked without a wake.
    pub account_poll: Duration,
    /// How often node status is rebuilt.
    pub status_interval: Duration,
}

impl LinkOptions {
    /// Defaults plus the environment knobs every host honours.
    pub fn from_environment(data_dir: PathBuf, client_version: &str) -> Self {
        Self {
            data_dir,
            issuer_url: if option_env!("JBOTS_SERVICES") == Some("1") {
                configured_jbots_issuer().to_owned()
            } else {
                std::env::var("OPENBITFUN_MESH_API_URL")
                    .ok()
                    .map(|value| value.trim().trim_end_matches('/').to_string())
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| DEFAULT_MESH_API_URL.to_string())
            },
            client_version: client_version.to_string(),
            preferred_listener_port: Some(DEFAULT_LISTENER_PORT),
            disable_p2p: std::env::var("OPENBITFUN_MESH_DISABLE_P2P")
                .is_ok_and(|value| value == "1"),
            role: NodeRole::Device,
            display_name: None,
            tls_roots: crate::issuer::TlsRoots::default(),
            account_poll: Duration::from_secs(15),
            status_interval: Duration::from_secs(10),
        }
    }
}

fn configured_jbots_issuer() -> &'static str {
    let relay = option_env!("JBOTS_RELAY_URL").unwrap_or_default().trim();
    if [
        option_env!("JBOTS_DIRECTORY_URL"),
        option_env!("JBOTS_ACCOUNT_URL"),
    ]
    .iter()
    .any(|value| value.unwrap_or_default().trim().is_empty())
    {
        return "";
    }
    relay.trim_end_matches('/')
}

/// The runtime opt-out wins. A JBots supervisor may start without an issuer
/// so a NAS configured after startup can enable Link without a host restart.
pub fn disabled_by_environment() -> bool {
    std::env::var("OPENBITFUN_MESH")
        .map(|value| value.eq_ignore_ascii_case("off") || value == "0")
        .unwrap_or(false)
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedCredentials {
    user_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    device_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    issuer_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    issuer_pin: Option<String>,
    credentials: MeshCredentials,
}

fn same_network(a: &MeshCredentials, b: &MeshCredentials) -> bool {
    a.network_name == b.network_name && a.network_secret == b.network_secret && a.peers == b.peers
}

fn is_signed_out_error(error: &str) -> bool {
    let lower = error.trim().to_ascii_lowercase();
    lower.starts_with("signed_out:")
        || lower.starts_with("mesh_signed_out:")
        || lower.contains("refresh token is invalid or expired")
        || lower.contains("sign-in expired")
}

fn classify_session_token_error(error: String) -> FetchError {
    if is_signed_out_error(&error) {
        FetchError::Refused(error)
    } else {
        FetchError::Transient(error)
    }
}

struct Running {
    issuer: Issuer,
    pinned_tls: Option<Arc<rustls::ClientConfig>>,
    account: AccountIdentity,
    node: Arc<LinkNode>,
    credentials: MeshCredentials,
    verifying_cache: bool,
    needs_rejoin: bool,
    auth_refused: Option<String>,
    relay_only: bool,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

/// Link in this process.
pub struct Link {
    options: LinkOptions,
    session: Arc<dyn AccountSession>,
    status: watch::Sender<MeshStatus>,
    running: tokio::sync::Mutex<Option<Running>>,
    node: Mutex<Option<Arc<LinkNode>>>,
    wake: Notify,
    cache_rejected: AtomicBool,
    nas_cache_rejected: AtomicBool,
    controller_relay_fallback: AtomicBool,
    stopping: watch::Sender<bool>,
    restarts: Mutex<u32>,
    inbound_sender: mpsc::Sender<LinkStream>,
    inbound: tokio::sync::Mutex<mpsc::Receiver<LinkStream>>,
    supervisor: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn now_secs() -> i64 {
    (crate::now_ms() / 1000) as i64
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    use std::io::Write;
    let mut file = options.open(path)?;
    file.write_all(bytes)
}

/// `preferred` when both its TCP and UDP sockets are free on all IPv4
/// interfaces, otherwise an ephemeral port free for both.
pub fn free_listener_port(preferred: u16) -> std::io::Result<u16> {
    let free = |port: u16| {
        let tcp = std::net::TcpListener::bind((std::net::Ipv4Addr::UNSPECIFIED, port)).ok()?;
        let port = tcp.local_addr().ok()?.port();
        std::net::UdpSocket::bind((std::net::Ipv4Addr::UNSPECIFIED, port)).ok()?;
        Some(port)
    };
    if let Some(port) = free(preferred) {
        return Ok(port);
    }
    for _ in 0..16 {
        if let Some(port) = free(0).filter(|port| *port != 11010) {
            return Ok(port);
        }
    }
    Err(std::io::Error::other("no free Link listener port"))
}

impl Link {
    /// Starts supervising Link for the host's account session.
    pub fn start(options: LinkOptions, session: Arc<dyn AccountSession>) -> Arc<Self> {
        let (inbound_sender, inbound) = mpsc::channel(ACCEPT_QUEUE);
        let mut initial = MeshStatus::new(MeshState::SignedOut, None);
        initial.role = options.role;
        let link = Arc::new(Self {
            options,
            session,
            status: watch::channel(initial).0,
            running: tokio::sync::Mutex::new(None),
            node: Mutex::new(None),
            wake: Notify::new(),
            cache_rejected: AtomicBool::new(false),
            nas_cache_rejected: AtomicBool::new(false),
            controller_relay_fallback: AtomicBool::new(false),
            stopping: watch::channel(false).0,
            restarts: Mutex::new(0),
            inbound_sender,
            inbound: tokio::sync::Mutex::new(inbound),
            supervisor: Mutex::new(None),
        });
        let supervisor = tokio::spawn(Arc::clone(&link).run());
        *lock(&link.supervisor) = Some(supervisor);
        link
    }

    /// The current status.
    pub fn status(&self) -> MeshStatus {
        self.status.borrow().clone()
    }

    /// Notified whenever the status changes (including latency updates).
    pub fn subscribe(&self) -> watch::Receiver<MeshStatus> {
        self.status.subscribe()
    }

    /// Re-checks the account now (sign-in or sign-out just happened).
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    /// Rejoins a controller in relay-only mode for this Link instance when
    /// its device traffic is unreachable after direct-path recovery.
    pub fn request_controller_relay_fallback(&self) -> bool {
        if !self.options.role.is_controller()
            || self.options.disable_p2p
            || self.controller_relay_fallback.swap(true, Ordering::AcqRel)
        {
            return false;
        }
        self.wake();
        true
    }

    fn relay_only(&self) -> bool {
        self.options.disable_p2p || self.controller_relay_fallback.load(Ordering::Acquire)
    }

    /// The running node, while signed in.
    pub fn node(&self) -> Option<Arc<LinkNode>> {
        lock(&self.node).clone()
    }

    /// The account the running node belongs to.
    pub async fn account(&self) -> Option<AccountIdentity> {
        self.running
            .lock()
            .await
            .as_ref()
            .map(|running| running.account.clone())
    }

    /// Rebuilds the status now.
    pub async fn refresh(&self) -> MeshStatus {
        if let Some(node) = self.node() {
            let status = node.refresh_status().await;
            self.publish_node_status(status);
        }
        self.status()
    }

    fn publish_node_status(&self, mut status: MeshStatus) {
        status.restarts = *lock(&self.restarts);
        self.status.send_replace(status);
    }

    fn set_state(&self, state: MeshState, reason: Option<String>) {
        let device_id = self.status.borrow().device_id.clone();
        let mut status = MeshStatus::new(state, reason);
        status.device_id = device_id;
        status.role = self.options.role;
        status.restarts = *lock(&self.restarts);
        self.status.send_replace(status);
    }

    /// Why no stream can be opened now.
    fn unavailable(&self) -> String {
        let status = self.status();
        match status.state {
            MeshState::SignedOut => {
                "mesh_signed_out: sign in to reach your other devices".to_string()
            }
            state => format!(
                "mesh_unavailable: the device network is not running ({state:?}){}",
                status
                    .reason
                    .map(|reason| format!("; {reason}"))
                    .unwrap_or_default()
            ),
        }
    }

    /// Opens a virtual TCP stream to `port` on the account device
    /// `device_id`.
    pub async fn connect(
        &self,
        device_id: &str,
        port: u16,
        timeout: Duration,
    ) -> Result<LinkStream, String> {
        let node = self.node().ok_or_else(|| self.unavailable())?;
        node.connect(device_id, port, timeout).await
    }

    /// Binds a virtual UDP socket on this device's EasyTier virtual IP.
    ///
    /// Pass `port == 0` for an ephemeral port.
    pub async fn bind_udp(&self, port: u16, timeout: Duration) -> Result<LinkUdpSocket, String> {
        let node = self.node().ok_or_else(|| self.unavailable())?;
        node.bind_udp(port, timeout).await
    }

    /// Binds a virtual UDP socket on the first free port in `[first, last]` (inclusive).
    pub async fn bind_udp_in_range(
        &self,
        first: u16,
        last: u16,
        timeout: Duration,
    ) -> Result<LinkUdpSocket, String> {
        let node = self.node().ok_or_else(|| self.unavailable())?;
        node.bind_udp_in_range(first, last, timeout).await
    }

    /// Binds a virtual TCP listener on exact `port` of this device's EasyTier virtual IP.
    pub async fn bind_tcp(
        &self,
        port: u16,
        timeout: Duration,
    ) -> Result<crate::LinkListener, String> {
        let node = self.node().ok_or_else(|| self.unavailable())?;
        node.wait_for_address(timeout).await?;
        node.bind(port, timeout).await
    }

    /// Returns this node's current EasyTier virtual IPv4 address.
    pub async fn virtual_ip(&self) -> Option<std::net::Ipv4Addr> {
        let node = self.node()?;
        node.virtual_ip().await
    }

    /// Returns the EasyTier virtual IPv4 address of `device_id`, if reachable.
    pub async fn peer_virtual_ip(&self, device_id: &str) -> Option<std::net::Ipv4Addr> {
        let node = self.node()?;
        node.peer_virtual_ip(device_id).await
    }

    /// Returns the current route snapshot for `device_id` (`direct_lan`, `direct_ipv4`,
    /// `relayed_peer`, `relayed_server`, latency).
    pub fn peer_route(&self, device_id: &str) -> Option<crate::MeshRoute> {
        let node = self.node()?;
        node.peer_route(device_id)
    }

    /// The next inbound stream on this device's OBP listener (labelled with
    /// the peer device when the route table names it). `None` after
    /// [`Link::shutdown`]. A controller has no listener: this only returns
    /// `None` at shutdown.
    pub async fn accept(&self) -> Option<LinkStream> {
        let mut inbound = self.inbound.lock().await;
        tokio::select! {
            stream = inbound.recv() => stream,
            _ = async {
                let mut stopping = self.stopping.subscribe();
                while !*stopping.borrow_and_update() {
                    if stopping.changed().await.is_err() {
                        break;
                    }
                }
            } => None,
        }
    }

    /// Leaves the network and stops supervising (host shutdown).
    pub async fn shutdown(&self) {
        self.stopping.send_replace(true);
        self.wake.notify_one();
        let supervisor = lock(&self.supervisor).take();
        if let Some(supervisor) = supervisor {
            let _ = tokio::time::timeout(Duration::from_secs(8), supervisor).await;
        }
        self.stop_running(MeshState::Stopped).await;
    }

    async fn run(self: Arc<Self>) {
        let mut stopping = self.stopping.subscribe();
        let mut retry_backoff = MIN_BACKOFF;
        loop {
            if *stopping.borrow() {
                break;
            }
            self.reconcile().await;
            let wait = {
                let status = self.status.borrow();
                match status.state {
                    MeshState::Failed
                        if status.reason.as_deref().is_some_and(is_signed_out_error) =>
                    {
                        retry_backoff = MIN_BACKOFF;
                        self.options.account_poll
                    }
                    MeshState::Failed => {
                        let wait = retry_backoff.min(self.options.account_poll);
                        retry_backoff = (retry_backoff * 2).min(self.options.account_poll);
                        wait
                    }
                    MeshState::Restarting | MeshState::Starting => {
                        retry_backoff = MIN_BACKOFF;
                        Duration::ZERO
                    }
                    _ => {
                        retry_backoff = MIN_BACKOFF;
                        self.options.account_poll
                    }
                }
            };
            if wait.is_zero() {
                continue;
            }
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = self.wake.notified() => {
                    retry_backoff = MIN_BACKOFF;
                }
                _ = stopping.changed() => {}
            }
        }
        self.stop_running(MeshState::Stopped).await;
    }

    fn current_issuer(&self) -> Issuer {
        self.session
            .pinned_nas()
            .map(Issuer::Nas)
            .unwrap_or_else(|| Issuer::current(&self.options.issuer_url))
    }

    async fn reconcile(self: &Arc<Self>) {
        let issuer = self.current_issuer();
        if option_env!("JBOTS_SERVICES") == Some("1") && issuer.base().is_empty() {
            let reason = Some("No Link issuer is configured".into());
            if self.node().is_some() {
                self.stop_running_with_reason(MeshState::Unsupported, reason)
                    .await;
            } else {
                self.set_state(MeshState::Unsupported, reason);
            }
            return;
        }
        let current = self.running.lock().await.as_ref().map(|running| {
            (
                (running.account.clone(), running.issuer == issuer),
                running.auth_refused.clone(),
            )
        });
        // A cached startup may have already failed verification. Shut it down
        // before the host attempts another (possibly offline) directory read.
        if let Some((_, Some(reason))) = current {
            self.stop_running_with_reason(MeshState::Failed, Some(reason))
                .await;
            return;
        }
        let current = current.map(|(account, _)| account);
        let account = self.session.identity().await;
        if self.current_issuer() != issuer {
            self.wake();
            return;
        }
        match (account, current) {
            (None, None) => self.set_state(MeshState::SignedOut, None),
            (None, Some(_)) => self.stop_running(MeshState::SignedOut).await,
            (Some(account), Some((current, true))) if account == current => {
                self.maintain().await;
            }
            (Some(account), current) => {
                if current.is_some() {
                    self.stop_running(MeshState::Starting).await;
                }
                self.set_state(MeshState::Starting, None);
                match self.start_account(account, issuer).await {
                    Ok((mut running, verify_in_background)) => {
                        log::info!("Link started for the signed-in account");
                        let verify_args = verify_in_background.then(|| {
                            (
                                running.account.clone(),
                                Arc::clone(&running.node),
                                running.credentials.clone(),
                                running.issuer.clone(),
                                running.pinned_tls.clone(),
                            )
                        });
                        *lock(&self.node) = Some(Arc::clone(&running.node));
                        let mut guard = self.running.lock().await;
                        if let Some((
                            verify_account,
                            verify_node,
                            verify_credentials,
                            verify_issuer,
                            verify_tls,
                        )) = verify_args
                        {
                            let link = Arc::clone(self);
                            running.tasks.push(tokio::spawn(async move {
                                link.verify_cached_credentials(
                                    verify_account,
                                    verify_node,
                                    verify_credentials,
                                    verify_issuer,
                                    verify_tls,
                                )
                                .await;
                            }));
                        }
                        *guard = Some(running);
                        drop(guard);
                        self.refresh().await;
                    }
                    Err((state, reason)) => {
                        log::warn!("Link not started: {}", reason);
                        self.set_state(state, Some(reason));
                    }
                }
            }
        }
    }

    /// Keeps a running node's token fresh and replaces a node that stopped.
    async fn maintain(self: &Arc<Self>) {
        let (
            account,
            node,
            credentials,
            issuer,
            tls,
            verifying_cache,
            needs_rejoin,
            auth_refused,
            relay_only,
        ) = {
            let running = self.running.lock().await;
            let Some(running) = running.as_ref() else {
                return;
            };
            (
                running.account.clone(),
                Arc::clone(&running.node),
                running.credentials.clone(),
                running.issuer.clone(),
                running.pinned_tls.clone(),
                running.verifying_cache,
                running.needs_rejoin,
                running.auth_refused.clone(),
                running.relay_only,
            )
        };
        if let Some(reason) = auth_refused {
            log::warn!("Stopping Link after authentication refusal: {}", reason);
            self.stop_running_with_reason(MeshState::Failed, Some(reason))
                .await;
            return;
        }
        if self.relay_only() != relay_only {
            log::warn!("Rejoining Link in relay-only mode after controller reachability failure");
            self.stop_running(MeshState::Restarting).await;
            return;
        }
        if needs_rejoin {
            log::warn!("The account network changed; rejoining");
            self.stop_running(MeshState::Starting).await;
            self.wake.notify_one();
            return;
        }
        if node.has_stopped() {
            log::warn!("Link node stopped unexpectedly; restarting");
            *lock(&self.restarts) += 1;
            self.stop_running(MeshState::Restarting).await;
            let backoff = MIN_BACKOFF
                .saturating_mul(1 << (*lock(&self.restarts)).min(6))
                .min(MAX_BACKOFF);
            tokio::time::sleep(backoff).await;
            return;
        }
        let needs_token = credentials
            .usable_join_token(now_secs(), TOKEN_REFRESH_MARGIN_SECS)
            .is_none();
        // The initial verifier already refreshes an expired fallback token.
        // Do not race a later renewal against its pending auth decision.
        if !needs_token || verifying_cache {
            return;
        }
        let result = self.fetch(&account, &issuer, tls.as_deref()).await;
        if let Ok(fresh) = &result {
            self.save_credentials(&account, &issuer, fresh);
        }
        match result {
            Ok(fresh) if same_network(&fresh, &credentials) => {
                node.refresh_join_token(&fresh);
                if let Some(running) = self.running.lock().await.as_mut() {
                    running.credentials = fresh;
                }
                log::debug!("Link join token refreshed");
            }
            Ok(_) => {
                log::warn!("The account network changed; rejoining");
                self.stop_running(MeshState::Starting).await;
                self.wake.notify_one();
            }
            Err(FetchError::Refused(error)) if is_signed_out_error(&error) => {
                log::warn!("Link join token refresh refused: {}", error);
                self.reject_cache(&account, &issuer);
                self.stop_running_with_reason(MeshState::Failed, Some(error))
                    .await;
            }
            Err(error) => log::warn!("Link join token refresh failed: {}", error),
        }
    }

    // Match the two on-disk slots even if writing a rejection marker fails.
    fn rejection_flag(&self, issuer: &Issuer) -> &AtomicBool {
        match issuer {
            Issuer::Nas(_) => &self.nas_cache_rejected,
            Issuer::Configured(_) => &self.cache_rejected,
        }
    }

    fn load_cached(&self, account: &AccountIdentity, issuer: &Issuer) -> Option<CachedCredentials> {
        if !self.session.allow_file_cache() {
            return None;
        }
        if self.rejection_flag(issuer).load(Ordering::Acquire)
            || self
                .options
                .data_dir
                .join(rejection_file(issuer))
                .try_exists()
                .unwrap_or(true)
        {
            return None;
        }
        std::fs::read(self.options.data_dir.join(credentials_file(issuer)))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<CachedCredentials>(&bytes).ok())
            .filter(|cached| cached.user_id == account.user_id)
            .filter(|cached| {
                cached
                    .issuer_url
                    .as_deref()
                    .is_none_or(|url| url == issuer.base())
            })
            .filter(|cached| {
                cached
                    .device_id
                    .as_deref()
                    .is_none_or(|device_id| device_id == account.device_id)
            })
            .filter(|cached| cached.issuer_pin == issuer.cache_pin())
            .filter(|cached| {
                option_env!("JBOTS_SERVICES") != Some("1") || cached.issuer_url.is_some()
            })
            .filter(|cached| {
                !matches!(issuer, Issuer::Nas(_))
                    || (cached.issuer_url.is_some() && cached.device_id.is_some())
            })
            .filter(|cached| issuer.check_peers(&cached.credentials.peers).is_ok())
            .filter(|cached| cached.credentials.validate().is_ok())
    }

    /// A matching rejected cache must not fast-start again on the next poll
    /// or supply offline fallback after a process restart. Keep the original
    /// record intact until the issuer supplies an authenticated replacement.
    fn reject_cache(&self, account: &AccountIdentity, issuer: &Issuer) {
        if self.load_cached(account, issuer).is_none() {
            return;
        }
        self.rejection_flag(issuer).store(true, Ordering::Release);
        if write_private(&self.options.data_dir.join(rejection_file(issuer)), b"").is_err() {
            log::warn!("Could not persist the Link cache rejection");
        }
    }

    fn fresh_cached_credentials(
        &self,
        account: &AccountIdentity,
        issuer: &Issuer,
    ) -> Option<MeshCredentials> {
        let cached = self.load_cached(account, issuer)?;
        if cached.device_id.as_deref() != Some(account.device_id.as_str()) {
            return None;
        }
        if cached.issuer_url.as_deref() != Some(issuer.base()) {
            return None;
        }
        cached
            .credentials
            .usable_join_token(now_secs(), TOKEN_REFRESH_MARGIN_SECS)?;
        Some(cached.credentials)
    }

    async fn verify_cached_credentials(
        &self,
        account: AccountIdentity,
        node: Arc<LinkNode>,
        cached: MeshCredentials,
        issuer: Issuer,
        tls: Option<Arc<rustls::ClientConfig>>,
    ) {
        let result = self.fetch(&account, &issuer, tls.as_deref()).await;
        let mut guard = self.running.lock().await;
        let Some(running) = guard.as_mut() else {
            return;
        };
        if running.account != account || !Arc::ptr_eq(&running.node, &node) {
            return;
        }
        running.verifying_cache = false;
        // A late verification for an old node must not update or invalidate
        // the replacement account's cache.
        match result {
            Ok(fresh) => {
                self.save_credentials(&account, &issuer, &fresh);
                if same_network(&fresh, &cached) {
                    node.refresh_join_token(&fresh);
                    running.credentials = fresh;
                    log::debug!("Verified cached Link credentials in background");
                } else {
                    running.needs_rejoin = true;
                    self.wake.notify_one();
                }
            }
            Err(FetchError::Refused(error)) if is_signed_out_error(&error) => {
                self.reject_cache(&account, &issuer);
                running.auth_refused = Some(error);
                self.wake.notify_one();
            }
            Err(error) => log::debug!(
                "Background Link credential verification deferred: {}",
                error
            ),
        }
    }

    async fn access_token(&self) -> Result<String, FetchError> {
        self.session
            .access_token()
            .await
            .map_err(classify_session_token_error)?
            .filter(|token| !token.trim().is_empty())
            .ok_or_else(|| {
                FetchError::Refused(
                    "mesh_signed_out: sign in to OpenBitFun to join your devices".into(),
                )
            })
    }

    async fn fetch(
        &self,
        account: &AccountIdentity,
        issuer: &Issuer,
        tls: Option<&rustls::ClientConfig>,
    ) -> Result<MeshCredentials, FetchError> {
        let check_issuer = || {
            if *issuer == self.current_issuer() {
                Ok(())
            } else {
                Err(FetchError::Refused(
                    "The Link issuer changed; retrying".into(),
                ))
            }
        };
        let token = self.access_token().await;
        check_issuer()?;
        let mut token = token?;
        let mut retried = false;
        loop {
            check_issuer()?;
            let result = issue_credentials(
                issuer,
                tls,
                &token,
                &account.device_id,
                &self.options.client_version,
                self.options.tls_roots,
            )
            .await;
            check_issuer()?;
            match result? {
                Issuance::Granted(credentials) => return Ok(credentials),
                Issuance::Denied(status) => {
                    // A concurrent refresh may have revoked just the earlier
                    // access token. Retry once with its same-account successor.
                    if !retried {
                        let replacement = self.access_token().await;
                        check_issuer()?;
                        let replacement = replacement?;
                        if token != replacement
                            && self.session.identity().await.as_ref() == Some(account)
                        {
                            token = replacement;
                            retried = true;
                            continue;
                        }
                    }
                    return Err(FetchError::Refused(format!(
                        "mesh_signed_out: the account server refused Link credentials (HTTP {status}); sign in again"
                    )));
                }
            }
        }
    }

    fn save_credentials(
        &self,
        account: &AccountIdentity,
        issuer: &Issuer,
        credentials: &MeshCredentials,
    ) {
        if !self.session.allow_file_cache() {
            return;
        }
        let cached = CachedCredentials {
            user_id: account.user_id.clone(),
            device_id: Some(account.device_id.clone()),
            issuer_url: Some(issuer.base().to_owned()),
            issuer_pin: issuer.cache_pin(),
            credentials: credentials.clone(),
        };
        if let Ok(json) = serde_json::to_vec(&cached) {
            if let Err(error) =
                write_private(&self.options.data_dir.join(credentials_file(issuer)), &json)
            {
                log::warn!("Link credentials could not be cached: {}", error);
                return;
            }
            if let Err(error) =
                std::fs::remove_file(self.options.data_dir.join(rejection_file(issuer)))
            {
                if error.kind() != std::io::ErrorKind::NotFound {
                    log::warn!("Could not clear the Link cache rejection");
                    return;
                }
            }
            self.rejection_flag(issuer).store(false, Ordering::Release);
        }
    }

    async fn credentials(
        &self,
        account: &AccountIdentity,
        issuer: &Issuer,
        tls: Option<&rustls::ClientConfig>,
    ) -> Result<(MeshCredentials, bool), (MeshState, String)> {
        if issuer.base().is_empty() {
            return Err((
                MeshState::Unsupported,
                "No Link issuer is configured".into(),
            ));
        }
        if let Some(cached) = self.fresh_cached_credentials(account, issuer) {
            log::debug!("Starting Link with fresh cached credentials");
            return Ok((cached, true));
        }
        match self.fetch(account, issuer, tls).await {
            Ok(credentials) => {
                self.save_credentials(account, issuer, &credentials);
                Ok((credentials, false))
            }
            Err(FetchError::Transient(error)) => match self.load_cached(account, issuer) {
                Some(cached) => {
                    log::warn!(
                        "Link issuer unavailable; using cached credentials: {}",
                        error
                    );
                    Ok((cached.credentials, true))
                }
                None => Err((MeshState::Failed, error)),
            },
            Err(FetchError::Refused(error)) => {
                if is_signed_out_error(&error) {
                    self.reject_cache(account, issuer);
                    self.session.credentials_rejected(account).await;
                }
                Err((MeshState::Failed, error))
            }
            Err(FetchError::Unsupported(error)) => Err((MeshState::Unsupported, error)),
        }
    }

    async fn start_account(
        self: &Arc<Self>,
        account: AccountIdentity,
        issuer: Issuer,
    ) -> Result<(Running, bool), (MeshState, String)> {
        let failed = |error: FetchError| (MeshState::Failed, error.to_string());
        let tls = issuer.pinned_tls().map_err(failed)?;
        let pinned_wss = match &tls {
            Some(tls) => Some((issuer.relay_url().map_err(failed)?, Arc::clone(tls))),
            None => None,
        };
        let (credentials, from_cache) = self.credentials(&account, &issuer, tls.as_deref()).await?;
        if issuer != self.current_issuer() {
            return Err((
                MeshState::Starting,
                "The Link issuer changed; retrying".into(),
            ));
        }
        let listener_port = match self.options.preferred_listener_port {
            Some(port) => Some(free_listener_port(port).map_err(|error| {
                (
                    MeshState::Failed,
                    format!("no free Link listener port: {error}"),
                )
            })?),
            None => None,
        };
        let relay_only = self.relay_only();
        let config = DeviceNodeConfig {
            instance_name: format!(
                "openbitfun-{}",
                &account.device_id[..account.device_id.len().min(12)]
            ),
            hostname: account.device_id.clone(),
            credentials: credentials.clone(),
            listener_port,
            inbound_tcp_ports: (MESH_OBP_PORT_FIRST, MESH_OBP_PORT_LAST),
            disable_p2p: relay_only,
        };
        let role = self.options.role;
        let node = LinkNode::start_with_pinned_wss(
            config,
            crate::node::NodeProfile {
                role,
                display_name: self.options.display_name.clone(),
            },
            self.options.status_interval,
            pinned_wss,
        )
        .await
        .map_err(|error| (MeshState::Failed, error))?;

        let mut tasks = Vec::new();
        // Status forwarding.
        let mut updates = node.subscribe();
        let link = Arc::clone(self);
        tasks.push(tokio::spawn(async move {
            loop {
                let status = updates.borrow_and_update().clone();
                if status.state == MeshState::Running {
                    link.publish_node_status(status);
                }
                if updates.changed().await.is_err() {
                    break;
                }
            }
        }));
        // The OBP listener: bound once the node has an address, re-bound
        // when the address changes. Controllers serve nothing.
        if !role.is_controller() {
            let accept_node = Arc::clone(&node);
            let sender = self.inbound_sender.clone();
            tasks.push(tokio::spawn(async move {
                accept_loop(accept_node, sender).await;
            }));
        }
        Ok((
            Running {
                issuer,
                pinned_tls: tls,
                account,
                node,
                credentials,
                verifying_cache: from_cache,
                needs_rejoin: false,
                auth_refused: None,
                relay_only,
                tasks,
            },
            from_cache,
        ))
    }

    async fn stop_running(&self, state: MeshState) {
        self.stop_running_with_reason(state, None).await;
    }

    async fn stop_running_with_reason(&self, state: MeshState, reason: Option<String>) {
        let running = self.running.lock().await.take();
        *lock(&self.node) = None;
        if let Some(running) = running {
            for task in running.tasks {
                task.abort();
            }
            if running.auth_refused.is_some() || reason.as_deref().is_some_and(is_signed_out_error)
            {
                self.session.credentials_rejected(&running.account).await;
            }
            running.node.stop().await;
            log::info!("Link stopped: reason={:?}", state);
        }
        self.set_state(state, reason);
    }
}

/// Binds the OBP port range on the node's address and forwards accepted
/// streams; re-binds after the listener fails (address change).
async fn accept_loop(node: Arc<LinkNode>, sender: mpsc::Sender<LinkStream>) {
    let mut delay = Duration::from_millis(250);
    loop {
        let mut bound = None;
        for port in MESH_OBP_PORT_FIRST..=MESH_OBP_PORT_LAST {
            match node.bind(port, Duration::from_secs(30)).await {
                Ok(listener) => {
                    bound = Some((port, listener));
                    break;
                }
                Err(error) => log::debug!("Link OBP bind failed: port={}, error={}", port, error),
            }
        }
        let Some((port, mut listener)) = bound else {
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(Duration::from_secs(10));
            continue;
        };
        delay = Duration::from_millis(250);
        node.set_obp_port(Some(port));
        log::info!("Link OBP listener bound: port={}", port);
        loop {
            match listener.accept().await {
                Ok(mut stream) => {
                    if let std::net::IpAddr::V4(ip) = stream.peer_addr().ip() {
                        stream.set_peer_device(node.device_for_ip(ip).await);
                    }
                    if sender.send(stream).await.is_err() {
                        return;
                    }
                }
                Err(error) => {
                    log::info!("Link OBP listener closed: {}", error);
                    node.set_obp_port(None);
                    break;
                }
            }
        }
        if node.has_stopped() {
            return;
        }
        tokio::time::sleep(delay).await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn independent_product_services_link() {
        if option_env!("JBOTS_SERVICES") != Some("1") {
            return;
        }
        let options = LinkOptions::from_environment(PathBuf::new(), "test");
        assert_eq!(options.issuer_url, configured_jbots_issuer());
    }

    #[test]
    fn default_listener_leaves_standalone_easytier_available() {
        let options = LinkOptions::from_environment(PathBuf::new(), "test");
        assert_eq!(options.preferred_listener_port, Some(19731));
        assert_ne!(free_listener_port(DEFAULT_LISTENER_PORT).unwrap(), 11010);
    }

    #[test]
    fn listener_falls_back_when_either_transport_is_busy() {
        use std::net::{Ipv4Addr, TcpListener, UdpSocket};

        let tcp = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        let udp = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        for busy in [
            tcp.local_addr().unwrap().port(),
            udp.local_addr().unwrap().port(),
        ] {
            let fallback = free_listener_port(busy).unwrap();
            assert_ne!(fallback, busy);
            assert_ne!(fallback, 11010);
            assert_ne!(fallback, 0);
        }
    }

    struct StaticSession {
        identity: AccountIdentity,
        token: Result<Option<String>, String>,
        token_calls: Arc<AtomicUsize>,
    }

    impl AccountSession for StaticSession {
        fn identity(&self) -> BoxFuture<'_, Option<AccountIdentity>> {
            let identity = self.identity.clone();
            Box::pin(async move { Some(identity) })
        }

        fn access_token(&self) -> BoxFuture<'_, Result<Option<String>, String>> {
            let token = self.token.clone();
            let calls = Arc::clone(&self.token_calls);
            Box::pin(async move {
                calls.fetch_add(1, Ordering::SeqCst);
                token
            })
        }
    }

    fn sample_credentials(expires_at: Option<i64>) -> MeshCredentials {
        MeshCredentials {
            version: 1,
            network_name: "obf-0123456789abcdef".into(),
            network_secret: "0123456789abcdef0123456789abcdef".into(),
            peers: vec!["ws://127.0.0.1:1/".into()],
            easytier_version: None,
            issued_at: Some(now_secs()),
            join_token: Some("obfjt1.e30.c2ln".into()),
            join_token_expires_at: expires_at,
        }
    }

    fn test_link(
        data_dir: PathBuf,
        issuer_url: &str,
        account_poll: Duration,
        token: Result<Option<String>, String>,
    ) -> (Arc<Link>, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let (inbound_sender, inbound) = mpsc::channel(ACCEPT_QUEUE);
        let options = LinkOptions {
            data_dir,
            issuer_url: issuer_url.to_string(),
            client_version: "2.0.0-test".into(),
            preferred_listener_port: None,
            disable_p2p: true,
            role: NodeRole::Device,
            display_name: None,
            tls_roots: crate::issuer::TlsRoots::default(),
            account_poll,
            status_interval: Duration::from_secs(10),
        };
        let session = Arc::new(StaticSession {
            identity: AccountIdentity {
                user_id: "user-1".into(),
                device_id: "dev-a".into(),
            },
            token,
            token_calls: Arc::clone(&calls),
        });
        let link = Arc::new(Link {
            options,
            session,
            status: watch::channel(MeshStatus::new(MeshState::SignedOut, None)).0,
            running: tokio::sync::Mutex::new(None),
            node: Mutex::new(None),
            wake: Notify::new(),
            cache_rejected: AtomicBool::new(false),
            nas_cache_rejected: AtomicBool::new(false),
            controller_relay_fallback: AtomicBool::new(false),
            stopping: watch::channel(false).0,
            restarts: Mutex::new(0),
            inbound_sender,
            inbound: tokio::sync::Mutex::new(inbound),
            supervisor: Mutex::new(None),
        });
        (link, calls)
    }

    async fn answer_issuer(
        listener: &tokio::net::TcpListener,
        code: u16,
        expect_rotated: bool,
        credentials: &MeshCredentials,
    ) {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        let (socket, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(socket);
        let mut length = 0;
        let mut renewed = false;
        loop {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
            if line.trim().is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("content-length") {
                    length = value.trim().parse().unwrap();
                }
                if name.eq_ignore_ascii_case("authorization") {
                    renewed = value.trim() == "Bearer renewed";
                }
            }
        }
        assert_eq!(renewed, expect_rotated);
        reader.read_exact(&mut vec![0; length]).await.unwrap();
        let body = serde_json::to_string(credentials).unwrap();
        let response = format!(
            "HTTP/1.1 {code} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        reader
            .get_mut()
            .write_all(response.as_bytes())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn offline_cache_pauses_only_relay_dials_and_recovers_in_place() {
        use tokio::net::TcpListener;
        let dir = tempfile::tempdir().unwrap();
        let issuer = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (link, _) = test_link(
            dir.path().to_path_buf(),
            &format!("http://{}", issuer.local_addr().unwrap()),
            Duration::from_secs(15),
            Ok(Some("account".into())),
        );
        let account = link.session.identity().await.unwrap();
        let relay = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let direct = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut creds = sample_credentials(Some(now_secs() - 1));
        creds.network_name = "obf-offline-cache".into();
        creds.peers = vec![format!("tcp://{}", relay.local_addr().unwrap())];
        link.save_credentials(&account, &link.current_issuer(), &creds);
        // Both the blocking fetch and the cached node's background check fail.
        let mut renewed = creds.clone();
        renewed.join_token = Some("renewed".into());
        renewed.join_token_expires_at = Some(now_secs() + 3600);
        let server = tokio::spawn(async move {
            for code in [503, 503, 200] {
                answer_issuer(&issuer, code, false, &renewed).await;
            }
        });
        link.reconcile().await;
        let node = link.node().expect("cached network remains available");
        node.add_direct_peer(&format!("tcp://{}", direct.local_addr().unwrap()));
        let _direct = tokio::time::timeout(Duration::from_secs(4), direct.accept())
            .await
            .expect("a direct dial must not require a relay token")
            .unwrap();
        let quiet = || tokio::time::timeout(Duration::from_millis(1250), relay.accept());
        assert!(quiet().await.is_err(), "expired ticket opened a socket");
        creds.join_token = None;
        node.refresh_join_token(&creds);
        assert!(quiet().await.is_err(), "missing ticket opened a socket");
        link.reconcile().await;
        tokio::time::timeout(Duration::from_secs(4), server)
            .await
            .expect("issuer was not retried")
            .unwrap();
        assert_eq!(
            link.load_cached(&account, &link.current_issuer())
                .unwrap()
                .credentials
                .join_token
                .as_deref(),
            Some("renewed")
        );
        let _relay = tokio::time::timeout(Duration::from_secs(4), relay.accept())
            .await
            .expect("renewal did not resume the relay")
            .unwrap();
        assert!(Arc::ptr_eq(&node, &link.node().unwrap()));
        link.shutdown().await;
    }

    #[tokio::test]
    async fn controller_rejoins_relay_only_once_after_a_route_failure() {
        let dir = tempfile::tempdir().unwrap();
        let (mut link, _) = test_link(
            dir.path().to_path_buf(),
            "https://issuer.example",
            Duration::from_secs(15),
            Err("temporary network error".into()),
        );
        let options = &mut Arc::get_mut(&mut link).unwrap().options;
        options.disable_p2p = false;
        link.request_controller_relay_fallback();
        assert!(
            !link.relay_only(),
            "runtime hosts keep their existing policy"
        );
        Arc::get_mut(&mut link).unwrap().options.role = NodeRole::Controller;

        let account = link.session.identity().await.unwrap();
        let cached = CachedCredentials {
            user_id: account.user_id,
            device_id: Some(account.device_id),
            issuer_url: Some(link.options.issuer_url.clone()),
            issuer_pin: None,
            credentials: sample_credentials(Some(now_secs() + TOKEN_REFRESH_MARGIN_SECS + 600)),
        };
        write_private(
            &dir.path().join(CREDENTIALS_FILE),
            &serde_json::to_vec(&cached).unwrap(),
        )
        .unwrap();
        link.reconcile().await;
        let original = link.node().unwrap();
        assert!(!link.running.lock().await.as_ref().unwrap().relay_only);

        link.request_controller_relay_fallback();
        link.reconcile().await;
        assert_eq!(link.status().state, MeshState::Restarting);
        link.reconcile().await;
        let replacement = link.node().unwrap();
        assert!(!Arc::ptr_eq(&original, &replacement));
        assert!(link.running.lock().await.as_ref().unwrap().relay_only);

        link.request_controller_relay_fallback();
        link.reconcile().await;
        assert!(Arc::ptr_eq(&replacement, &link.node().unwrap()));
        link.shutdown().await;
    }

    #[tokio::test]
    async fn absent_identity_revokes_fast_started_node_and_cached_restart() {
        let dir = tempfile::tempdir().unwrap();
        let (mut link, _) = test_link(
            dir.path().to_path_buf(),
            "https://issuer.example",
            Duration::from_secs(15),
            Ok(None),
        );
        Arc::get_mut(&mut link).unwrap().options.role = NodeRole::Controller;
        let account = link.session.identity().await.unwrap();
        let cached = CachedCredentials {
            user_id: account.user_id.clone(),
            device_id: Some(account.device_id.clone()),
            issuer_url: Some("https://issuer.example".into()),
            issuer_pin: None,
            credentials: sample_credentials(Some(now_secs() + 3600)),
        };
        write_private(
            &dir.path().join(CREDENTIALS_FILE),
            &serde_json::to_vec(&cached).unwrap(),
        )
        .unwrap();
        link.reconcile().await;
        assert!(link.node().is_some());
        tokio::time::timeout(Duration::from_secs(3), link.wake.notified())
            .await
            .expect("the verifier must wake the supervisor after a confirmed sign-out");
        link.reconcile().await;
        assert!(link.node().is_none());
        assert_eq!(link.status().state, MeshState::Failed);
        let (restart, _) = test_link(
            dir.path().to_path_buf(),
            "https://issuer.example",
            Duration::from_secs(15),
            Ok(None),
        );
        assert!(restart
            .load_cached(&account, &restart.current_issuer())
            .is_none());
        assert!(restart
            .credentials(&account, &restart.current_issuer(), None)
            .await
            .is_err());
        link.shutdown().await;
    }

    #[tokio::test]
    async fn issuer_denial_rechecks_rotation_and_allows_authenticated_recovery() {
        struct Session {
            account: AccountIdentity,
            rotate: bool,
            calls: AtomicUsize,
            rejections: AtomicUsize,
        }
        impl AccountSession for Session {
            fn identity(&self) -> BoxFuture<'_, Option<AccountIdentity>> {
                Box::pin(async { Some(self.account.clone()) })
            }
            fn access_token(&self) -> BoxFuture<'_, Result<Option<String>, String>> {
                Box::pin(async {
                    let next = self.calls.fetch_add(1, Ordering::SeqCst) != 0 && self.rotate;
                    Ok(Some(if next { "renewed" } else { "initial" }.into()))
                })
            }
            fn credentials_rejected<'a>(
                &'a self,
                account: &'a AccountIdentity,
            ) -> BoxFuture<'a, ()> {
                Box::pin(async move {
                    assert_eq!(account, &self.account);
                    self.rejections.fetch_add(1, Ordering::SeqCst);
                })
            }
        }

        for (status, rotate) in [(401, true), (403, false)] {
            let dir = tempfile::tempdir().unwrap();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let issuer = format!("http://{}", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                for code in [status, 200] {
                    answer_issuer(
                        &listener,
                        code,
                        rotate && code == 200,
                        &sample_credentials(Some(now_secs() + 3600)),
                    )
                    .await;
                }
            });
            let (mut link, _) = test_link(
                dir.path().to_path_buf(),
                &issuer,
                Duration::from_secs(15),
                Ok(None),
            );
            let account = link.session.identity().await.unwrap();
            let session = Arc::new(Session {
                account: account.clone(),
                rotate,
                calls: AtomicUsize::new(0),
                rejections: AtomicUsize::new(0),
            });
            Arc::get_mut(&mut link).unwrap().session = session.clone();
            link.save_credentials(
                &account,
                &link.current_issuer(),
                &sample_credentials(Some(now_secs() - 1)),
            );
            let first = link
                .credentials(&account, &link.current_issuer(), None)
                .await;
            if rotate {
                assert!(!first.unwrap().1);
                assert_eq!(session.rejections.load(Ordering::SeqCst), 0);
            } else {
                assert!(is_signed_out_error(&first.unwrap_err().1));
                assert_eq!(session.rejections.load(Ordering::SeqCst), 1);
                assert!(link.load_cached(&account, &link.current_issuer()).is_none());
                assert!(
                    !link
                        .credentials(&account, &link.current_issuer(), None)
                        .await
                        .unwrap()
                        .1
                );
            }
            assert!(link
                .fresh_cached_credentials(&account, &link.current_issuer())
                .is_some());
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn fast_starts_from_fresh_cached_credentials_without_blocking_on_issuer() {
        let dir = tempfile::tempdir().unwrap();
        let account = AccountIdentity {
            user_id: "user-1".into(),
            device_id: "dev-a".into(),
        };
        let creds = sample_credentials(Some(now_secs() + TOKEN_REFRESH_MARGIN_SECS + 600));
        let cached = CachedCredentials {
            user_id: account.user_id.clone(),
            device_id: Some(account.device_id.clone()),
            issuer_url: Some("https://issuer.example".into()),
            issuer_pin: None,
            credentials: creds.clone(),
        };
        write_private(
            &dir.path().join(CREDENTIALS_FILE),
            &serde_json::to_vec(&cached).unwrap(),
        )
        .unwrap();

        let (link, calls) = test_link(
            dir.path().to_path_buf(),
            "https://issuer.example/",
            Duration::from_secs(15),
            Ok(Some("tok".into())),
        );
        let (resolved, from_cache) = link
            .credentials(&account, &link.current_issuer(), None)
            .await
            .unwrap();
        assert!(from_cache);
        assert_eq!(resolved, creds);
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "fresh cache should skip blocking on issuer HTTP"
        );

        // Changing issuer URL bypasses fast-start cache.
        let (other_issuer, _) = test_link(
            dir.path().to_path_buf(),
            "https://other.example",
            Duration::from_secs(15),
            Ok(Some("tok".into())),
        );
        assert!(other_issuer
            .fresh_cached_credentials(&account, &other_issuer.current_issuer())
            .is_none());
        assert!(other_issuer
            .load_cached(&account, &other_issuer.current_issuer())
            .is_none());
        other_issuer.reject_cache(&account, &other_issuer.current_issuer());
        assert!(link
            .fresh_cached_credentials(&account, &link.current_issuer())
            .is_some());

        // Expiring token bypasses fast-start cache.
        let expiring = CachedCredentials {
            credentials: sample_credentials(Some(now_secs() + TOKEN_REFRESH_MARGIN_SECS - 10)),
            ..cached
        };
        write_private(
            &dir.path().join(CREDENTIALS_FILE),
            &serde_json::to_vec(&expiring).unwrap(),
        )
        .unwrap();
        assert!(link
            .fresh_cached_credentials(&account, &link.current_issuer())
            .is_none());
    }

    #[test]
    fn nas_cache_requires_matching_account_device_origin_pin_and_peer() {
        use openbitfun_services_core::tls_provider::NasEndpoint;

        let dir = tempfile::tempdir().unwrap();
        let origin = "https://nas.example:8443";
        let (link, _) = test_link(
            dir.path().to_path_buf(),
            "",
            Duration::from_secs(15),
            Ok(None),
        );
        let account = AccountIdentity {
            user_id: "user-1".into(),
            device_id: "dev-a".into(),
        };
        let nas = |origin: &str, cert: u8| {
            Issuer::Nas(NasEndpoint {
                origin: origin.into(),
                cert: vec![cert],
            })
        };
        let issuer = nas(origin, 1);
        let mut credentials = sample_credentials(Some(now_secs() + 3600));
        credentials.peers = vec![issuer.relay_url().unwrap()];
        let mut cached = CachedCredentials {
            user_id: account.user_id.clone(),
            device_id: Some(account.device_id.clone()),
            issuer_url: Some(origin.into()),
            issuer_pin: issuer.cache_pin(),
            credentials,
        };
        let save = |cached: &CachedCredentials| {
            write_private(
                &dir.path().join(NAS_CREDENTIALS_FILE),
                &serde_json::to_vec(cached).unwrap(),
            )
            .unwrap();
        };
        save(&cached);
        assert!(link.fresh_cached_credentials(&account, &issuer).is_some());
        for other_issuer in [
            nas("https://other.example:8443", 1),
            nas(origin, 2),
            Issuer::Configured(origin.into()),
        ] {
            assert!(link.load_cached(&account, &other_issuer).is_none());
        }
        for other_account in [
            AccountIdentity {
                user_id: "other".into(),
                ..account.clone()
            },
            AccountIdentity {
                device_id: "other".into(),
                ..account.clone()
            },
        ] {
            assert!(link.load_cached(&other_account, &issuer).is_none());
        }
        cached.credentials.peers = vec!["wss://other.example:8443/mesh/et/".into()];
        save(&cached);
        assert!(link.load_cached(&account, &issuer).is_none());
        cached.credentials.peers = vec![issuer.relay_url().unwrap()];
        save(&cached);
        let configured = Issuer::Configured("https://issuer.example".into());
        link.save_credentials(
            &account,
            &configured,
            &sample_credentials(Some(now_secs() + 3600)),
        );
        link.reject_cache(&account, &issuer);
        assert!(link.load_cached(&account, &configured).is_some());
        let (restart, _) = test_link(
            dir.path().to_path_buf(),
            "",
            Duration::from_secs(15),
            Ok(None),
        );
        assert!(restart.load_cached(&account, &issuer).is_none());
        assert!(restart.load_cached(&account, &configured).is_some());
        assert!(dir.path().join(rejection_file(&issuer)).is_file());
        assert!(!dir.path().join("credentials.rejected").exists());
        assert!(link.load_cached(&account, &issuer).is_none());
        link.save_credentials(&account, &issuer, &cached.credentials);
        assert!(link.load_cached(&account, &issuer).is_some());
        cached.issuer_pin = None;
        save(&cached);
        assert!(link.load_cached(&account, &issuer).is_none());
    }

    #[test]
    fn legacy_cached_credentials_without_device_id_still_load_for_offline_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let creds = sample_credentials(Some(now_secs() + 3600));
        // Format written by builds before `deviceId` and `issuerUrl` existed.
        let legacy_json = serde_json::json!({
            "userId": "user-1",
            "credentials": creds,
        });
        write_private(
            &dir.path().join(CREDENTIALS_FILE),
            &serde_json::to_vec(&legacy_json).unwrap(),
        )
        .unwrap();

        let account = AccountIdentity {
            user_id: "user-1".into(),
            device_id: "dev-a".into(),
        };
        let (link, _) = test_link(
            dir.path().to_path_buf(),
            "https://issuer.example",
            Duration::from_secs(15),
            Ok(Some("tok".into())),
        );
        // Legacy files don't fast-start. Only upstream can use offline fallback
        // without an issuer binding.
        assert!(link
            .fresh_cached_credentials(&account, &link.current_issuer())
            .is_none());
        let loaded = link.load_cached(&account, &link.current_issuer());
        if option_env!("JBOTS_SERVICES") == Some("1") {
            assert!(loaded.is_none());
            return;
        }
        let loaded = loaded.expect("legacy cache loads");
        assert_eq!(loaded.credentials, creds);
        assert_eq!(loaded.device_id, None);
    }

    #[tokio::test]
    async fn startup_failure_retries_with_backoff_faster_than_account_poll() {
        let dir = tempfile::tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        struct FailingTokenSession(Arc<AtomicUsize>);
        impl AccountSession for FailingTokenSession {
            fn identity(&self) -> BoxFuture<'_, Option<AccountIdentity>> {
                Box::pin(async {
                    Some(AccountIdentity {
                        user_id: "user-1".into(),
                        device_id: "dev-a".into(),
                    })
                })
            }
            fn access_token(&self) -> BoxFuture<'_, Result<Option<String>, String>> {
                let calls = Arc::clone(&self.0);
                Box::pin(async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Err("temporary network error".into())
                })
            }
        }
        let mut options = LinkOptions::from_environment(dir.path().to_path_buf(), "2.0.0-test");
        options.issuer_url = "https://issuer.example".into();
        options.account_poll = Duration::from_secs(30);
        options.preferred_listener_port = None;
        let link = Link::start(options, Arc::new(FailingTokenSession(Arc::clone(&calls))));
        // Should attempt initially and retry at ~1s (well before the 30s account_poll).
        let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
        while calls.load(Ordering::SeqCst) < 2 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let count = calls.load(Ordering::SeqCst);
        link.shutdown().await;
        assert!(
            count >= 2,
            "expected failed startup to retry before 30s account_poll, got {count} calls"
        );
    }

    #[tokio::test]
    async fn signed_out_access_token_error_refuses_cached_credentials_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let account = AccountIdentity {
            user_id: "user-1".into(),
            device_id: "dev-a".into(),
        };
        let expired_cached = CachedCredentials {
            user_id: account.user_id.clone(),
            device_id: Some(account.device_id.clone()),
            issuer_url: Some("https://issuer.example".into()),
            issuer_pin: None,
            credentials: sample_credentials(Some(now_secs() - 60)),
        };
        write_private(
            &dir.path().join(CREDENTIALS_FILE),
            &serde_json::to_vec(&expired_cached).unwrap(),
        )
        .unwrap();

        let make_link = |err: &str| {
            test_link(
                dir.path().to_path_buf(),
                "https://issuer.example",
                Duration::from_secs(15),
                Err(err.into()),
            )
            .0
        };

        // Offline startup can reuse an unrevoked cache, including after a restart.
        let transient_link = make_link("network: temporary DNS failure");
        let (cached_creds, from_cache) = transient_link
            .credentials(&account, &transient_link.current_issuer(), None)
            .await
            .expect("transient error should still use cached credentials");
        assert!(from_cache);
        assert_eq!(cached_creds, expired_cached.credentials);

        // Explicit signed_out error must fail with Refused and never fall back to stale cache.
        let signed_out_link =
            make_link("signed_out: The refresh token is invalid or expired. (HTTP 401)");
        let err = signed_out_link
            .credentials(&account, &signed_out_link.current_issuer(), None)
            .await
            .expect_err("signed_out must not fall back to cached credentials");
        assert_eq!(err.0, MeshState::Failed);
        assert!(
            err.1.starts_with("signed_out:"),
            "unexpected reason: {}",
            err.1
        );

        // A later network outage cannot bring a rejected session back.
        let restart = make_link("network: temporary DNS failure");
        assert!(restart
            .credentials(&account, &restart.current_issuer(), None)
            .await
            .is_err());
        assert!(restart
            .load_cached(&account, &restart.current_issuer())
            .is_none());
        assert!(dir.path().join(CREDENTIALS_FILE).is_file());
    }
}
