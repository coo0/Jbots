//! The account issuer client: `POST <issuer>/mesh/v1/credentials` with the
//! OpenBitFun identity access token, naming this device so the response
//! carries a join token bound to it.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use openbitfun_services_core::tls_provider::{nas_endpoint, NasEndpoint};
use sha2::{Digest, Sha256};

use crate::credentials::{MeshCredentials, MESH_CREDENTIALS_PATH};

static PLATFORM_CLIENT: Mutex<Option<reqwest::Client>> = Mutex::new(None);
static BUNDLED_CLIENT: Mutex<Option<reqwest::Client>> = Mutex::new(None);

const NAS_RELAY_PATH: &str = "/mesh/et/";

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Issuer {
    Configured(String),
    Nas(NasEndpoint),
}

impl Issuer {
    pub(crate) fn current(configured: &str) -> Self {
        if option_env!("JBOTS_SERVICES") == Some("1") {
            if let Some(endpoint) = nas_endpoint() {
                return Self::Nas(endpoint);
            }
        }
        Self::Configured(configured.to_owned())
    }

    pub(crate) fn base(&self) -> &str {
        let base = match self {
            Self::Configured(base) => base,
            Self::Nas(endpoint) => &endpoint.origin,
        };
        base.trim().trim_end_matches('/')
    }

    pub(crate) fn cache_pin(&self) -> Option<String> {
        match self {
            Self::Nas(endpoint) => Some(format!("{:x}", Sha256::digest(&endpoint.cert))),
            Self::Configured(_) => None,
        }
    }

    pub(crate) fn pinned_tls(&self) -> Result<Option<Arc<rustls::ClientConfig>>, FetchError> {
        let Self::Nas(endpoint) = self else {
            return Ok(None);
        };
        self.relay_url()?;
        let mut tls = endpoint.tls_config().map_err(FetchError::Refused)?;
        // Both the issuer and the WebSocket upgrade use HTTP/1.1.
        tls.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Some(Arc::new(tls)))
    }

    pub(crate) fn relay_url(&self) -> Result<String, FetchError> {
        same_origin_link(self.base())
    }

    pub(crate) fn check_peers(&self, peers: &[String]) -> Result<(), FetchError> {
        match self {
            Self::Nas(_) if peers != [self.relay_url()?] => Err(FetchError::Refused(
                "The NAS issuer must use its same-origin pinned WSS relay".into(),
            )),
            Self::Configured(_)
                if option_env!("JBOTS_SERVICES") == Some("1")
                    && peers.iter().any(|peer| {
                        peer == NAS_RELAY_PATH
                            || reqwest::Url::parse(peer).is_ok_and(|url| {
                                matches!(url.scheme(), "ws" | "wss")
                                    && url.path().trim_end_matches('/')
                                        == NAS_RELAY_PATH.trim_end_matches('/')
                            })
                    }) =>
            {
                Err(FetchError::Refused(
                    "Configure the NAS certificate before joining its Link relay".into(),
                ))
            }
            _ => Ok(()),
        }
    }
}

/// Why credentials could not be fetched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    /// Network or service trouble: a cached document may be used.
    Transient(String),
    /// The account may not have credentials now (sign in again).
    Refused(String),
    /// The server has no issuer (an older or foreign deployment).
    Unsupported(String),
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transient(message) | Self::Refused(message) | Self::Unsupported(message) => {
                f.write_str(message)
            }
        }
    }
}

/// Which roots verify the issuer's HTTPS certificate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsRoots {
    /// The platform verifier (system trust store). The default except on
    /// Android, where it needs Java-side initialisation.
    Platform,
    /// The bundled Mozilla roots (`webpki-roots`); no platform setup.
    Bundled,
}

impl Default for TlsRoots {
    fn default() -> Self {
        if cfg!(target_os = "android") {
            Self::Bundled
        } else {
            Self::Platform
        }
    }
}

/// Fetches this device's credentials from the issuer at `base_url`
/// (default roots, see [`TlsRoots`]).
pub async fn fetch_credentials(
    base_url: &str,
    access_token: &str,
    device_id: &str,
    client_version: &str,
) -> Result<MeshCredentials, FetchError> {
    fetch_credentials_with(
        base_url,
        access_token,
        device_id,
        client_version,
        TlsRoots::default(),
    )
    .await
}

fn build_http_client(roots: TlsRoots) -> Result<reqwest::Client, String> {
    openbitfun_services_core::tls_provider::ensure_ring_crypto_provider();
    let make_builder = || {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
    };
    let build_bundled = || {
        let roots =
            rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        openbitfun_services_core::tls_provider::ensure_ring_crypto_provider();
        let mut tls = rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        tls.alpn_protocols = vec![b"http/1.1".to_vec()];
        make_builder()
            .tls_backend_preconfigured(tls)
            .build()
            .map_err(|error| error.to_string())
    };
    match roots {
        TlsRoots::Platform => match make_builder().build() {
            Ok(client) => Ok(client),
            Err(error)
                if error.is_builder()
                    && openbitfun_services_core::tls_provider::is_platform_verifier_init_error(
                        &error,
                    ) =>
            {
                log::warn!(
                    "System CA certificates unavailable ({error}); falling back to bundled webpki roots for Link issuer client"
                );
                build_bundled()
            }
            Err(error) => Err(error.to_string()),
        },
        TlsRoots::Bundled => build_bundled(),
    }
}

fn http_client(roots: TlsRoots) -> Result<reqwest::Client, String> {
    let slot = match roots {
        TlsRoots::Platform => &PLATFORM_CLIENT,
        TlsRoots::Bundled => &BUNDLED_CLIENT,
    };
    if let Some(client) = slot
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
    {
        return Ok(client.clone());
    }
    let client = build_http_client(roots)?;
    let mut guard = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    Ok(guard.get_or_insert(client).clone())
}

/// [`fetch_credentials`] with the given HTTPS roots.
pub async fn fetch_credentials_with(
    base_url: &str,
    access_token: &str,
    device_id: &str,
    client_version: &str,
    roots: TlsRoots,
) -> Result<MeshCredentials, FetchError> {
    let issuer = Issuer::Configured(base_url.to_owned());
    match issue_credentials(
        &issuer,
        None,
        access_token,
        device_id,
        client_version,
        roots,
    )
    .await?
    {
        Issuance::Granted(credentials) => Ok(credentials),
        Issuance::Denied(status) => Err(FetchError::Refused(format!(
            "the account server refused Link credentials (HTTP {status}); sign in again"
        ))),
    }
}

// The session supervisor must distinguish a rejected identity from an
// invalid issuer document without interpreting human-readable error text.
pub(crate) enum Issuance {
    Granted(MeshCredentials),
    Denied(reqwest::StatusCode),
}

pub(crate) async fn issue_credentials(
    issuer: &Issuer,
    pinned_tls: Option<&rustls::ClientConfig>,
    access_token: &str,
    device_id: &str,
    client_version: &str,
    roots: TlsRoots,
) -> Result<Issuance, FetchError> {
    let base = issuer.base();
    let client = match (issuer, pinned_tls) {
        (Issuer::Nas(_), Some(tls)) => reqwest::Client::builder()
            .https_only(true)
            .http1_only()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .tls_backend_preconfigured(tls.clone())
            .build()
            .map_err(|error| FetchError::Refused(error.to_string()))?,
        (Issuer::Configured(_), None) => http_client(roots).map_err(FetchError::Transient)?,
        _ => {
            return Err(FetchError::Refused(
                "Missing or unexpected NAS TLS configuration".into(),
            ))
        }
    };
    let response = client
        .post(format!("{base}{MESH_CREDENTIALS_PATH}"))
        .bearer_auth(access_token)
        .json(&serde_json::json!({
            "deviceId": device_id,
            "clientVersion": client_version,
            "easytierVersion": crate::EASYTIER_VERSION,
        }))
        .send()
        .await
        .map_err(|error| {
            FetchError::Transient(format!("the mesh issuer is unreachable: {error}"))
        })?;
    let status = response.status();
    if matches!(status.as_u16(), 404 | 405 | 410) {
        return Err(FetchError::Unsupported(format!(
            "mesh_unsupported: the account server does not issue Link credentials (HTTP {status}); update the server"
        )));
    }
    if matches!(status.as_u16(), 401 | 403) {
        return Ok(Issuance::Denied(status));
    }
    if !status.is_success() {
        return Err(FetchError::Transient(format!(
            "the mesh issuer answered HTTP {status}"
        )));
    }
    let mut credentials: MeshCredentials = response
        .json()
        .await
        .map_err(|error| FetchError::Transient(format!("unreadable Link credentials: {error}")))?;
    if credentials.peers == [NAS_RELAY_PATH] {
        if matches!(issuer, Issuer::Configured(_)) {
            issuer.check_peers(&credentials.peers)?;
        }
        credentials.peers = vec![issuer.relay_url()?];
    }
    issuer.check_peers(&credentials.peers)?;
    credentials.validate().map_err(FetchError::Refused)?;
    Ok(Issuance::Granted(credentials))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_root_choices_build_a_client() {
        http_client(TlsRoots::Platform).unwrap();
        http_client(TlsRoots::Bundled).unwrap();
        assert_eq!(
            TlsRoots::default(),
            if cfg!(target_os = "android") {
                TlsRoots::Bundled
            } else {
                TlsRoots::Platform
            }
        );
    }
}

fn same_origin_link(base: &str) -> Result<String, FetchError> {
    let invalid = || FetchError::Refused("Expected an HTTPS Link origin".into());
    let url = reqwest::Url::parse(base).map_err(|_| invalid())?;
    let origin = url.origin().ascii_serialization();
    if url.scheme() != "https" || (base != origin && base != format!("{origin}:443")) {
        return Err(invalid());
    }
    Ok(format!("wss://{}{NAS_RELAY_PATH}", &origin[8..]))
}

#[test]
fn nas_peer_stays_on_the_configured_https_origin() {
    assert_eq!(
        same_origin_link("https://nas.example:8443").unwrap(),
        "wss://nas.example:8443/mesh/et/"
    );
    assert_eq!(
        same_origin_link("https://[::1]:443").unwrap(),
        "wss://[::1]/mesh/et/"
    );
    for bad in [
        "http://nas.example",
        "https://user@nas.example",
        "https://nas.example/path",
        "https://nas.example?x=1",
        "https://nas.example#fragment",
    ] {
        assert!(same_origin_link(bad).is_err());
    }
}
