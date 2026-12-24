//! JBots-only adapter to the desktop JB02 handshake. Neither the global desktop
//! profile nor the upstream account endpoints participate in a mobile binding.
use crate::account::{now_secs, AuthApi, Directory, LoginStart, TokenPair};
use openbitfun_services_core::tls_provider::NasEndpoint;
use std::time::Duration;

// Compile the single protocol implementation, including its local fixtures,
// without pulling the desktop credential vault into the mobile process.
#[path = "../../../../../crates/services/services-integrations/src/account_identity/bootstrap.rs"]
mod bootstrap;

mod flow {
    #[derive(serde::Deserialize, serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    pub(crate) struct AccessKeyAuthStart {
        pub(super) transaction_id: String,
        pub(super) transaction_secret: String,
        #[serde(skip_serializing)]
        pub(super) expires_at: i64,
        #[serde(skip_serializing)]
        pub(super) poll_interval_seconds: u32,
    }
}

#[derive(Debug)]
struct MarketClientError {
    code: &'static str,
    message: &'static str,
}

fn local_error(code: &'static str, message: &'static str) -> MarketClientError {
    MarketClientError { code, message }
}

pub(crate) fn clients(endpoint: &NasEndpoint) -> Result<(AuthApi, Directory), String> {
    let origin = &endpoint.origin;
    if !reqwest::Url::parse(origin)
        .is_ok_and(|url| url.scheme() == "https" && url.origin().ascii_serialization() == *origin)
    {
        return Err("unavailable: Invalid NAS address; bind the device again".into());
    }
    let tls = endpoint.tls_config().map_err(|_| {
        "unavailable: Invalid NAS certificate; bind the device again (nas_certificate)".to_owned()
    })?;
    let http = reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| "unavailable: Could not create the NAS HTTPS client".to_owned())?;
    Ok((
        AuthApi::new(&format!("{origin}/account"), http.clone()),
        Directory::new(&format!("{origin}/directory"), http),
    ))
}

fn binding_address(address: &str) -> String {
    let address = address.trim();
    if address.ends_with(']') || !address.contains(':') {
        format!("{address}:35730")
    } else {
        address.to_owned()
    }
}

pub(crate) async fn join(
    address: &str,
    password: &str,
    name: &str,
) -> Result<(NasEndpoint, TokenPair), String> {
    let address = binding_address(address);
    let (endpoint, start) = bootstrap::join(&address, password, name)
        .await
        .map_err(|err| format!("unavailable: {} ({})", err.message, err.code))?;
    let tokens = redeem(&endpoint, start).await?;
    Ok((endpoint, tokens))
}

async fn redeem(
    endpoint: &NasEndpoint,
    start: flow::AccessKeyAuthStart,
) -> Result<TokenPair, String> {
    if start.transaction_id.trim().is_empty()
        || start.transaction_secret.trim().is_empty()
        || start.expires_at <= now_secs()
        || start.poll_interval_seconds == 0
    {
        return Err("unavailable: Invalid or expired NAS binding ticket".into());
    }
    let (auth, _) = clients(endpoint)?;
    // JB02 approves the transaction before sending the encrypted reply. Poll
    // once: a second request after a lost reply could consume another ticket.
    let transaction = LoginStart {
        transaction_id: start.transaction_id,
        transaction_secret: start.transaction_secret,
        authorization_url: String::new(),
        expires_at: start.expires_at,
        poll_interval_seconds: start.poll_interval_seconds,
    };
    auth.poll(&transaction)
        .await?
        .filter(|tokens| {
            !tokens.access_token.is_empty()
                && !tokens.refresh_token.is_empty()
                && tokens.access_expires_at > now_secs()
                && !tokens.refresh_expired(now_secs())
        })
        .ok_or_else(|| "unavailable: NAS binding was not authorized".to_owned())
}

// The desktop bootstrap's ignored live test imports these names from
// crate::account_identity (a test-only alias of this module in lib.rs).
#[cfg(test)]
pub(crate) use crate::account::PollResponse as DesktopAuthPollResponse;
#[cfg(test)]
pub(crate) use flow::AccessKeyAuthStart as DesktopAuthPollRequest;
#[cfg(test)]
#[derive(serde::Deserialize)]
pub(crate) struct MarketMe {
    pub(crate) user: openbitfun_product_domains::account::GitHubUser,
}
#[cfg(test)]
impl MarketMe {
    pub(crate) fn identity(
        &self,
    ) -> Option<openbitfun_product_domains::account::AccountIdentityView> {
        openbitfun_product_domains::account::AccountIdentityView::from_profile(&self.user, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;

    #[test]
    fn nas_default_port_preserves_explicit_authorities() {
        assert_eq!(binding_address(" nas.example "), "nas.example:35730");
        assert_eq!(binding_address("[::1]"), "[::1]:35730");
        assert_eq!(binding_address("nas.example:19730"), "nas.example:19730");
        assert_eq!(binding_address("[::1]:443"), "[::1]:443");
    }

    async fn fixture() -> (NasEndpoint, TcpListener, TlsAcceptor) {
        openbitfun_services_core::tls_provider::ensure_ring_crypto_provider();
        let leaf = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let key =
            rustls::pki_types::PrivateKeyDer::try_from(leaf.signing_key.serialize_der()).unwrap();
        let tls = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![leaf.cert.der().clone()], key)
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = NasEndpoint {
            origin: format!("https://{}", listener.local_addr().unwrap()),
            cert: leaf.cert.der().to_vec(),
        };
        (
            endpoint,
            listener,
            TlsAcceptor::from(std::sync::Arc::new(tls)),
        )
    }

    #[tokio::test]
    async fn nas_post_uses_only_the_desktop_ticket_and_pinned_authority() {
        let (endpoint, listener, acceptor) = fixture().await;
        let start: flow::AccessKeyAuthStart = serde_json::from_value(json!({
            "transactionId": "id", "transactionSecret": "secret", "expiresAt": now_secs()+600,
            "pollIntervalSeconds": 1,
        }))
        .unwrap();
        let server = async {
            let mut socket = acceptor
                .accept(listener.accept().await.unwrap().0)
                .await
                .unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
            }
            let headers = String::from_utf8(request).unwrap();
            assert!(headers.starts_with("POST /account/auth/desktop/poll HTTP/1.1\r\n"));
            let len = headers
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .unwrap();
            let mut body = vec![0; len.parse().unwrap()];
            socket.read_exact(&mut body).await.unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
                json!({
                    "transactionId": "id", "transactionSecret": "secret"
                })
            );
            let reply = json!({"status":"authorized", "tokens":{
                "accessToken":"access", "refreshToken":"refresh", "accessExpiresAt":now_secs()+300,
                "refreshExpiresAt":now_secs()+900
            }})
            .to_string();
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{reply}",
                        reply.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        };
        let (result, ()) = tokio::join!(redeem(&endpoint, start), server);
        assert_eq!(result.unwrap().access_token, "access");
    }

    #[tokio::test]
    async fn nas_directory_rejects_a_replaced_leaf_before_sending_credentials() {
        let (mut endpoint, listener, acceptor) = fixture().await;
        endpoint.cert = fixture().await.0.cert;
        let (_, directory) = clients(&endpoint).unwrap();
        let server = async {
            assert!(acceptor
                .accept(listener.accept().await.unwrap().0)
                .await
                .is_err());
        };
        let (result, ()) = tokio::join!(directory.devices("unused"), server);
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn nas_restore_requires_a_canonical_https_origin_and_valid_certificate() {
        let (mut endpoint, _, _) = fixture().await;
        for invalid in [
            "http://nas.local",
            "https://user@nas.local",
            "https://nas.local/path",
            "https://nas.local?next=1",
        ] {
            endpoint.origin = invalid.into();
            assert!(clients(&endpoint).is_err());
        }
        endpoint.origin = "https://nas.local".into();
        endpoint.cert.clear();
        assert!(clients(&endpoint).is_err());
    }
}
