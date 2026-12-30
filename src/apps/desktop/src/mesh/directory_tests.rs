//! The device network's account authority reads the new-version account
//! directory session, never the legacy relay account context.

use std::sync::Arc;

use async_trait::async_trait;
use openbitfun_obp::MeshAuthority;
use openbitfun_relay_service::{build_relay_router, db, MemoryAssetStore};
use openbitfun_services_integrations::remote_connect::account::AccountSession;
use openbitfun_services_integrations::remote_connect::device_crypto;
use openbitfun_services_integrations::remote_connect::directory_session::{
    DirectoryLogin, DirectorySessions,
};
use openbitfun_services_integrations::remote_connect::DeviceIdentity;

use super::{AccountKey, AccountMeshAuthority};

const LOCAL: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const PEER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

/// Signs in with a session issued by the local directory (the identity
/// exchange itself is the directory's `/api/auth/login`, covered there).
struct IssuedLogin(AccountSession);

#[async_trait]
impl DirectoryLogin for IssuedLogin {
    async fn login(&self, _url: &str, _device: &DeviceIdentity) -> anyhow::Result<AccountSession> {
        Ok(self.0.clone())
    }
    async fn revoke(&self, _url: &str, _session: &AccountSession) {}
    async fn ensure(&self, _url: &str) -> anyhow::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn pair_keys_and_kinds_come_from_the_directory_session() {
    let database = Arc::new(db::connect(":memory:").await.unwrap());
    db::UserRow::upsert_verified(&database, "42", "directory-test")
        .await
        .unwrap();
    let local_secret = device_crypto::generate_secret();
    let peer_secret = device_crypto::generate_secret();
    for (id, kind, secret) in [
        (LOCAL, "desktop", &local_secret),
        (PEER, "cli", &peer_secret),
    ] {
        db::DeviceRow::upsert(
            &database,
            id,
            "42",
            id,
            Some(kind),
            Some(&device_crypto::public_key_base64(secret)),
        )
        .await
        .unwrap();
    }
    let token = db::AuthToken::create(&database, "42", LOCAL).await.unwrap();

    // The directory under its path prefix, as `super.openbitfun.com/directory`.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = axum::Router::new().nest(
        "/directory",
        build_relay_router(
            Arc::new(MemoryAssetStore::new()),
            std::time::Instant::now(),
            database.clone(),
            env!("CARGO_PKG_VERSION"),
        ),
    );
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });

    let sessions = Arc::new(DirectorySessions::new(
        format!("http://127.0.0.1:{port}/directory"),
        Arc::new(IssuedLogin(AccountSession::new(
            token.token,
            "42".into(),
            local_secret,
        ))),
    ));
    sessions
        .context(&DeviceIdentity {
            device_id: LOCAL.into(),
            device_name: "Local".into(),
            mac_address: "00:00:00:00:00:01".into(),
        })
        .await
        .unwrap();
    crate::api::account_directory::install_for_test(sessions);
    assert_eq!(
        crate::api::remote_connect_api::registration_url().unwrap(),
        format!("http://127.0.0.1:{port}/directory")
    );

    // No legacy relay is configured or reachable in this process for this
    // account: the authority must not need one.
    let authority = AccountMeshAuthority {
        account: AccountKey {
            user_id: "42".into(),
            device_id: LOCAL.into(),
            nas_scope: None,
        },
    };
    let key = authority.pair_key(PEER).await.unwrap();
    let expected = device_crypto::derive_message_key(
        &local_secret,
        &openbitfun_services_integrations::remote_connect::encryption::parse_public_key(
            &device_crypto::public_key_base64(&peer_secret),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(key, expected);
    assert_eq!(
        authority.device_kind(PEER).await.unwrap().as_deref(),
        Some("cli")
    );
    // A device of another account is not resolved.
    let other = AccountMeshAuthority {
        account: AccountKey {
            user_id: "43".into(),
            device_id: LOCAL.into(),
            nas_scope: None,
        },
    };
    assert!(other.pair_key(PEER).await.is_err());
    // The cloud node endpoint follows the directory, not the legacy relay.
    assert_eq!(
        openbitfun_obp::client::cloud::cloud_node_url(
            &crate::api::account_directory::directory_url()
        )
        .as_deref(),
        Some(format!("ws://127.0.0.1:{port}/agent/obp").as_str())
    );
    // Device rename uses the 2.0 directory session (never needing the legacy relay context)
    // and persists aliases for both peer and local devices.
    crate::api::remote_connect_api::account_update_device_alias(
        crate::api::remote_connect_api::AccountUpdateDeviceAliasRequest {
            device_id: PEER.into(),
            device_alias: Some("Build Box".into()),
        },
    )
    .await
    .unwrap();
    crate::api::remote_connect_api::account_update_device_alias(
        crate::api::remote_connect_api::AccountUpdateDeviceAliasRequest {
            device_id: LOCAL.into(),
            device_alias: Some("Work Mac".into()),
        },
    )
    .await
    .unwrap();
    let rows = db::DeviceRow::list_by_user(&database, "42").await.unwrap();
    let alias_of = |id: &str| {
        rows.iter()
            .find(|r| r.device_id == id)
            .and_then(|r| r.device_alias.as_deref())
    };
    assert_eq!(alias_of(PEER), Some("Build Box"));
    assert_eq!(alias_of(LOCAL), Some("Work Mac"));
    server.abort();
}

#[test]
fn nas_identity_survives_temporary_failure_only_in_the_same_scope() {
    use crate::api::account_directory::NasScope;
    use crate::mesh::DesktopAccountSession;
    use openbitfun_link::session::AccountIdentity;

    let state = DesktopAccountSession::default();
    let account = AccountIdentity {
        user_id: "account".into(),
        device_id: LOCAL.into(),
    };
    let scale = NasScope::fixture("https://nas.example", 1);
    assert_eq!(
        state.remember_nas(scale.clone(), Ok(Some(account.clone())), false),
        Some(account.clone())
    );
    assert_eq!(
        state.remember_nas(scale.clone(), Err(()), false),
        Some(account)
    );
    assert_eq!(
        state.remember_nas(NasScope::fixture("https://nas.example", 2), Err(()), false),
        None
    );
    assert_eq!(
        state.remember_nas(
            NasScope::fixture("https://other.example", 1),
            Err(()),
            false
        ),
        None
    );
    assert_eq!(state.remember_nas(scale.clone(), Err(()), true), None);
    assert_eq!(state.remember_nas(scale, Err(()), false), None);
}

#[test]
fn nas_revocation_snapshot_applies_only_changes_and_releases_reenrollment() {
    use crate::mesh::RevokedPeers;

    let mut peers = RevokedPeers::default();
    let old_dial = peers.dial_generation(PEER).unwrap();
    let other_dial = peers.dial_generation(LOCAL).unwrap();
    let ids = [PEER.to_string()].into_iter().collect();
    assert_eq!(peers.replace(ids), (vec![PEER.to_string()], vec![]));
    assert_eq!(peers.dial_generation(PEER), None);
    assert_eq!(
        peers.replace([PEER.to_string()].into_iter().collect()),
        (vec![], vec![])
    );
    assert_eq!(
        peers.replace(Default::default()),
        (vec![], vec![PEER.to_string()])
    );
    let restored_dial = peers.dial_generation(PEER).unwrap();
    assert_ne!(restored_dial, old_dial);
    assert_eq!(peers.dial_generation(LOCAL), Some(other_dial));
}

#[test]
fn nas_control_targets_require_online_compatible_desktop_and_explicit_consent() {
    let mut peer: super::DeviceInfo = serde_json::from_value(serde_json::json!({
        "device_id": PEER, "device_name": "same name", "device_kind": "desktop",
        "online": false, "directory_online": true, "remote_control_allowed": true,
        "compatible": true
    }))
    .unwrap();
    assert!(super::nas_control_target(&peer));
    peer.online = true; // A legacy socket cannot replace NAS presence.
    for value in [None, Some(false)] {
        peer.directory_online = value;
        assert!(!super::nas_control_target(&peer));
        peer.directory_online = Some(true);
        peer.remote_control_allowed = value;
        assert!(!super::nas_control_target(&peer));
        peer.remote_control_allowed = Some(true);
    }
    peer.compatible = Some(false);
    assert!(!super::nas_control_target(&peer));
    peer.compatible = Some(true);
    for kind in [
        None,
        Some("mobile"),
        Some("watch"),
        Some("cli"),
        Some("cloud_agent"),
    ] {
        peer.device_kind = kind.map(str::to_owned);
        assert!(!super::nas_control_target(&peer));
    }
    peer.device_kind = Some("desktop".into());
    assert!(super::nas_control_target(&peer));
}

#[test]
fn desktop_owner_is_stable_across_route_changes_but_ends_on_replacement() {
    use super::{desktop_owner_retired, MeshState::*};
    let account = |user: &str, device: &str| AccountKey {
        user_id: user.into(),
        device_id: device.into(),
        nas_scope: None,
    };
    let a = account("one", "here");
    let b = account("two", "here");
    let c = account("two", "new");
    let mut owner = None;
    for _ in 0..2 {
        assert!(!desktop_owner_retired(&mut owner, Running, Some(&a)));
        assert!(!desktop_owner_retired(&mut owner, Restarting, None));
        assert!(!desktop_owner_retired(&mut owner, Starting, None));
    }
    assert!(desktop_owner_retired(&mut owner, Running, Some(&b)));
    assert!(desktop_owner_retired(&mut owner, Running, Some(&c)));
    assert!(desktop_owner_retired(&mut owner, SignedOut, None));
    assert!(!desktop_owner_retired(&mut owner, SignedOut, None));
    assert!(!desktop_owner_retired(&mut owner, Running, Some(&a)));
    assert!(desktop_owner_retired(&mut owner, Stopped, None));
}

#[test]
fn desktop_owner_rejects_only_the_active_identity_and_device() {
    use super::{rejection_matches, AccountIdentity};
    let key = AccountKey {
        user_id: "a".into(),
        device_id: LOCAL.into(),
        nas_scope: None,
    };
    for (user, device, matches) in [("a", LOCAL, true), ("b", LOCAL, false), ("a", PEER, false)] {
        let rejected = AccountIdentity {
            user_id: user.into(),
            device_id: device.into(),
        };
        assert_eq!(rejection_matches(Some(&key), &rejected), matches);
        assert!(!rejection_matches(None, &rejected));
    }
}
