//! NAS identity lifetime, presence and enrollment monitoring.
use crate::api::account_directory::{current_sessions, with_directory_session};
use crate::api::remote_connect_api;
use openbitfun_services_core::tls_provider::{nas_endpoint, NasEndpoint};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;

static HEARTBEAT_WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();
static ENROLLMENT_WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

// Identity publication and destructive effects of a NAS observation share
// this boundary. Network polling does not hold the lock.
static IDENTITY_TRANSITION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) async fn identity_transition() -> Option<tokio::sync::MutexGuard<'static, ()>> {
    if crate::jbots::enabled() {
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
        if !current_sessions().is_nas_bound() {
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
    let generation = remote_connect_api::account_context_generation();
    remote_connect_api::reconcile_nas_sign_out(generation).await;
    true
}

pub(crate) fn wake_heartbeat() {
    if crate::jbots::enabled() {
        HEARTBEAT_WAKE.notify_one();
    }
}

/// Keep directory presence alive even if this desktop is not serving OBP.
/// One writer serializes reports so a toggle cannot be overwritten by a
/// concurrent periodic heartbeat.
pub(crate) fn start_heartbeat() {
    if !crate::jbots::enabled() {
        return;
    }
    tokio::spawn(async {
        loop {
            if let Some(scope) = NasScope::current() {
                let result = with_directory_session(|session, url| async move {
                    use openbitfun_services_integrations::remote_connect::{
                        account::AccountClient, device,
                    };
                    AccountClient::with_client_version(crate::VERSION)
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
                    if let Some(app) = remote_connect_api::account_app_handle() {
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
