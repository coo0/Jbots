//! NAS-specific account continuity and peer revocation inside the mesh host.
use super::{lock, peer_link, route, AccountKey, DesktopAccountSession, MeshRuntime};
use openbitfun_link::session::AccountIdentity;
use std::collections::{HashMap, HashSet};

impl DesktopAccountSession {
    pub(super) fn remember_nas(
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

#[derive(Default)]
pub(super) struct RevokedPeers {
    account: Option<(crate::api::account_directory::NasScope, String)>,
    ids: HashSet<String>,
    generations: HashMap<String, u64>,
}

impl RevokedPeers {
    pub(super) fn replace(&mut self, ids: HashSet<String>) -> (Vec<String>, Vec<String>) {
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
    pub(super) fn dial_generation(&self, device_id: &str) -> Option<u64> {
        (!self.ids.contains(device_id))
            .then(|| self.generations.get(device_id).copied().unwrap_or_default())
    }
}

impl MeshRuntime {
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

    pub(super) fn is_revoked(&self, device_id: &str) -> bool {
        self.dial_generation(device_id).is_none()
    }

    pub(super) fn dial_generation(&self, device_id: &str) -> Option<u64> {
        lock(&self.revoked_peers).dial_generation(device_id)
    }

    pub(super) fn reset_peer_revocations_for(&self, account: &AccountKey) {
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
}
