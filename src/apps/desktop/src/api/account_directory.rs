//! This desktop's session in the new-version account directory
//! (`openbitfun_services_integrations::remote_connect::directory_session`).
//!
//! The device network (pair keys, row kinds, device names), the fleet
//! directory and the cloud node read it; none of them reads the legacy relay
//! account context (`remote_connect_api::read_account_context`), which stays
//! for the legacy paths that serve older clients. The session comes from the
//! account identity alone, so it works while the legacy relay is unreachable.

use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use openbitfun_services_core::tls_provider::{nas_endpoint, NasEndpoint};

use openbitfun_services_integrations::remote_connect::account::AccountSession;
use openbitfun_services_integrations::remote_connect::directory_session::DirectorySessions;
use openbitfun_services_integrations::remote_connect::DeviceIdentity;

static SESSIONS: OnceLock<RwLock<Arc<DirectorySessions>>> = OnceLock::new();
static HEARTBEAT_WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();
static ENROLLMENT_WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

// Identity publication and destructive effects of a NAS observation share
// this boundary. Network polling does not hold the lock.
static IDENTITY_TRANSITION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) async fn identity_transition() -> Option<tokio::sync::MutexGuard<'static, ()>> {
    if option_env!("JBOTS_SERVICES") == Some("1") {
        Some(IDENTITY_TRANSITION.lock().await)
    } else {
        None
    }
}
static IDENTITY_EPOCH: AtomicU64 = AtomicU64::new(0);
static RETIRED_NAS: RwLock<Option<NasScope>> = RwLock::new(None);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NasScope {
    endpoint: NasEndpoint,
    epoch: u64,
}

impl NasScope {
    #[cfg(test)]
    pub(crate) fn fixture(origin: &str, epoch: u64) -> Self {
        Self {
            endpoint: NasEndpoint {
                origin: origin.into(),
                cert: vec![],
            },
            epoch,
        }
    }

    pub(crate) fn current() -> Option<Self> {
        if !sessions().is_nas_bound() {
            return None;
        }
        Some(Self {
            endpoint: nas_endpoint()?,
            epoch: IDENTITY_EPOCH.load(Ordering::Acquire),
        })
    }

    pub(crate) fn is_current(&self) -> bool {
        Self::current().as_ref() == Some(self)
    }

    pub(crate) fn is_same_endpoint(&self) -> bool {
        Self::current().is_some_and(|scope| scope.endpoint == self.endpoint)
    }

    pub(crate) fn is_retired(&self) -> bool {
        RETIRED_NAS
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            == Some(self)
    }
}

// Call after committing identity credentials while holding IDENTITY_TRANSITION.
pub(crate) fn identity_changed() {
    IDENTITY_EPOCH.fetch_add(1, Ordering::AcqRel);
    ENROLLMENT_WAKE.notify_one();
    wake_heartbeat();
    if let Some(mesh) = crate::mesh::global() {
        mesh.wake();
    }
}

/// A directory error alone is not revocation: a directory 401 can renew just
/// that token, and a transport failure leaves identity credentials intact.
pub(crate) async fn confirmed_nas_sign_out(scope: &NasScope) -> bool {
    let _transition = IDENTITY_TRANSITION.lock().await;
    if !scope.is_current()
        || !openbitfun_services_integrations::account_identity::nas_signed_out().await
        || !scope.is_current()
    {
        return false;
    }
    if !scope.is_retired() {
        *RETIRED_NAS.write().unwrap_or_else(|p| p.into_inner()) = Some(scope.clone());
        ENROLLMENT_WAKE.notify_one();
        if let Some(mesh) = crate::mesh::global() {
            mesh.retire_nas().await;
        }
    }
    let generation = super::remote_connect_api::account_context_generation();
    super::remote_connect_api::reconcile_nas_sign_out(generation).await;
    true
}

pub(crate) fn wake_heartbeat() {
    if option_env!("JBOTS_SERVICES") == Some("1") {
        HEARTBEAT_WAKE.notify_one();
    }
}

/// Keep directory presence alive even if this desktop is not serving OBP.
/// One writer serializes reports so a toggle cannot be overwritten by a
/// concurrent periodic heartbeat.
pub(crate) fn start_heartbeat() {
    if option_env!("JBOTS_SERVICES") != Some("1") {
        return;
    }
    tokio::spawn(async {
        loop {
            if let Some(scope) = NasScope::current() {
                let result = with_directory_session(|session, url| async move {
                    use openbitfun_services_integrations::remote_connect::{
                        account::AccountClient, device,
                    };
                    AccountClient::new()
                        .report_directory_presence(
                            &url,
                            &session,
                            device::remote_control_allowed().ok(),
                        )
                        .await
                        .map_err(|error| error.to_string())
                })
                .await;
                if let Err(error) = result {
                    log::debug!("NAS device heartbeat unavailable: {error}");
                }
                if scope.is_current() {
                    if let Some(app) = super::remote_connect_api::account_app_handle() {
                        let _ = app.emit("account://directory-presence-changed", ());
                    }
                }
            }
            tokio::select! {
                _ = HEARTBEAT_WAKE.notified() => {},
                _ = tokio::time::sleep(std::time::Duration::from_secs(60)) => {},
            }
        }
    });
    tokio::spawn(watch_nas_revocations());
}

async fn watch_nas_revocations() {
    use openbitfun_services_integrations::remote_connect::account::AccountClient;
    use std::time::Duration;

    const RETRY_MIN: Duration = Duration::from_secs(2);
    const RETRY_MAX: Duration = Duration::from_secs(30);
    let mut retry = RETRY_MIN;
    let mut cursor: Option<(NasScope, String, String)> = None;
    loop {
        let mut wait = Duration::from_secs(5);
        if let Some(scope) = NasScope::current().filter(|scope| !scope.is_retired()) {
            let request = with_directory_session(|session, url| {
                let revision = cursor.as_ref().and_then(|(previous, account, revision)| {
                    (previous == &scope && account == &session.user_id).then(|| revision.clone())
                });
                async move {
                    let snapshot = AccountClient::new()
                        .watch_nas_enrollments(&url, &session, revision.as_deref())
                        .await
                        .map_err(|error| error.to_string())?;
                    Ok((session, url, snapshot))
                }
            });
            let result = tokio::select! {
                biased;
                _ = ENROLLMENT_WAKE.notified() => {
                    retry = RETRY_MIN;
                    continue;
                }
                result = request => result,
            };
            if result.is_ok() {
                retry = RETRY_MIN;
            }
            match result {
                Ok((session, url, Some((revision, ids)))) => {
                    let _transition = IDENTITY_TRANSITION.lock().await;
                    if scope.is_current() {
                        if let Some(mesh) = crate::mesh::global() {
                            let account = session.user_id.clone();
                            if mesh
                                .apply_nas_revocations(
                                    scope.clone(),
                                    session,
                                    &url,
                                    ids.into_iter().collect(),
                                )
                                .await
                            {
                                cursor = Some((scope, account, revision));
                                // The server long-polls once a cursor is installed.
                                wait = Duration::from_secs(1);
                            }
                        }
                    }
                }
                Ok((_, _, None)) => wait = Duration::from_secs(60),
                Err(error) => {
                    log::debug!("NAS device revocation watch unavailable: {error}");
                    confirmed_nas_sign_out(&scope).await;
                    wait = retry;
                    retry = (retry * 2).min(RETRY_MAX);
                }
            }
        }
        tokio::select! {
            _ = ENROLLMENT_WAKE.notified() => {},
            _ = tokio::time::sleep(wait) => {},
        }
    }
}

fn slot() -> &'static RwLock<Arc<DirectorySessions>> {
    SESSIONS.get_or_init(|| RwLock::new(Arc::new(DirectorySessions::from_environment(false))))
}

fn sessions() -> Arc<DirectorySessions> {
    Arc::clone(
        &slot()
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
    )
}

/// The process's directory sessions now (account settings sync reads them on
/// every call, so a replacement is picked up).
pub(crate) fn current_sessions() -> Arc<DirectorySessions> {
    sessions()
}

/// Replaces the process's directory sessions (tests drive a local directory).
#[cfg(test)]
pub(crate) fn install_for_test(replacement: Arc<DirectorySessions>) {
    *slot()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = replacement;
}

/// The directory base URL new-version paths join their API paths on.
pub(crate) fn directory_url() -> String {
    sessions().current_url()
}

fn device_identity() -> Result<DeviceIdentity, String> {
    DeviceIdentity::from_current_machine().map_err(|error| format!("detect device: {error}"))
}

/// The directory session and URL, signing in from the account identity when
/// there is none yet.
pub(crate) async fn read_directory_context() -> Result<(AccountSession, String), String> {
    let device = device_identity()?;
    sessions()
        .context(&device)
        .await
        .map_err(|error| format!("account directory unavailable: {error}"))
}

/// Runs `call` with the directory session; a 401 signs in again once.
pub(crate) async fn with_directory_session<T, F, Fut>(call: F) -> Result<T, String>
where
    F: Fn(AccountSession, String) -> Fut,
    Fut: Future<Output = Result<T, String>>,
{
    let device = device_identity()?;
    sessions()
        .with_session(&device, |session, url| {
            let result = call(session, url);
            async move { result.await.map_err(anyhow::Error::msg) }
        })
        .await
        .map_err(|error| error.to_string())
}

/// Whether this process currently holds a cached 2.0 account directory session.
pub(crate) async fn has_cached_directory_session() -> bool {
    sessions().cached().await.is_some()
}

/// After the account identity signed in: retire any earlier session (it may
/// belong to another account), sign in to the directory and wake the device
/// network. Never blocks the caller.
pub(crate) fn signed_in() {
    wake_heartbeat();
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    if let Some(mesh) = crate::mesh::global() {
        mesh.invalidate_directory_cache();
        mesh.wake();
    }
    handle.spawn(async {
        let sessions = sessions();
        // The NAS directory checks the identity when opening a context. A
        // delayed callback must not revoke a newer account's valid session.
        if !sessions.is_nas_bound() {
            sessions.sign_out().await;
        }
        match read_directory_context().await {
            Ok(_) => {
                super::remote_connect_api::sync_device_routing_claim().await;
                super::remote_connect_api::restore_saved_bots().await;
                if let Some(mesh) = crate::mesh::global() {
                    mesh.wake();
                }
            }
            Err(error) => {
                super::remote_connect_api::sync_device_routing_claim().await;
                log::warn!("Account directory sign-in failed: {error}");
            }
        }
        // Account settings sync follows the account's replica.
        crate::api::account_settings_sync_api::signed_in();
    });
}

/// The legacy account context moved to `account_id`: a directory session of
/// another account is revoked.
pub(crate) async fn retire_other_account(account_id: &str) {
    let sessions = sessions();
    // An older compatibility login can finish after another NAS sign-in.
    // Do not use its account ID to retire the identity-scoped cache.
    if !sessions.is_nas_bound() {
        sessions.retire_other_account(account_id).await;
    }
}

/// Sign-out: revoke and forget the directory session, then let the device
/// network notice.
pub(crate) async fn sign_out() {
    if let Some(mesh) = crate::mesh::global() {
        mesh.invalidate_directory_cache();
    }
    sessions().sign_out().await;
    super::remote_connect_api::sync_device_routing_claim().await;
    crate::api::account_settings_sync_api::signed_out();
    if let Some(mesh) = crate::mesh::global() {
        mesh.wake();
    }
}
