//! NAS compatibility login uses the host's generation-fenced account state.
use super::{
    account_context_is_current, emit_account_event, invalidate_local_account_session_if_current,
    read_account_context_for_generation, release_device_routing_claim, AccountHint,
};
use crate::api::{account_directory, account_settings_sync_api};

pub(super) fn credential_hint() -> Option<AccountHint> {
    let endpoint = openbitfun_services_core::tls_provider::nas_endpoint()?;
    Some(AccountHint {
        username: String::new(),
        relay_url: endpoint.origin.strip_prefix("https://")?.to_owned(),
    })
}

/// Link's normal directory check also validates NAS identity credentials.
/// When the identity service has retired the pair, the compatibility login
/// must not keep the desktop signed in. Never log out a replacement account.
pub(crate) async fn reconcile_nas_sign_out(generation: u64) {
    if !account_context_is_current(generation)
        || !openbitfun_services_integrations::account_identity::nas_signed_out().await
        || !account_context_is_current(generation)
    {
        return;
    }
    if let Ok((session, url)) = read_account_context_for_generation(generation).await {
        if url == account_directory::directory_url()
            && invalidate_local_account_session_if_current(
                generation,
                &session.token,
                "NAS identity signed out",
            )
            .await
        {
            account_settings_sync_api::signed_out();
        }
    } else if account_context_is_current(generation)
        && account_settings_sync_api::signed_out_if_active()
    {
        // A successful identity sign-in need not have a compatibility login.
        release_device_routing_claim();
        emit_account_event(
            "account-identity-changed",
            serde_json::json!({ "status": "signed-out" }),
        );
    }
}
