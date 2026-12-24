//! The device network (OpenBitFun Link) of the native desktop host.
//!
//! While an account is signed in, this host runs Link in-process
//! (`openbitfun-link`: the EasyTier fork, joined with the account's
//! credentials and a short-lived join token from the account issuer), serves
//! OBP to other devices of the account on Link's inbound streams
//! (`backend_protocol::ws::mesh`), and exposes `mesh_status`,
//! `mesh_list_devices` and [`connect_device`] for controllers. The old relay
//! server is never a transport here: it is only read as the account's device
//! directory (names and public keys). No sidecar process, no proxy port, and
//! no network credential ever reaches a UI.
//!
//! Remote scenarios: Link is a transport between same-account devices. It
//! does not change remote workspaces (they keep running where they are), and
//! its commands are `ControllerLocal`: a remote client sees the backend's
//! network only through its own host.

pub mod mesh_api;
pub mod peer_link;
pub mod route;

#[cfg(test)]
mod directory_tests;

use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use openbitfun_link::session::{AccountIdentity, AccountSession, BoxFuture, Link, LinkOptions};
use openbitfun_link::{MeshPath, MeshRoute, MeshState, MeshStatus, NodeRole};
use openbitfun_services_integrations::remote_connect::account::{
    AccountClient, DeviceInfo, DEVICE_KIND_DESKTOP,
};
use serde::Serialize;
use tokio::sync::watch;

use crate::backend_protocol::ws::mesh_client::{
    MeshConnectOptions, MeshConnector, MeshDialer, MeshObpConnection, MeshOpenFuture, MeshTarget,
};
use crate::backend_protocol::ws::{
    MeshAcceptFuture, MeshAuthority, MeshIncoming, MeshInfo, MeshIo, ObpServer, PairKeyFuture,
};

/// Event emitted (owner scope only) when the network status changes materially.
pub const MESH_STATUS_CHANGED_EVENT: &str = "mesh://status-changed";

const PROBE_CACHE_TTL: Duration = Duration::from_secs(30);
const DIRECTORY_CACHE_TTL: Duration = Duration::from_secs(60);
const OPEN_TIMEOUT: Duration = Duration::from_secs(15);

/// The account behind the running network.
#[derive(Clone, PartialEq, Eq)]
struct AccountKey {
    user_id: String,
    device_id: String,
    nas_scope: Option<crate::api::account_directory::NasScope>,
}

fn nas_retired() -> bool {
    crate::api::account_directory::NasScope::current().is_some_and(|scope| scope.is_retired())
}

/// The same-account directory through the signed-in account session.
struct AccountMeshAuthority {
    account: AccountKey,
}

impl AccountMeshAuthority {
    fn check_device(&self, device_id: &str) -> Result<(), String> {
        if self.account.nas_scope != crate::api::account_directory::NasScope::current()
            || !peer_authorized(device_id)
        {
            return Err(format!(
                "mesh_revoked: NAS authorization changed for {device_id}"
            ));
        }
        Ok(())
    }
}

impl MeshAuthority for AccountMeshAuthority {
    fn local_device_id(&self) -> Option<String> {
        Some(self.account.device_id.clone())
    }

    fn pair_key<'a>(&'a self, device_id: &'a str) -> PairKeyFuture<'a> {
        Box::pin(async move {
            self.check_device(device_id)?;
            if !openbitfun_link::handshake::valid_device_id(device_id) {
                return Err("invalid device id".to_string());
            }
            // The new-version account directory, never the legacy relay.
            crate::api::account_directory::with_directory_session(
                |session, directory_url| async move {
                    if session.user_id != self.account.user_id {
                        return Err("the signed-in account changed".to_string());
                    }
                    session
                        .peer_message_key(&directory_url, device_id)
                        .await
                        .map_err(|error| format!("device key lookup failed: {error}"))
                },
            )
            .await
        })
    }

    fn refresh_pair_key<'a>(&'a self, device_id: &'a str) -> PairKeyFuture<'a> {
        Box::pin(async move {
            self.check_device(device_id)?;
            if !openbitfun_link::handshake::valid_device_id(device_id) {
                return Err("invalid device id".to_string());
            }
            crate::api::account_directory::with_directory_session(
                |session, directory_url| async move {
                    if session.user_id != self.account.user_id {
                        return Err("the signed-in account changed".to_string());
                    }
                    session
                        .refresh_peer_message_key(&directory_url, device_id)
                        .await
                        .map_err(|error| format!("device key refresh failed: {error}"))
                },
            )
            .await
        })
    }

    /// The directory row kind (the same cached key lookup): `cloud_agent`
    /// gives the account's cloud agent its narrow scope.
    fn device_kind<'a>(&'a self, device_id: &'a str) -> openbitfun_obp::DeviceKindFuture<'a> {
        Box::pin(async move {
            self.check_device(device_id)?;
            crate::api::account_directory::with_directory_session(
                |session, directory_url| async move {
                    if session.user_id != self.account.user_id {
                        return Err("the signed-in account changed".to_string());
                    }
                    session
                        .peer_device_kind(&directory_url, device_id)
                        .await
                        .map_err(|error| format!("device kind lookup failed: {error}"))
                },
            )
            .await
        })
    }
}

/// The desktop's account session as Link needs it.
#[derive(Default)]
struct DesktopAccountSession {
    last_nas: Mutex<Option<(crate::api::account_directory::NasScope, AccountIdentity)>>,
}

impl DesktopAccountSession {
    fn remember_nas(
        &self,
        scope: crate::api::account_directory::NasScope,
        account: Result<Option<AccountIdentity>, ()>,
        retired: bool,
    ) -> Option<AccountIdentity> {
        let mut last = lock(&self.last_nas);
        match account {
            _ if retired => {
                *last = None;
                None
            }
            Ok(Some(account)) => {
                *last = Some((scope, account.clone()));
                Some(account)
            }
            Ok(None) => {
                *last = None;
                None
            }
            Err(()) => last
                .as_ref()
                .filter(|(previous, _)| previous == &scope)
                .map(|(_, account)| account.clone()),
        }
    }
}

impl AccountSession for DesktopAccountSession {
    fn identity(&self) -> BoxFuture<'_, Option<AccountIdentity>> {
        Box::pin(async move {
            use crate::api::account_directory::{confirmed_nas_sign_out, NasScope};
            let scope = NasScope::current();
            if scope.as_ref().is_some_and(NasScope::is_retired) {
                *lock(&self.last_nas) = None;
                return None;
            }
            let account = MeshRuntime::account().await;
            if NasScope::current() != scope {
                return None;
            }
            let Some(scope) = scope else {
                *lock(&self.last_nas) = None;
                return account.ok().flatten();
            };
            let confirmed = account.is_err() && confirmed_nas_sign_out(&scope).await;
            if !scope.is_current() {
                return None;
            }
            let retired = confirmed || scope.is_retired();
            self.remember_nas(scope, account, retired)
        })
    }

    fn access_token(&self) -> BoxFuture<'_, Result<Option<String>, String>> {
        Box::pin(async move {
            use crate::api::account_directory::NasScope;
            let scope = NasScope::current();
            if let Some(scope) = &scope {
                if scope.is_retired()
                    || !lock(&self.last_nas)
                        .as_ref()
                        .is_some_and(|(verified, _)| verified == scope)
                {
                    return Ok(None);
                }
            }
            let mut identity = openbitfun_services_integrations::account_identity::AccountIdentityClient::from_environment()
                .await
                .map_err(|error| error.to_string())?;
            let token = identity
                .access_token()
                .await
                .map_err(|error| error.to_string());
            if NasScope::current() != scope || scope.as_ref().is_some_and(NasScope::is_retired) {
                return Ok(None);
            }
            token
        })
    }
}

/// Link's inbound OBP streams as the mesh listener's source.
struct LinkIncoming(Arc<Link>);

impl MeshIncoming for LinkIncoming {
    fn accept(&self) -> MeshAcceptFuture<'_> {
        Box::pin(async move {
            let stream = self.0.accept().await?;
            let peer = stream.peer_addr();
            Some((Box::new(stream) as Box<dyn MeshIo>, peer))
        })
    }

    fn port(&self) -> Option<u16> {
        self.0.status().obp_port
    }
}

/// Outbound streams through this process's Link node.
struct LinkConnector(Arc<Link>);

impl MeshConnector for LinkConnector {
    fn open(&self, ip: Ipv4Addr, port: u16) -> MeshOpenFuture<'_> {
        Box::pin(async move {
            let node = self
                .0
                .node()
                .ok_or_else(|| "mesh_unavailable: the device network is not running".to_string())?;
            let stream = node
                .connect_addr(SocketAddr::from((ip, port)), OPEN_TIMEOUT)
                .await?;
            Ok(Box::new(stream) as Box<dyn MeshIo>)
        })
    }
}

#[derive(Clone)]
struct ProbeEntry {
    at: Instant,
    virtual_ip: String,
    result: Result<(u16, MeshInfo), String>,
}

/// One device in `mesh_list_devices`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshDeviceEntry {
    pub device_id: String,
    /// Directory name (alias first), else the name the member advertises
    /// in Link (a phone app); `None` when neither is known.
    pub name: Option<String>,
    pub virtual_ip: String,
    /// `controller` for a phone app or browser session in the account
    /// network: it drives devices and serves no backend, so it is never
    /// probed and is not an unreachable device.
    pub role: NodeRole,
    /// The device answered on its OBP listener (always `false` for a
    /// controller).
    pub reachable: bool,
    pub path: MeshPath,
    /// Direct (LAN / IPv4 / IPv6) or relayed (server / another device).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route: Option<MeshRoute>,
    /// The device relaying the traffic, for `relayed_peer`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relay_via: Option<String>,
    pub hops: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub obp_protocol: Option<u32>,
    pub capabilities: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub obp_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Default)]
struct DirectoryCache {
    generation: u64,
    names: Option<(Instant, HashMap<String, String>)>,
}

#[derive(Default)]
struct RevokedPeers {
    account: Option<(crate::api::account_directory::NasScope, String)>,
    ids: HashSet<String>,
    generations: HashMap<String, u64>,
}

impl RevokedPeers {
    fn replace(&mut self, ids: HashSet<String>) -> (Vec<String>, Vec<String>) {
        let revoked: Vec<_> = ids.difference(&self.ids).cloned().collect();
        let restored = self.ids.difference(&ids).cloned().collect();
        for id in &revoked {
            let generation = self.generations.entry(id.clone()).or_default();
            *generation = generation.wrapping_add(1);
        }
        self.ids = ids;
        (revoked, restored)
    }

    /// A re-enrollment permits new dials, not ones that started before removal.
    fn dial_generation(&self, device_id: &str) -> Option<u64> {
        (!self.ids.contains(device_id))
            .then(|| self.generations.get(device_id).copied().unwrap_or_default())
    }
}

/// The device network of this process.
pub struct MeshRuntime {
    obp: Option<Arc<ObpServer>>,
    link: Arc<Link>,
    account_session: Arc<DesktopAccountSession>,
    status: watch::Sender<MeshStatus>,
    /// The account whose OBP mesh listener runs.
    serving: tokio::sync::Mutex<Option<AccountKey>>,
    probes: Mutex<HashMap<String, ProbeEntry>>,
    directory: Mutex<DirectoryCache>,
    revoked_peers: Mutex<RevokedPeers>,
}

static RUNTIME: OnceLock<Arc<MeshRuntime>> = OnceLock::new();

/// The running network runtime, when the native host started one.
pub fn global() -> Option<Arc<MeshRuntime>> {
    RUNTIME.get().cloned()
}

pub(crate) fn peer_authorized(device_id: &str) -> bool {
    !nas_retired() && !global().is_some_and(|mesh| mesh.is_revoked(device_id))
}

/// A NAS heartbeat is independent of the legacy relay socket (`online`).
/// The local inbound switch is deliberately not part of outbound policy.
pub(crate) fn nas_control_target(device: &DeviceInfo) -> bool {
    device.device_kind.as_deref() == Some(DEVICE_KIND_DESKTOP)
        && device.directory_online == Some(true)
        && device.remote_control_allowed == Some(true)
        && device.is_compatible()
}

/// Never use the mesh name cache as permission to start a new connection.
async fn nas_targets() -> Result<Option<HashMap<String, String>>, String> {
    use crate::api::account_directory::{with_directory_session, NasScope};
    let Some(scope) = NasScope::current() else {
        return Ok(None);
    };
    let devices = with_directory_session(|session, url| async move {
        AccountClient::new()
            .list_devices(&url, &session)
            .await
            .map_err(|e| e.to_string())
    })
    .await?;
    if !scope.is_current() || scope.is_retired() {
        return Err("NAS directory changed during target selection".into());
    }
    Ok(Some(
        devices
            .into_iter()
            .filter(nas_control_target)
            .map(|device| {
                let name = device
                    .device_alias
                    .filter(|alias| !alias.trim().is_empty())
                    .unwrap_or(device.device_name);
                (device.device_id, name)
            })
            .collect(),
    ))
}

async fn check_nas_target(device_id: &str) -> Result<(), String> {
    if nas_targets()
        .await?
        .is_some_and(|targets| !targets.contains_key(device_id))
    {
        return Err(format!(
            "mesh_unreachable: {device_id} is not an available remote control target"
        ));
    }
    Ok(())
}

impl MeshRuntime {
    /// Non-controller backend device IDs currently visible on OpenBitFun Link.
    pub async fn online_peer_ids(&self) -> Vec<String> {
        let targets = match nas_targets().await {
            Ok(targets) => targets,
            Err(error) => {
                log::debug!("NAS targets unavailable: {error}");
                return Vec::new();
            }
        };
        self.link
            .status()
            .peers
            .into_iter()
            .filter(|peer| {
                !peer.role.is_controller()
                    && targets
                        .as_ref()
                        .is_none_or(|ids| ids.contains_key(&peer.hostname))
                    && !self.is_revoked(&peer.hostname)
                    && openbitfun_link::handshake::valid_device_id(&peer.hostname)
            })
            .map(|peer| peer.hostname)
            .collect()
    }
}

fn emit_status(status: &MeshStatus) {
    if let Some(app) = crate::api::remote_connect_api::account_app_handle() {
        if let Err(error) = app.emit(MESH_STATUS_CHANGED_EVENT, status.clone()) {
            log::warn!("Failed to emit {}: {}", MESH_STATUS_CHANGED_EVENT, error);
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl MeshRuntime {
    fn new(
        link: Arc<Link>,
        account_session: Arc<DesktopAccountSession>,
        obp: Option<Arc<ObpServer>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            obp,
            status: watch::channel(link.status()).0,
            link,
            account_session,
            serving: tokio::sync::Mutex::new(None),
            probes: Mutex::new(HashMap::new()),
            directory: Mutex::new(DirectoryCache::default()),
            revoked_peers: Mutex::new(RevokedPeers::default()),
        })
    }

    /// The current status.
    pub fn status(&self) -> MeshStatus {
        self.status.borrow().clone()
    }

    fn publish(&self, status: MeshStatus) {
        let changed = self.status.send_if_modified(|current| {
            let changed = current.differs_materially(&status);
            *current = status;
            changed
        });
        if changed {
            emit_status(&self.status.borrow());
            // Devices came, left, or changed route: the fleet re-reads presence.
            crate::fleet::presence_changed();
        }
    }

    /// Re-checks the account now (sign-in or sign-out just happened).
    pub fn wake(&self) {
        self.link.wake();
    }

    async fn account() -> Result<Option<AccountIdentity>, ()> {
        use crate::api::{account_directory, remote_connect_api};
        let (session, _) = match account_directory::read_directory_context().await {
            Ok(context) => context,
            Err(_) => {
                if !account_directory::current_sessions().is_nas_bound() {
                    remote_connect_api::sync_device_routing_claim().await;
                }
                return Err(());
            }
        };
        if !remote_connect_api::claim_primary_device_routing_for_link().await {
            return Ok(None);
        }
        let device_id = remote_connect_api::current_device_id_for_peer().map_err(|_| ())?;
        Ok(Some(AccountIdentity {
            user_id: session.user_id,
            device_id,
        }))
    }

    /// Applies a successful NAS revocation snapshot, never Link presence.
    /// Caller holds the identity transition boundary for `scope`.
    pub(crate) async fn apply_nas_revocations(
        &self,
        scope: crate::api::account_directory::NasScope,
        session: openbitfun_services_integrations::remote_connect::account::AccountSession,
        directory_url: &str,
        ids: HashSet<String>,
    ) -> bool {
        let serving = self.serving.lock().await;
        let Some(account) = serving.as_ref().filter(|account| {
            account.user_id == session.user_id && account.nas_scope.as_ref() == Some(&scope)
        }) else {
            return false;
        };
        if !scope.is_current() || scope.is_retired() {
            return false;
        }
        let ids = ids
            .into_iter()
            .filter(|id| {
                id != &account.device_id && openbitfun_link::handshake::valid_device_id(id)
            })
            .collect();
        let (revoked, restored) = {
            let mut state = lock(&self.revoked_peers);
            state.account = Some((scope, session.user_id.clone()));
            state.replace(ids)
        };
        if let Some(server) = &self.obp {
            for id in &revoked {
                server.set_inbound_device_allowed(id, false);
            }
            for id in restored {
                server.set_inbound_device_allowed(&id, true);
            }
        }
        for id in &revoked {
            lock(&self.probes).remove(id);
            route::DesktopMeshRoute::global().disconnect(id);
            crate::api::html_preview_api::release_peer_previews(id);
        }
        for id in &revoked {
            peer_link::global().disconnect(id).await;
            if let Err(error) = session.invalidate_peer_key(directory_url, id).await {
                log::debug!("NAS device key invalidation failed: {error}");
            }
        }
        if !revoked.is_empty() {
            self.invalidate_directory_cache();
            crate::fleet::presence_changed();
        }
        true
    }

    fn is_revoked(&self, device_id: &str) -> bool {
        self.dial_generation(device_id).is_none()
    }

    fn dial_generation(&self, device_id: &str) -> Option<u64> {
        lock(&self.revoked_peers).dial_generation(device_id)
    }

    fn reset_peer_revocations_for(&self, account: &AccountKey) {
        let restored = {
            let mut state = lock(&self.revoked_peers);
            let same_account = state.account.as_ref().is_some_and(|(scope, user_id)| {
                user_id == &account.user_id && scope.is_same_endpoint()
            });
            if same_account {
                return;
            }
            state.account = None;
            state.generations.clear();
            std::mem::take(&mut state.ids)
        };
        if let Some(server) = &self.obp {
            for id in restored {
                server.set_inbound_device_allowed(&id, true);
            }
        }
    }

    pub(crate) async fn retire_nas(&self) {
        self.wake();
        let mut serving = self.serving.lock().await;
        if serving.take().is_some() {
            self.stop_serving().await;
        }
    }

    async fn stop_serving(&self) {
        if let Some(server) = &self.obp {
            server.stop_mesh();
        }
        crate::fleet::stop();
        crate::api::account_settings_sync_api::detach_replica();
        crate::api::html_preview_api::release_all_previews();
        route::DesktopMeshRoute::global().clear();
        peer_link::shutdown_global().await;
        lock(&self.probes).clear();
        self.invalidate_directory_cache();
    }

    /// Keeps the OBP mesh listener in step with Link: serving while Link
    /// runs for an account, stopped (with every mesh connection and Peer
    /// Device Mode link) when it stops or the account changes.
    async fn reconcile_listener(self: &Arc<Self>, status: &MeshStatus) {
        use crate::api::account_directory::NasScope;
        let scope = NasScope::current();
        let account = if status.state == MeshState::Running {
            self.link.account().await.and_then(|account| {
                if let Some(scope) = &scope {
                    if !lock(&self.account_session.last_nas).as_ref().is_some_and(
                        |(verified, identity)| verified == scope && identity == &account,
                    ) {
                        return None;
                    }
                }
                Some(AccountKey {
                    user_id: account.user_id,
                    device_id: account.device_id,
                    nas_scope: scope.clone(),
                })
            })
        } else {
            None
        };
        let mut serving = self.serving.lock().await;
        let account = account.filter(|_| NasScope::current() == scope && !nas_retired());
        if *serving == account {
            return;
        }
        if serving.take().is_some() {
            self.stop_serving().await;
        }
        let Some(account) = account else {
            return;
        };
        self.reset_peer_revocations_for(&account);
        if let Some(server) = &self.obp {
            let authority: Arc<dyn MeshAuthority> = Arc::new(AccountMeshAuthority {
                account: account.clone(),
            });
            // The fleet first, so the first hello already advertises it.
            crate::fleet::start(
                account.device_id.clone(),
                Arc::clone(&authority),
                Arc::clone(&self.link),
            );
            // The account replica (synced settings) rides the fleet.
            crate::api::account_settings_sync_api::attach_replica(&account.user_id);
            let local = SocketAddr::from((
                Ipv4Addr::UNSPECIFIED,
                status
                    .obp_port
                    .unwrap_or(openbitfun_link::MESH_OBP_PORT_FIRST),
            ));
            if let Err(error) = server
                .start_mesh_with(
                    authority,
                    Arc::new(LinkIncoming(Arc::clone(&self.link))),
                    local,
                )
                .await
            {
                log::warn!("OBP mesh listener not started: {}", error);
                crate::fleet::stop();
                crate::api::account_settings_sync_api::detach_replica();
                return;
            }
        }
        *serving = Some(account);
    }

    async fn run(self: Arc<Self>) {
        let mut updates = self.link.subscribe();
        loop {
            let status = updates.borrow_and_update().clone();
            self.reconcile_listener(&status).await;
            self.publish(status);
            if updates.changed().await.is_err() {
                break;
            }
        }
    }

    /// A fresh status.
    pub async fn refresh(&self) -> MeshStatus {
        let status = self.link.refresh().await;
        self.publish(status);
        self.status()
    }

    async fn dialer(&self) -> Result<MeshDialer, String> {
        let account = self.serving.lock().await.clone();
        if nas_retired()
            || account.as_ref().is_some_and(|account| {
                account.nas_scope != crate::api::account_directory::NasScope::current()
            })
        {
            return Err("mesh_signed_out: local NAS authorization changed".to_string());
        }
        match (self.link.node(), account) {
            (Some(_), Some(account)) => Ok(MeshDialer {
                connector: Arc::new(LinkConnector(Arc::clone(&self.link))),
                authority: Arc::new(AccountMeshAuthority { account }),
            }),
            _ => Err(match self.status().state {
                MeshState::SignedOut => {
                    "mesh_signed_out: sign in to reach your other devices".to_string()
                }
                state => format!(
                    "mesh_unavailable: the device network is not running ({state:?}); {}",
                    self.status().reason.unwrap_or_default()
                ),
            }),
        }
    }

    async fn probe(
        &self,
        dialer: &MeshDialer,
        device_id: &str,
        virtual_ip: Ipv4Addr,
    ) -> ProbeEntry {
        let known_port = lock(&self.probes)
            .get(device_id)
            .filter(|entry| entry.virtual_ip == virtual_ip.to_string())
            .and_then(|entry| {
                if entry.at.elapsed() < PROBE_CACHE_TTL {
                    return Some(Err(entry.clone()));
                }
                entry.result.as_ref().ok().map(|(port, _)| Ok(*port))
            });
        let port = match known_port {
            Some(Err(fresh)) => return fresh,
            Some(Ok(port)) => Some(port),
            None => None,
        };
        let target = MeshTarget {
            device_id: device_id.to_string(),
            virtual_ip,
            port,
        };
        let mut result = dialer.locate(&target).await;
        if result.is_err() && port.is_some() {
            result = dialer
                .locate(&MeshTarget {
                    port: None,
                    ..target
                })
                .await;
        }
        let entry = ProbeEntry {
            at: Instant::now(),
            virtual_ip: virtual_ip.to_string(),
            result,
        };
        lock(&self.probes).insert(device_id.to_string(), entry.clone());
        entry
    }

    /// Drops cached and in-flight account-directory device names so the next
    /// `list_devices` reads fresh aliases.
    pub fn invalidate_directory_cache(&self) {
        let mut cache = lock(&self.directory);
        cache.generation = cache.generation.wrapping_add(1);
        cache.names = None;
    }

    async fn directory_names(&self) -> Option<(u64, HashMap<String, String>)> {
        let (generation, stale) = {
            let cache = lock(&self.directory);
            if let Some((at, names)) = &cache.names {
                if at.elapsed() < DIRECTORY_CACHE_TTL {
                    return Some((cache.generation, names.clone()));
                }
            }
            (
                cache.generation,
                cache.names.as_ref().map(|(_, names)| names.clone()),
            )
        };
        let fetched = match crate::api::account_directory::read_directory_context().await {
            Ok((session, directory_url)) => {
                match openbitfun_core::service::remote_connect::AccountClient::new()
                    .list_devices(&directory_url, &session)
                    .await
                {
                    Ok(devices) => Some(
                        devices
                            .into_iter()
                            .map(|device| {
                                let name = device
                                    .device_alias
                                    .filter(|alias| !alias.trim().is_empty())
                                    .unwrap_or(device.device_name);
                                (device.device_id, name)
                            })
                            .collect::<HashMap<String, String>>(),
                    ),
                    Err(error) => {
                        log::debug!("Mesh device names unavailable: {}", error);
                        None
                    }
                }
            }
            Err(_) => None,
        };
        let mut cache = lock(&self.directory);
        if cache.generation != generation {
            return None;
        }
        if let Some(names) = fetched {
            cache.names = Some((Instant::now(), names.clone()));
            return Some((generation, names));
        }
        // Do not cache transient directory failures as empty maps for 60s.
        stale.map(|names| (generation, names))
    }

    /// Devices of the account in the mesh, with reachability and protocol.
    pub async fn list_devices(&self) -> Result<Vec<MeshDeviceEntry>, String> {
        let dialer = self.dialer().await?;
        let status = self.refresh().await;
        let targets = nas_targets().await?;
        let names = if targets.is_some() {
            None
        } else {
            self.directory_names().await
        };
        let own_ip = status.virtual_ip.clone();
        let probes = status
            .peers
            .iter()
            .filter(|peer| {
                targets.as_ref().is_none_or(|ids| {
                    !peer.role.is_controller() && ids.contains_key(&peer.hostname)
                }) && !self.is_revoked(&peer.hostname)
                    && openbitfun_link::handshake::valid_device_id(&peer.hostname)
            })
            .map(|peer| {
                let dialer = &dialer;
                let own_ip = own_ip.clone();
                async move {
                    // An address shared with this device (a transient DHCP
                    // conflict) would reach this device itself.
                    if peer.role.is_controller() {
                        return (peer, Ok(None));
                    }
                    if own_ip.as_deref() == Some(peer.virtual_ip.as_str()) {
                        return (
                            peer,
                            Err(
                                "mesh address conflict being resolved; retry in a few seconds"
                                    .to_string(),
                            ),
                        );
                    }
                    let Ok(ip) = peer.virtual_ip.parse::<Ipv4Addr>() else {
                        return (peer, Err("no mesh address yet".to_string()));
                    };
                    (
                        peer,
                        self.probe(dialer, &peer.hostname, ip)
                            .await
                            .result
                            .map(Some),
                    )
                }
            });
        let results = futures::future::join_all(probes).await;
        // Probing can outlive a directory invalidation; check again before using names.
        let cache = lock(&self.directory);
        let names = names.filter(|(generation, _)| *generation == cache.generation);
        Ok(results
            .into_iter()
            .filter(|(_, probe)| targets.is_none() || matches!(probe, Ok(Some(_))))
            .map(|(peer, probe)| {
                let (reachable, port, info, error) = match probe {
                    Ok(Some((port, info))) => (true, Some(port), Some(info), None),
                    Ok(None) => (false, None, None, None),
                    Err(error) => (false, None, None, Some(error)),
                };
                MeshDeviceEntry {
                    device_id: peer.hostname.clone(),
                    // The account directory's name first; a phone or
                    // browser session it does not list names itself in Link.
                    name: targets
                        .as_ref()
                        .and_then(|names| names.get(&peer.hostname))
                        .or_else(|| {
                            names
                                .as_ref()
                                .and_then(|(_, names)| names.get(&peer.hostname))
                        })
                        .cloned()
                        .or_else(|| peer.display_name.clone()),
                    virtual_ip: peer.virtual_ip.clone(),
                    role: peer.role,
                    reachable,
                    path: peer.path,
                    route: peer.route,
                    relay_via: peer.relay_via.clone(),
                    hops: peer.hops,
                    latency_ms: peer.latency_ms,
                    last_seen_ms: peer.last_seen_ms,
                    obp_protocol: info.as_ref().map(|info| info.protocol),
                    capabilities: info
                        .as_ref()
                        .map(|info| info.capabilities.clone())
                        .unwrap_or_default(),
                    obp_port: port,
                    backend_version: info.map(|info| info.backend_version),
                    error,
                }
            })
            .collect())
    }

    /// Opens an authenticated OBP connection to `device_id` over the mesh.
    pub async fn connect_device(
        &self,
        device_id: &str,
        options: MeshConnectOptions,
    ) -> Result<MeshObpConnection, String> {
        use crate::api::account_directory::NasScope;
        let scope = NasScope::current();
        let generation = self
            .dial_generation(device_id)
            .ok_or_else(|| format!("mesh_revoked: NAS revoked device {device_id}"))?;
        check_nas_target(device_id).await?;
        let dialer = self.dialer().await?;
        // Use the same Link snapshot that wakes the peer pool. The desktop
        // publishes its UI copy after reconciling the listener.
        let mut status = self.link.status();
        let needs_refresh = status.virtual_ip.is_none()
            || status.peer(device_id).is_none_or(|peer| {
                peer.virtual_ip.is_empty()
                    || status.virtual_ip.as_deref() == Some(peer.virtual_ip.as_str())
            });
        if needs_refresh {
            status = self.refresh().await;
        }
        let peer = status.peer(device_id).ok_or_else(|| {
            format!("mesh_unreachable: device {device_id} is not in the account mesh right now")
        })?;
        if peer.role.is_controller() {
            return Err(controller_refusal(device_id));
        }
        let virtual_ip: Ipv4Addr = peer
            .virtual_ip
            .parse()
            .map_err(|_| format!("device {device_id} has no mesh address yet"))?;
        if status.virtual_ip.as_deref() == Some(peer.virtual_ip.as_str()) {
            return Err(format!(
                "mesh_unreachable: device {device_id} shares this device's mesh address while the mesh resolves the conflict; retry in a few seconds"
            ));
        }
        let port = lock(&self.probes)
            .get(device_id)
            .filter(|entry| entry.virtual_ip == peer.virtual_ip)
            .and_then(|entry| entry.result.as_ref().ok().map(|(port, _)| *port));
        let target = MeshTarget {
            device_id: device_id.to_string(),
            virtual_ip,
            port,
        };
        let result = match dialer.connect(&target, options.clone()).await {
            Ok(connection) => Ok(connection),
            Err(error)
                if port.is_some()
                    && self.dial_generation(device_id) == Some(generation)
                    && NasScope::current() == scope =>
            {
                lock(&self.probes).remove(device_id);
                dialer
                    .connect(
                        &MeshTarget {
                            port: None,
                            ..target
                        },
                        options,
                    )
                    .await
                    .map_err(|_| error)
            }
            Err(error) => Err(error),
        };
        let connection = result?;
        if self.dial_generation(device_id) != Some(generation)
            || nas_retired()
            || NasScope::current() != scope
        {
            connection.request_close();
            return Err("mesh_revoked: device or local NAS authorization changed".to_string());
        }
        Ok(connection)
    }

    /// Opens an OBP connection to the account's cloud node (`cloud-…`) at
    /// `wss://<account server>/agent/obp` over the end-to-end channel, with
    /// this device's account-device proof. The cloud node is not on the
    /// device network; only the account session is needed.
    pub async fn connect_cloud_node(
        &self,
        device_id: &str,
        options: MeshConnectOptions,
    ) -> Result<MeshObpConnection, String> {
        let account = self
            .serving
            .lock()
            .await
            .clone()
            .ok_or_else(|| "mesh_signed_out: sign in to reach Super Agent".to_string())?;
        let url = openbitfun_obp::client::cloud::cloud_node_url(
            &crate::api::account_directory::directory_url(),
        )
        .or_else(|| {
            (option_env!("JBOTS_SERVICES") != Some("1"))
                .then(|| openbitfun_obp::client::cloud::DEFAULT_CLOUD_NODE_URL.to_string())
        })
        .ok_or_else(|| "Cloud directory is disabled.".to_string())?;
        openbitfun_obp::client::cloud::CloudNodeConnector::new(
            openbitfun_obp::client::cloud::WssCloudStream::new(url),
            Arc::new(AccountMeshAuthority { account }),
            openbitfun_obp::client::default_client_name(),
        )
        .connect(device_id, options)
        .await
    }

    /// What `device_id` advertises on its OBP mesh listener, for transport
    /// selection (`mesh::route`): `None` when this host's mesh is not running
    /// or the device is not in the account mesh (an older device that never
    /// joins it, or one that is offline); `Some(Err)` for a mesh device whose
    /// listener did not answer. Probes are cached like `mesh_list_devices`.
    pub async fn device_capabilities(
        &self,
        device_id: &str,
    ) -> Option<Result<Vec<String>, String>> {
        if let Err(error) = check_nas_target(device_id).await {
            return Some(Err(error));
        }
        let dialer = self.dialer().await.ok()?;
        let mut status = self.status();
        if status.peer(device_id).is_none() {
            status = self.refresh().await;
        }
        let peer = status.peer(device_id)?;
        if peer.role.is_controller() {
            return Some(Err(controller_refusal(device_id)));
        }
        if status.virtual_ip.as_deref() == Some(peer.virtual_ip.as_str()) {
            return Some(Err(format!(
                "mesh_unreachable: device {device_id} shares this device's mesh address while the mesh resolves the conflict; retry in a few seconds"
            )));
        }
        let Ok(virtual_ip) = peer.virtual_ip.parse::<Ipv4Addr>() else {
            return Some(Err(format!(
                "mesh_unreachable: device {device_id} has no mesh address yet"
            )));
        };
        Some(
            self.probe(&dialer, device_id, virtual_ip)
                .await
                .result
                .map(|(_, info)| info.capabilities),
        )
    }
}

/// Why a controller (phone app, browser session) cannot be driven.
fn controller_refusal(device_id: &str) -> String {
    format!(
        "mesh_controller: {device_id} is a controller (phone app or browser) and serves no backend"
    )
}

/// Starts Link for the native host (unless `OPENBITFUN_MESH=off`): it joins
/// the account's network on sign-in and leaves it on sign-out.
pub fn start_for_native_host(data_dir: &Path) {
    if openbitfun_link::session::disabled_by_environment() {
        log::info!("Device network disabled by OPENBITFUN_MESH");
        return;
    }
    let account_session = Arc::new(DesktopAccountSession::default());
    let link = Link::start(
        LinkOptions::from_environment(data_dir.join("mesh"), crate::VERSION),
        account_session.clone(),
    );
    let runtime = MeshRuntime::new(
        link,
        account_session,
        crate::backend_protocol::ws::global_server(),
    );
    if RUNTIME.set(Arc::clone(&runtime)).is_err() {
        log::warn!("Device network runtime was already started in this process");
        return;
    }
    // Detached dispatch and IM bots reach new account devices over Link.
    openbitfun_services_integrations::remote_connect::mesh_route::install_mesh_route(
        route::DesktopMeshRoute::global(),
    );
    tokio::spawn(runtime.run());
}

/// Leaves the network (backend shutdown); waits up to a few seconds.
pub async fn shutdown_global() {
    let Some(runtime) = RUNTIME.get() else {
        crate::fleet::shutdown();
        return;
    };
    crate::fleet::shutdown();
    crate::api::account_settings_sync_api::detach_replica();
    route::DesktopMeshRoute::global().clear();
    peer_link::shutdown_global().await;
    if let Some(server) = &runtime.obp {
        server.stop_mesh();
    }
    let _ = tokio::time::timeout(Duration::from_secs(8), runtime.link.shutdown()).await;
    crate::api::remote_connect_api::release_device_routing_claim();
}

/// Opens an authenticated OBP connection to another device of the signed-in
/// account over the mesh (scope `account-device` on that device).
pub async fn connect_device(
    device_id: &str,
    options: MeshConnectOptions,
) -> Result<MeshObpConnection, String> {
    global()
        .ok_or_else(|| {
            "mesh_unavailable: this host does not run the device mesh (native desktop app only)"
                .to_string()
        })?
        .connect_device(device_id, options)
        .await
}

/// [`MeshRuntime::connect_cloud_node`] of this process.
pub async fn connect_cloud_node(
    device_id: &str,
    options: MeshConnectOptions,
) -> Result<MeshObpConnection, String> {
    global()
        .ok_or_else(|| {
            "mesh_unavailable: this host does not run the device mesh (native desktop app only)"
                .to_string()
        })?
        .connect_cloud_node(device_id, options)
        .await
}
