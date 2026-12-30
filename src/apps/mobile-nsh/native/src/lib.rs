//! `openbitfun/mobile`: the native module of the NSH phone app.
//!
//! The phone app is the same NSH UI (`src/nsh-ui`) as the desktop, connected
//! to a device's backend instead of a backend of its own. This module is the
//! phone's transport and identity adapter: email-code sign-in through the
//! account APIs every OpenBitFun device uses, a device key in the platform
//! keystore, OpenBitFun Link joined as a controller node (P2P first, relayed
//! when needed), the account's device list with route status, and OBP
//! connections to devices with the account-device handshake. It serves
//! nothing and holds no product rules.
//!
//! Every function runs its work on the module's own Tokio runtime (Link
//! needs one) and resolves on the engine thread.

mod account;
#[cfg(all(feature = "jbots", target_os = "android"))]
#[path = "jbots/android_alert.rs"]
mod android_alert;
#[cfg(all(feature = "jbots", target_os = "android"))]
#[path = "jbots/android_context.rs"]
mod android_context;
#[cfg(all(feature = "jbots", target_os = "android"))]
#[path = "jbots/android_update.rs"]
mod android_update;
mod controller;
mod crypto;
mod device;
mod keystore;
#[cfg(target_os = "android")]
mod keystore_android;
mod logging;
#[cfg(feature = "jbots")]
#[path = "jbots/nas.rs"]
mod nas;
#[cfg(all(test, feature = "jbots"))]
use nas as account_identity;
mod obp;
mod share_file;
mod tcp_tunnel;

use std::future::Future;
use std::sync::{Arc, OnceLock};

use nsh_core::prelude::*;

use controller::{Config, Controller as Inner};

// Shared NAS bootstrap fixtures use the same TLS initialization as desktop.
#[cfg(all(test, feature = "jbots"))]
fn reqwest_client_builder() -> reqwest::ClientBuilder {
    openbitfun_services_core::tls_provider::ensure_ring_crypto_provider();
    reqwest::Client::builder()
}

fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("openbitfun-controller")
            .enable_all()
            .build()
            .expect("the controller runtime starts")
    })
}

/// Runs `work` on the controller runtime and waits for it without blocking
/// the engine thread.
async fn run<T, F>(work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: Future<Output = Result<T, String>> + Send + 'static,
{
    let (sender, receiver) = tokio::sync::oneshot::channel();
    runtime().spawn(async move {
        let _ = sender.send(work.await);
    });
    receiver
        .await
        .map_err(|_| "the controller stopped during the call".to_string())?
}

#[cfg(not(feature = "jbots"))]
static CONTROLLER: OnceLock<Result<Arc<Inner>, String>> = OnceLock::new();

#[cfg(not(feature = "jbots"))]
fn controller() -> Result<Arc<Inner>, String> {
    CONTROLLER.get_or_init(start_controller).clone()
}

// A locked keystore is temporary. Serialize startup, but cache only success.
#[cfg(feature = "jbots")]
static CONTROLLER: std::sync::Mutex<Option<Arc<Inner>>> = std::sync::Mutex::new(None);

#[cfg(feature = "jbots")]
fn controller() -> Result<Arc<Inner>, String> {
    let mut slot = CONTROLLER.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(controller) = slot.as_ref() {
        return Ok(controller.clone());
    }
    let controller = start_controller()?;
    *slot = Some(controller.clone());
    Ok(controller)
}

fn start_controller() -> Result<Arc<Inner>, String> {
    logging::init();
    let data_dir = data_dir().ok_or_else(|| {
        "unsupported: this host keeps no app data (the browser connects through the gateway)"
            .to_string()
    })?;
    let store = keystore::platform_store(&data_dir);
    let _entered = runtime().enter();
    Inner::start(Config::from_environment(data_dir), store)
}

/// The codes the UI's controller port rejects with.
const PORT_CODES: [&str; 8] = [
    "invalid_email",
    "invalid_code",
    "rate_limited",
    "signed_out",
    "unreachable",
    "unsupported",
    "unavailable",
    "network",
];

/// A port-level failure as `<code>: <sentence>` with one of [`PORT_CODES`]:
/// Link's `mesh_*` reasons become `signed_out` / `unreachable` /
/// `unsupported`, anything else `unavailable`.
fn port_error(error: String) -> String {
    let (prefix, rest) = error.split_once(": ").unwrap_or(("", error.as_str()));
    if PORT_CODES.contains(&prefix) {
        return error;
    }
    let code = match prefix {
        "mesh_signed_out" => "signed_out",
        "mesh_unreachable" | "mesh_unavailable" | "mesh_refused" | "mesh_impostor"
        | "mesh_reconnecting" => "unreachable",
        "mesh_controller" | "mesh_unsupported" => "unsupported",
        _ => return format!("unavailable: {error}"),
    };
    format!("{code}: {rest}")
}

// Mirror UpdateInstaller.prepare. A download may never report an install handoff.
#[cfg(all(feature = "jbots", any(test, target_os = "android")))]
fn android_update_status(install: bool, status: i32) -> Result<&'static str, &'static str> {
    match (install, status) {
        (false, 0) => Ok("ready"),
        (true, 1) => Ok("permission"),
        (true, 2) => Ok("submitted"),
        (_, -1) => Err("package"),
        (_, -2) => Err("signature"),
        (_, -3) => Err("cancelled"),
        (_, -4) => Err("storage"),
        _ => Err("installer"),
    }
}

fn local_update_report(error: Option<String>) -> String {
    serde_json::json!({
        "status": if error.is_some() { "failed" } else { "disabled" },
        "checkedAt": null,
        "version": null,
        "build": null,
        "notes": null,
        "url": null,
        "error": error,
    })
    .to_string()
}

/// The phone's controller: sign-in, the account's devices, connections.
/// Port-level calls reject with `<code>: <sentence>` (`invalid_email`,
/// `invalid_code`, `rate_limited`, `signed_out`, `unreachable`,
/// `unsupported`, `unavailable`, `network`).
#[module]
pub struct Controller;

#[module]
impl Controller {
    /// Whether the app uses only the private NAS binding flow.
    pub fn is_nas_mode() -> bool {
        cfg!(feature = "jbots")
    }

    /// Returns this app's Android package metadata as JSON, or `null` on unsupported hosts.
    pub async fn get_j_bots_installed_app() -> Result<String, String> {
        #[cfg(all(feature = "jbots", target_os = "android"))]
        {
            run(android_update::installed_app()).await
        }
        #[cfg(not(all(feature = "jbots", target_os = "android")))]
        Ok("null".into())
    }

    /// Discovers updates for this Android app only. Returns the report as JSON.
    pub async fn check_j_bots_update(force: bool) -> String {
        #[cfg(all(feature = "jbots", target_os = "android"))]
        {
            run(android_update::check_update(force))
                .await
                .unwrap_or_else(|error| local_update_report(Some(error)))
        }
        #[cfg(not(all(feature = "jbots", target_os = "android")))]
        {
            let _ = force;
            local_update_report(None)
        }
    }

    /// Explicit local download or installation. Only the signed catalog supplies the URL.
    pub async fn prepare_j_bots_update(url: String, install: bool) -> String {
        #[cfg(all(feature = "jbots", target_os = "android"))]
        {
            run(android_update::prepare_update(url, install))
                .await
                .unwrap_or_else(|error| local_update_report(Some(error)))
        }
        #[cfg(not(all(feature = "jbots", target_os = "android")))]
        {
            let _ = (url, install);
            local_update_report(None)
        }
    }

    /// Returns the phone's own automatic update preference.
    pub async fn get_j_bots_auto_check() -> Result<bool, String> {
        #[cfg(all(feature = "jbots", target_os = "android"))]
        {
            run(android_update::auto_check()).await
        }
        #[cfg(not(all(feature = "jbots", target_os = "android")))]
        Ok(false)
    }

    /// Persists the phone's own automatic update preference.
    pub async fn set_j_bots_auto_check(enabled: bool) -> Result<(), String> {
        #[cfg(all(feature = "jbots", target_os = "android"))]
        {
            run(android_update::set_auto_check(enabled)).await
        }
        #[cfg(not(all(feature = "jbots", target_os = "android")))]
        {
            let _ = enabled;
            Err("unsupported: Android update preference is not available".into())
        }
    }

    /// Asks Android to post a local notification using the user's channel settings.
    pub async fn show_phone_alert(
        id: String,
        title: String,
        body: String,
        sound: bool,
        vibration: bool,
        foreground: bool,
        channel: String,
    ) -> bool {
        #[cfg(all(feature = "jbots", target_os = "android"))]
        {
            runtime()
                .spawn_blocking(move || {
                    android_alert::show(&id, &title, &body, sound, vibration, foreground, &channel)
                })
                .await
                .unwrap_or(false)
        }
        #[cfg(not(all(feature = "jbots", target_os = "android")))]
        {
            let _ = (id, title, body, sound, vibration, foreground, channel);
            false
        }
    }

    /// Explicit, local-only recovery for a permanently unreadable identity.
    pub async fn recover_nas_identity() -> Result<(), String> {
        #[cfg(all(feature = "jbots", target_os = "android"))]
        {
            let dir = data_dir().ok_or("unsupported: missing app directory")?;
            run(async move {
                let slot = CONTROLLER.lock().unwrap_or_else(|e| e.into_inner());
                if slot.is_some() {
                    return Err("unavailable: controller already started".into());
                }
                keystore_android::recover(&dir)
            })
            .await
            .map_err(port_error)
        }
        #[cfg(not(all(feature = "jbots", target_os = "android")))]
        Err("unsupported: Android recovery is not available".into())
    }

    pub async fn nas_inventory() -> Result<String, String> {
        #[cfg(feature = "jbots")]
        {
            let inner = controller().map_err(port_error)?;
            run(async move { inner.nas_inventory().await.map(|v| v.to_string()) })
                .await
                .map_err(port_error)
        }
        #[cfg(not(feature = "jbots"))]
        Err("unsupported: NAS only".into())
    }

    pub async fn rename_nas(name: String) -> Result<String, String> {
        #[cfg(feature = "jbots")]
        {
            let inner = controller().map_err(port_error)?;
            run(async move { inner.rename_nas(&name).await.map(|v| v.to_string()) })
                .await
                .map_err(port_error)
        }
        #[cfg(not(feature = "jbots"))]
        {
            let _ = name;
            Err("unsupported: NAS only".into())
        }
    }

    /// Bind this phone and return the public account view, never its credentials.
    pub async fn bind_nas(address: String, password: String) -> Result<String, String> {
        #[cfg(feature = "jbots")]
        {
            let inner = controller().map_err(port_error)?;
            run(async move {
                inner
                    .bind_nas(&address, &password)
                    .await
                    .map(|value| value.to_string())
            })
            .await
            .map_err(port_error)
        }
        #[cfg(not(feature = "jbots"))]
        {
            let _ = (address, password);
            Err("unsupported: NAS sign-in is not available".into())
        }
    }

    /// The account this phone is signed in to (JSON `{ accountId, identity, deviceId }`, `identity` the shared projection `{ provider, accountId, displayName, initial }`), or `null`.
    pub async fn restore() -> Result<String, String> {
        let inner = controller().map_err(port_error)?;
        run(async move { Ok(inner.restore().await.to_string()) }).await
    }

    /// Starts GitHub authorization. The transaction secret stays on this phone.
    pub async fn start_github() -> Result<String, String> {
        let inner = controller().map_err(port_error)?;
        run(async move { inner.start_github().await.map(|value| value.to_string()) })
            .await
            .map_err(port_error)
    }

    /// Checks GitHub authorization and registers this phone when approved.
    pub async fn poll_github(transaction_id: String) -> Result<String, String> {
        let inner = controller().map_err(port_error)?;
        run(async move {
            inner
                .poll_github(&transaction_id)
                .await
                .map(|value| value.to_string())
        })
        .await
        .map_err(port_error)
    }

    /// Emails a sign-in code to `email` in `locale`'s language. Resolves with the challenge (JSON `{ challengeId, email, codeLength, retryAfterSeconds, expiresAt }`).
    pub async fn request_code(email: String, locale: Option<String>) -> Result<String, String> {
        let inner = controller().map_err(port_error)?;
        run(async move {
            inner
                .request_code(email, locale.unwrap_or_default())
                .await
                .map(|value| value.to_string())
        })
        .await
        .map_err(port_error)
    }

    /// Checks the emailed code of `challengeId`, registers this phone with the account and joins the account's device network. Resolves with the account (JSON, as `restore()`).
    pub async fn verify_code(challenge_id: String, code: String) -> Result<String, String> {
        let inner = controller().map_err(port_error)?;
        run(async move {
            inner
                .verify_code(challenge_id, code)
                .await
                .map(|value| value.to_string())
        })
        .await
        .map_err(port_error)
    }

    /// Signs out: closes every device connection, leaves the device network and forgets the account on this phone.
    pub async fn sign_out() -> Result<(), String> {
        let inner = controller().map_err(port_error)?;
        run(async move { inner.sign_out().await })
            .await
            .map_err(port_error)
    }

    /// The account's devices this phone may drive (JSON array of `{ deviceId, name, kind, os, model, clientVersion, online, lastSeenAt, connectable, unavailable, route, relayVia, relayViaName, latencyMs }`).
    pub async fn list_devices() -> Result<String, String> {
        let inner = controller().map_err(port_error)?;
        run(async move { inner.list_devices().await.map(|value| value.to_string()) })
            .await
            .map_err(port_error)
    }

    /// Startup list and entry ranking from one Link snapshot (JSON `{ devices, entryCandidates, candidates }`).
    pub async fn opening_devices() -> Result<String, String> {
        let inner = controller().map_err(port_error)?;
        run(async move { inner.opening_devices().await.map(|value| value.to_string()) })
            .await
            .map_err(port_error)
    }

    /// This phone's device network (JSON `{ state, reason, role, virtualIp, natType, relayNodes, updatedAtMs, keyStore }`).
    pub async fn network() -> Result<String, String> {
        let inner = controller().map_err(port_error)?;
        run(async move {
            let mut network = inner.network();
            network["keyStore"] = inner.key_store().into();
            Ok(network.to_string())
        })
        .await
    }

    /// Opens an authenticated OBP connection to the device `deviceId` over the device network; resolves with the connection's handle once the device answered `hello`. `optionsJson` (JSON `{ fleet: { protocol, cursor } }`) makes the hello a fleet hello with that vector cursor; a redial resumes from the cursor of what was delivered since.
    pub async fn connect(device_id: String, options_json: Option<String>) -> Result<u32, String> {
        let inner = controller().map_err(port_error)?;
        let options = controller::ConnectOptions::from_json(options_json.as_deref());
        run(async move { inner.connect(device_id, options).await })
            .await
            .map_err(port_error)
    }

    /// The account's runtime hosts this phone may enter the fleet through, best first (JSON `{ entryCandidates: [deviceId], candidates: [{ deviceId, online, fleetProtocol, fullHost, latencyMs, fleetLoad, version }] }`): online, then `fleet_v1`, then a desktop, then lowest latency, then fewest attached clients, then newest version.
    pub async fn entry_candidates() -> Result<String, String> {
        let inner = controller().map_err(port_error)?;
        run(async move {
            inner
                .entry_candidates()
                .await
                .map(|value| value.to_string())
        })
        .await
        .map_err(port_error)
    }

    /// The device backend of a connection: JSON `{ version, platform, dataDir, scope, capabilities, deviceId }`.
    pub async fn hello(connection: u32) -> Result<String, String> {
        let link = controller()?.device_link(connection)?;
        run(async move { link.hello().await.map(|value| value.to_string()) }).await
    }

    /// Runs one command on the device backend. `argsJson` is the args object the UI's `invoke(command, args)` received; resolves with the JSON of the result, rejects with the backend's own error text.
    pub async fn invoke(
        connection: u32,
        command: String,
        args_json: String,
    ) -> Result<String, String> {
        let link = controller()?.device_link(connection)?;
        run(async move { link.invoke(command, args_json).await }).await
    }

    /// Long poll for the device backend's events: a JSON array of `{ seq, event, payload }` after `afterSeq` (or after the last batch). Rejects when the connection dropped; the next call redials and resumes.
    pub async fn next_events(connection: u32, after_seq: Option<u64>) -> Result<String, String> {
        let link = controller()?.device_link(connection)?;
        run(async move { link.next_events(after_seq).await }).await
    }

    /// Closes a device connection for good.
    pub async fn disconnect(connection: u32) -> Result<(), String> {
        controller()?.disconnect(connection);
        Ok(())
    }

    /// Opens a loopback TCP tunnel (`127.0.0.1:<localPort>`) forwarding to `remotePort`
    /// (restricted to the Remote Desktop Link range `47984..=48175`) on `targetDeviceId`.
    /// Resolves with JSON `{ tunnelId, localPort }`.
    pub async fn open_tcp_tunnel(
        target_device_id: String,
        remote_port: u32,
        _file_session_id: Option<String>,
    ) -> Result<String, String> {
        let inner = controller().map_err(port_error)?;
        let port = u16::try_from(remote_port).map_err(|_| {
            port_error("unsupported: invalid remote desktop tunnel port".to_string())
        })?;
        run(async move {
            inner
                .open_tcp_tunnel(target_device_id, port)
                .await
                .map(|value| value.to_string())
        })
        .await
        .map_err(port_error)
    }

    /// Closes a previously opened Remote Desktop TCP tunnel.
    pub async fn close_tcp_tunnel(tunnel_id: u32) -> Result<(), String> {
        controller()?.close_tcp_tunnel(tunnel_id);
        Ok(())
    }
}

/// The phone's transport and local share-sheet adapters.
#[native_module("openbitfun/mobile")]
fn native(registry: &mut Registry) {
    registry.module::<Controller>();
    registry.class::<share_file::ShareFile>();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_errors_carry_a_port_code() {
        assert_eq!(
            port_error("invalid_code: wrong".into()),
            "invalid_code: wrong"
        );
        assert_eq!(
            port_error("mesh_signed_out: sign in".into()),
            "signed_out: sign in"
        );
        assert_eq!(
            port_error("mesh_unreachable: device x is not on the device network now".into()),
            "unreachable: device x is not on the device network now"
        );
        assert_eq!(
            port_error("mesh_controller: x is a phone".into()),
            "unsupported: x is a phone"
        );
        assert_eq!(port_error("boom".into()), "unavailable: boom");
        assert_eq!(port_error("odd: thing".into()), "unavailable: odd: thing");
    }

    #[test]
    fn module_is_registered() {
        let set = registry();
        let specs = set.module_specs();
        let controller = specs
            .iter()
            .find(|spec| spec.name == "Controller")
            .expect("Controller module missing");
        assert!(controller.functions.iter().any(|function| {
            function.name == "checkJBotsUpdate"
                && function.params.len() == 1
                && function.params[0].0 == "force"
                && !function.params[0].2
        }));
        assert!(controller.functions.iter().any(|function| {
            function.name == "prepareJBotsUpdate"
                && function.params.len() == 2
                && function.params[0].0 == "url"
                && function.params[1].0 == "install"
        }));
        for name in ["getJBotsInstalledApp", "getJBotsAutoCheck"] {
            assert!(controller
                .functions
                .iter()
                .any(|function| function.name == name && function.params.is_empty()));
        }
        assert!(controller.functions.iter().any(|function| {
            function.name == "setJBotsAutoCheck"
                && function.params.len() == 1
                && function.params[0].0 == "enabled"
        }));
    }

    #[cfg(feature = "jbots")]
    #[test]
    fn android_update_status_requires_explicit_install_and_propagates_failures() {
        assert_eq!(android_update_status(false, 0), Ok("ready"));
        assert_eq!(android_update_status(false, 1), Err("installer"));
        assert_eq!(android_update_status(false, 2), Err("installer"));
        assert_eq!(android_update_status(true, 0), Err("installer"));
        assert_eq!(android_update_status(true, 1), Ok("permission"));
        assert_eq!(android_update_status(true, 2), Ok("submitted"));
        assert_eq!(android_update_status(true, -1), Err("package"));
        assert_eq!(android_update_status(true, -2), Err("signature"));
        assert_eq!(android_update_status(true, -3), Err("cancelled"));
        assert_eq!(android_update_status(true, -4), Err("storage"));
        assert_eq!(android_update_status(true, -5), Err("installer"));
    }

    #[test]
    fn local_update_report_matches_the_shared_wire_shape() {
        let disabled: serde_json::Value = serde_json::from_str(&local_update_report(None)).unwrap();
        assert_eq!(
            disabled,
            serde_json::json!({
                "status": "disabled", "checkedAt": null, "version": null,
                "build": null, "notes": null, "url": null, "error": null,
            })
        );
        let failed: serde_json::Value =
            serde_json::from_str(&local_update_report(Some("lookup failed".into()))).unwrap();
        assert_eq!(failed["status"], "failed");
        assert_eq!(failed["error"], "lookup failed");
    }
}
