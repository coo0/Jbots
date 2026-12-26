//! The account APIs the phone uses, the same ones every OpenBitFun desktop
//! uses:
//!
//! - the identity service (`https://auth.openbitfun.com/api/v1`): a device
//!   GitHub authorization at `/auth/desktop/start` or an email transaction
//!   (`/auth/desktop/start?methods=all`) whose ticket
//!   takes the email code (`/auth/email/send`, `/auth/email/verify`), then
//!   `/auth/desktop/poll` hands this device its token pair; `/auth/refresh`,
//!   `/me`, `/auth/logout`.
//! - the account directory (`https://super.openbitfun.com/directory`): the
//!   device registers its public key with the identity token
//!   (`/api/auth/login`, kind `mobile`), lists the account's devices and
//!   reads their public keys. The directory is never a transport here.
//!
//! Tokens and keys are never logged.

use std::time::Duration;

use serde::{Deserialize, Serialize};

pub(crate) const DEFAULT_AUTH_API_URL: &str = "https://auth.openbitfun.com/api/v1";
pub(crate) const DEFAULT_DIRECTORY_URL: &str = "https://super.openbitfun.com/directory";
/// The directory's device kind for phones.
pub(crate) const DEVICE_KIND_MOBILE: &str = "mobile";
/// The relay client protocol the directory expects (`product-domains`
/// `account::CLIENT_PROTOCOL_VERSION`).
const CLIENT_PROTOCOL_VERSION: u32 = 2;
/// Refresh the access token when less than this remains.
const ACCESS_REFRESH_MARGIN_SECS: i64 = 120;

/// The identity service's token pair.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TokenPair {
    pub(crate) access_token: String,
    pub(crate) access_expires_at: i64,
    pub(crate) refresh_token: String,
    pub(crate) refresh_expires_at: i64,
}

impl std::fmt::Debug for TokenPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenPair")
            .field("access_expires_at", &self.access_expires_at)
            .field("refresh_expires_at", &self.refresh_expires_at)
            .finish_non_exhaustive()
    }
}

impl TokenPair {
    pub(crate) fn needs_refresh(&self, now: i64) -> bool {
        self.access_expires_at - ACCESS_REFRESH_MARGIN_SECS <= now
    }

    pub(crate) fn refresh_expired(&self, now: i64) -> bool {
        self.refresh_expires_at <= now
    }
}

pub(crate) use openbitfun_product_domains::account::DeviceAuthTransaction as LoginStart;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodeSent {
    pub(crate) challenge_id: String,
    #[serde(default)]
    pub(crate) retry_after_seconds: u32,
}

#[derive(Deserialize)]
pub(crate) struct PollResponse {
    pub(crate) status: String,
    #[serde(default)]
    pub(crate) tokens: Option<TokenPair>,
}

/// `/me`: what the phone shows about the signed-in account.
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct Me {
    #[serde(default)]
    pub(crate) user: MeUser,
    #[serde(default)]
    pub(crate) email: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MeUser {
    #[cfg(feature = "jbots")]
    #[serde(default)]
    pub(crate) account_id: String,
    #[serde(default)]
    pub(crate) login: String,
}

/// One device of the account directory.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct DirectoryDevice {
    pub(crate) device_id: String,
    #[serde(default)]
    pub(crate) device_name: String,
    #[serde(default)]
    pub(crate) device_kind: Option<String>,
    #[cfg(feature = "jbots")]
    #[serde(default)]
    pub(crate) device_form_factor: Option<String>,
    #[serde(default)]
    pub(crate) device_alias: Option<String>,
    #[serde(default)]
    pub(crate) device_os: Option<String>,
    #[serde(default)]
    pub(crate) device_model: Option<String>,
    #[serde(default, rename = "client_version", alias = "clientVersion")]
    pub(crate) client_version: Option<String>,
    #[cfg(feature = "jbots")]
    #[serde(default)]
    pub(crate) client_version_code: Option<String>,
    /// Absent on legacy directories (online list only).
    #[serde(default)]
    pub(crate) online: Option<bool>,
    #[serde(default, alias = "directoryOnline")]
    pub(crate) directory_online: Option<bool>,
    #[serde(default, alias = "remoteControlAllowed")]
    pub(crate) remote_control_allowed: Option<bool>,
    #[serde(default)]
    pub(crate) compatible: Option<bool>,
    #[serde(default)]
    pub(crate) last_seen_at: Option<i64>,
}

impl DirectoryDevice {
    /// The alias when the user set one, else the device's own name.
    pub(crate) fn display_name(&self) -> String {
        self.device_alias
            .as_deref()
            .map(str::trim)
            .filter(|alias| !alias.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.device_name.clone())
    }
}

/// The directory's sign-in answer.
#[derive(Deserialize)]
pub(crate) struct DirectoryLogin {
    pub(crate) token: String,
    pub(crate) user_id: String,
}

pub(crate) fn now_secs() -> i64 {
    (openbitfun_link::now_ms() / 1000) as i64
}

/// The `ticket` of a sign-in page address (`…/sign-in#ticket=<ticket>`), the
/// same reading every host uses (`product-domains`).
pub(crate) fn ticket_of(authorization_url: &str) -> Option<String> {
    openbitfun_product_domains::account::email_sign_in_ticket(authorization_url)
}

/// An HTTPS client for the account APIs.
pub(crate) fn http_client() -> Result<reqwest::Client, String> {
    openbitfun_services_core::tls_provider::ensure_ring_crypto_provider();
    let builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("openbitfun-mobile/", env!("CARGO_PKG_VERSION")));
    #[cfg(target_os = "android")]
    let builder = {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let config = rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        builder.tls_backend_preconfigured(config)
    };
    builder
        .build()
        .map_err(|error| format!("the HTTPS client could not start: {error}"))
}

/// A refusal as `<code>: <sentence>`, the code one of the controller
/// port's (`invalid_email`, `invalid_code`, `rate_limited`, `signed_out`,
/// `unsupported`, `unavailable`); the sentence is the service's own.
async fn refusal(service: &str, response: reqwest::Response) -> String {
    let status = response.status().as_u16();
    #[cfg(feature = "jbots")]
    if status == 409 {
        return "unavailable: NAS registration conflict; check the previous device authorization (HTTP 409) (nas_conflict)".into();
    }
    let body = response.bytes().await.unwrap_or_default();
    let value: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    // Identity service: `{error: {code, message}}`; directory: `{error: "..."}`.
    let message = value["error"]["message"]
        .as_str()
        .or_else(|| value["error"].as_str())
        .map(str::to_string)
        .unwrap_or_else(|| format!("{service} refused the request"));
    let service_code = value["error"]["code"].as_str().unwrap_or_default();
    let code = refusal_code(status, service_code);
    format!("{code}: {message} (HTTP {status})")
}

/// The port code of a refusal, the same wording every host uses
/// (`product-domains`).
pub(crate) fn refusal_code(status: u16, service_code: &str) -> &'static str {
    openbitfun_product_domains::account::email_sign_in_refusal_code(status, service_code)
}

fn transport(service: &str, error: reqwest::Error) -> String {
    #[cfg(feature = "jbots")]
    {
        let mut cause: &(dyn std::error::Error + 'static) = &error;
        loop {
            let tls = cause.downcast_ref::<rustls::Error>().or_else(|| {
                cause
                    .downcast_ref::<std::io::Error>()?
                    .get_ref()?
                    .downcast_ref::<rustls::Error>()
            });
            if matches!(tls, Some(rustls::Error::InvalidCertificate(_))) {
                return "unavailable: NAS certificate verification failed; confirm the server and bind again (nas_certificate)".into();
            }
            let Some(source) = cause.source() else { break };
            cause = source;
        }
    }
    format!("network: {service} is unreachable: {}", error.without_url())
}

/// The identity service.
#[derive(Clone)]
pub(crate) struct AuthApi {
    base: String,
    http: reqwest::Client,
}

impl AuthApi {
    pub(crate) fn new(base: &str, http: reqwest::Client) -> Self {
        Self {
            base: base.trim_end_matches('/').to_string(),
            http,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    async fn json<T: for<'de> Deserialize<'de>>(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<T, String> {
        const SERVICE: &str = "The sign-in service";
        let response = request
            .send()
            .await
            .map_err(|error| transport(SERVICE, error))?;
        if !response.status().is_success() {
            return Err(refusal(SERVICE, response).await);
        }
        response
            .json()
            .await
            .map_err(|error| format!("unavailable: {SERVICE} sent an unreadable answer: {error}"))
    }

    /// Starts a device sign-in that accepts every method (email included).
    pub(crate) async fn start(&self) -> Result<LoginStart, String> {
        self.json(self.http.post(self.url("/auth/desktop/start?methods=all")))
            .await
    }

    pub(crate) async fn start_github(&self) -> Result<LoginStart, String> {
        self.json(self.http.post(self.url("/auth/desktop/start")))
            .await
    }

    pub(crate) async fn send_code(
        &self,
        ticket: &str,
        email: &str,
        locale: &str,
    ) -> Result<CodeSent, String> {
        self.json(
            self.http
                .post(self.url("/auth/email/send"))
                .json(&serde_json::json!({
                    "ticket": ticket,
                    "email": email,
                    "locale": locale,
                })),
        )
        .await
    }

    /// Checks the code; the sign-in transaction is authorized on success.
    pub(crate) async fn verify_code(
        &self,
        ticket: &str,
        challenge_id: &str,
        code: &str,
    ) -> Result<(), String> {
        self.json::<serde_json::Value>(self.http.post(self.url("/auth/email/verify")).json(
            &serde_json::json!({
                "ticket": ticket,
                "challengeId": challenge_id,
                "code": code,
            }),
        ))
        .await
        .map(|_| ())
    }

    /// The token pair of an authorized transaction; `None` while pending.
    pub(crate) async fn poll(&self, start: &LoginStart) -> Result<Option<TokenPair>, String> {
        let answer: PollResponse = self
            .json(
                self.http
                    .post(self.url("/auth/desktop/poll"))
                    .json(&serde_json::json!({
                        "transactionId": start.transaction_id,
                        "transactionSecret": start.transaction_secret,
                    })),
            )
            .await?;
        match (answer.status.as_str(), answer.tokens) {
            ("authorized", Some(tokens)) => Ok(Some(tokens)),
            ("pending", _) => Ok(None),
            (status, _) => Err(format!(
                "invalid_code: the sign-in request is {status}; request a new code"
            )),
        }
    }

    pub(crate) async fn refresh(&self, refresh_token: &str) -> Result<TokenPair, String> {
        self.json(
            self.http
                .post(self.url("/auth/refresh"))
                .json(&serde_json::json!({ "refreshToken": refresh_token })),
        )
        .await
    }

    pub(crate) async fn me(&self, access_token: &str) -> Result<Me, String> {
        self.json(self.http.get(self.url("/me")).bearer_auth(access_token))
            .await
    }

    /// Best effort: ends the token pair on the server.
    pub(crate) async fn logout(&self, access_token: &str) -> bool {
        let result = self
            .http
            .post(self.url("/auth/logout"))
            .bearer_auth(access_token)
            .send()
            .await;
        logout_confirmed("sign-in service", result)
    }
}

fn logout_confirmed(service: &str, result: reqwest::Result<reqwest::Response>) -> bool {
    let Ok(response) = result else {
        log::warn!("Sign-out could not reach the {service}");
        return false;
    };
    let status = response.status();
    if status.is_success() || status == reqwest::StatusCode::UNAUTHORIZED {
        return true;
    }
    log::warn!("Sign-out failed at the {service}: HTTP {}", status.as_u16());
    false
}

#[cfg(all(feature = "jbots", any(test, target_os = "android")))]
fn device_version_headers(
    mut request: reqwest::RequestBuilder,
    version: Option<&str>,
    code: Option<u64>,
) -> reqwest::RequestBuilder {
    if let Some(version) =
        version.and_then(|value| reqwest::header::HeaderValue::from_bytes(value.as_bytes()).ok())
    {
        request = request.header("x-jbots-client-version", version);
    }
    if let Some(code) = code {
        request = request.header("x-jbots-client-version-code", code.to_string());
    }
    request
}

/// The account directory (names and public keys of the account's devices).
#[derive(Clone)]
pub(crate) struct Directory {
    base: String,
    http: reqwest::Client,
    #[cfg(feature = "jbots")]
    form_factor: Option<&'static str>,
}

#[cfg(feature = "jbots")]
#[path = "jbots/directory.rs"]
mod nas_directory;

impl Directory {
    pub(crate) fn new(base: &str, http: reqwest::Client) -> Self {
        Self {
            base: base.trim_end_matches('/').to_string(),
            http,
            #[cfg(feature = "jbots")]
            form_factor: crate::device::form_factor(),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    const SERVICE: &str = "The device directory";

    async fn send(request: reqwest::RequestBuilder) -> Result<reqwest::Response, String> {
        let response = request
            .send()
            .await
            .map_err(|error| transport(Self::SERVICE, error))?;
        if !response.status().is_success() {
            return Err(refusal(Self::SERVICE, response).await);
        }
        Ok(response)
    }

    async fn decode<T: for<'de> Deserialize<'de>>(
        response: reqwest::Response,
    ) -> Result<T, String> {
        response.json().await.map_err(|error| {
            format!(
                "unavailable: {} sent an unreadable answer: {error}",
                Self::SERVICE
            )
        })
    }

    async fn json<T: for<'de> Deserialize<'de>>(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<T, String> {
        Self::decode(Self::send(request).await?).await
    }

    /// Registers this phone (its public key) with the identity token.
    pub(crate) async fn login(
        &self,
        access_token: &str,
        device_id: &str,
        device_name: &str,
        public_key: &str,
        request_id: &str,
    ) -> Result<DirectoryLogin, String> {
        #[allow(unused_mut)]
        let mut body = serde_json::json!({
            "access_token": access_token,
            "device_id": device_id,
            "device_name": device_name,
            "device_kind": DEVICE_KIND_MOBILE,
            "public_key": public_key,
            "request_id": request_id,
            "clientProtocol": CLIENT_PROTOCOL_VERSION,
        });
        #[cfg(not(feature = "jbots"))]
        {
            body["clientVersion"] = env!("CARGO_PKG_VERSION").into();
        }
        #[allow(unused_mut)]
        let mut request = self.http.post(self.url("/api/auth/login"));
        #[cfg(all(feature = "jbots", target_os = "android"))]
        {
            let (version, code) = crate::android_update::installed_version().await;
            if let Some(version) = version {
                body["clientVersion"] = version.into();
            }
            request = device_version_headers(request, None, code);
            body["device_model"] = crate::device::android_property("ro.product.model").into();
            body["device_os"] = "Android".into();
            body["device_os_version"] =
                crate::device::android_property("ro.build.version.release").into();
        }
        self.json(request.json(&body)).await
    }

    fn devices_request(&self, token: &str, query: &str) -> reqwest::RequestBuilder {
        let request = self
            .http
            .get(format!("{}/api/devices{query}", self.base))
            .bearer_auth(token);
        // Re-advertise on authenticated polls so pre-upgrade bindings need no new login.
        #[cfg(feature = "jbots")]
        if let Some(factor) = self.form_factor {
            return request.header("x-jbots-device-form-factor", factor);
        }
        request
    }

    async fn reported_devices_request(&self, token: &str, query: &str) -> reqwest::RequestBuilder {
        let request = self.devices_request(token, query);
        #[cfg(all(feature = "jbots", target_os = "android"))]
        let request = {
            let (version, code) = crate::android_update::installed_version().await;
            device_version_headers(request, version, code)
        };
        request
    }

    pub(crate) async fn devices(&self, token: &str) -> Result<Vec<DirectoryDevice>, String> {
        self.json(self.reported_devices_request(token, "").await)
            .await
    }

    /// `device_id`'s public key (base64).
    pub(crate) async fn device_key(&self, token: &str, device_id: &str) -> Result<String, String> {
        #[derive(Deserialize)]
        struct PeerKey {
            device_id: String,
            public_key: String,
        }
        let key: PeerKey = self
            .json(
                self.http
                    .get(self.url(&format!("/api/devices/{device_id}/key")))
                    .bearer_auth(token),
            )
            .await?;
        if key.device_id != device_id {
            return Err(
                "unavailable: the device directory answered for another device".to_string(),
            );
        }
        Ok(key.public_key)
    }

    /// Best effort: ends the directory token.
    pub(crate) async fn logout(&self, token: &str) -> bool {
        let result = self
            .http
            .post(self.url("/api/auth/logout"))
            .bearer_auth(token)
            .send()
            .await;
        logout_confirmed("device directory", result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticket_comes_from_the_sign_in_fragment() {
        assert_eq!(
            ticket_of("https://auth.openbitfun.com/sign-in#ticket=abc_DEF-123").as_deref(),
            Some("abc_DEF-123")
        );
        assert_eq!(
            ticket_of("https://auth.openbitfun.com/sign-in#x=1&ticket=t2").as_deref(),
            Some("t2")
        );
        assert_eq!(
            ticket_of("https://auth.openbitfun.com/authorize?state=1"),
            None
        );
        assert_eq!(
            ticket_of("https://auth.openbitfun.com/sign-in#ticket="),
            None
        );
    }

    #[cfg(feature = "jbots")]
    #[test]
    fn nas_me_preserves_group_id_for_directory_verification() {
        let me: Me = serde_json::from_str(
            r#"{"user":{"accountId":"jbots-0123456789abcdef0123456789abcdef","githubId":0,"login":"JBots-01234567","avatarUrl":""},"isAdmin":false}"#,
        )
        .unwrap();
        assert_eq!(me.user.account_id, "jbots-0123456789abcdef0123456789abcdef");
        let missing: Me = serde_json::from_str(r#"{"user":{"login":"JBots-01234567"}}"#).unwrap();
        assert!(missing.user.account_id.is_empty());
    }

    #[test]
    fn directory_rows_from_legacy_and_current_directories_parse() {
        let legacy: Vec<DirectoryDevice> =
            serde_json::from_str(r#"[{"device_id":"a","device_name":"Mac"}]"#).unwrap();
        assert_eq!(legacy[0].online, None);
        assert_eq!(legacy[0].display_name(), "Mac");
        let current: Vec<DirectoryDevice> = serde_json::from_str(
            r#"[{"device_id":"b","device_name":"Mac","device_alias":" Work ","device_kind":"desktop",
                "online":true,"last_seen_at":1700000000,"client_version":"1.0.11","compatible":true,
                "unknown_field":1}]"#,
        )
        .unwrap();
        assert_eq!(current[0].display_name(), "Work");
        assert_eq!(current[0].device_kind.as_deref(), Some("desktop"));
        assert_eq!(current[0].client_version.as_deref(), Some("1.0.11"));
    }

    #[cfg(feature = "jbots")]
    #[tokio::test]
    async fn nas_management_devices_contract() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        const MOBILE: &str = r#"[{"device_id":"phone","device_kind":"mobile","device_form_factor":"tablet","device_os":"Android","client_version":"2.0.7","client_version_code":"9007199254740993","online":false,"directory_online":null,"remote_control_allowed":null,"compatible":false}]"#;
        const LEGACY: &str = r#"[{"device_id":"pc","device_name":"Desk","compatible":true}]"#;
        openbitfun_services_core::tls_provider::ensure_ring_crypto_provider();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let timeout = Duration::from_secs(3);
        let mut directory = Directory::new(
            &format!("http://{}/directory", listener.local_addr().unwrap()),
            reqwest::Client::builder()
                .no_proxy()
                .timeout(timeout)
                .build()
                .unwrap(),
        );
        let request = directory.devices_request("test-only", "").build().unwrap();
        assert!(!request.headers().contains_key("x-jbots-device-form-factor"));
        directory.form_factor = Some("phone");
        let request = directory.devices_request("test-only", "").build().unwrap();
        assert_eq!(request.headers()["x-jbots-device-form-factor"], "phone");
        directory.form_factor = Some("tablet");
        let request = device_version_headers(
            directory.devices_request("test-only", ""),
            Some("2.0.7"),
            Some(9007199254740993),
        )
        .build()
        .unwrap();
        assert_eq!(request.headers()["x-jbots-client-version"], "2.0.7");
        assert_eq!(
            request.headers()["x-jbots-client-version-code"],
            "9007199254740993"
        );
        let localized = device_version_headers(
            directory.devices_request("test-only", ""),
            Some("2.0.7-预览"),
            None,
        )
        .build()
        .unwrap();
        assert_eq!(
            localized.headers()["x-jbots-client-version"].as_bytes(),
            "2.0.7-预览".as_bytes()
        );
        let omitted = device_version_headers(
            directory.devices_request("test-only", ""),
            Some("bad\nversion"),
            None,
        )
        .build()
        .unwrap();
        assert!(!omitted.headers().contains_key("x-jbots-client-version"));
        assert!(!omitted
            .headers()
            .contains_key("x-jbots-client-version-code"));
        let server = std::thread::spawn(move || {
            for (status, capability, body) in [
                ("200 OK", "x-jbots-device-directory: 1\r\n", MOBILE),
                ("200 OK", "", LEGACY),
                ("200 OK", "x-jbots-device-directory: 2\r\n", LEGACY),
                ("401 Unauthorized", "", r#"{"error":"expired token"}"#),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                socket.set_read_timeout(Some(timeout)).unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut headers = String::new();
                while !headers.ends_with("\r\n\r\n") {
                    assert_ne!(reader.read_line(&mut headers).unwrap(), 0);
                }
                assert!(headers.starts_with("GET /directory/api/devices?view=management "));
                assert!(headers
                    .lines()
                    .any(|line| line.eq_ignore_ascii_case("x-jbots-device-form-factor: tablet")));
                assert!(headers
                    .lines()
                    .any(|line| { line.eq_ignore_ascii_case("authorization: Bearer test-only") }));
                write!(
                    socket,
                    "HTTP/1.1 {status}\r\n{capability}Connection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });

        let (supported, rows) = directory.management_devices("test-only").await.unwrap();
        assert!(supported);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].device_id, "phone");
        assert_eq!(rows[0].device_kind.as_deref(), Some("mobile"));
        assert_eq!(rows[0].device_form_factor.as_deref(), Some("tablet"));
        assert_eq!(rows[0].client_version.as_deref(), Some("2.0.7"));
        assert_eq!(
            rows[0].client_version_code.as_deref(),
            Some("9007199254740993")
        );
        assert_eq!(rows[0].online, Some(false));
        assert_eq!(rows[0].remote_control_allowed, None);
        assert_eq!(rows[0].compatible, Some(false));
        for _ in 0..2 {
            let (supported, rows) = directory.management_devices("test-only").await.unwrap();
            assert!(!supported);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].device_id, "pc");
            assert_eq!(rows[0].device_name, "Desk");
            assert_eq!(rows[0].online, None);
            assert_eq!(rows[0].compatible, Some(true));
            assert_eq!(rows[0].client_version_code, None);
        }
        assert_eq!(
            directory.management_devices("test-only").await.unwrap_err(),
            "signed_out: expired token (HTTP 401)"
        );
        server.join().unwrap();
    }

    #[test]
    fn refusals_map_to_port_codes() {
        assert_eq!(refusal_code(400, "invalid_email"), "invalid_email");
        assert_eq!(refusal_code(400, "invalid_email_code"), "invalid_code");
        assert_eq!(refusal_code(400, "login_flow_expired"), "invalid_code");
        assert_eq!(refusal_code(429, "email_rate_limit"), "rate_limited");
        assert_eq!(refusal_code(503, "email_not_configured"), "unsupported");
        assert_eq!(refusal_code(401, ""), "signed_out");
        assert_eq!(refusal_code(404, ""), "unsupported");
        assert_eq!(refusal_code(502, ""), "unavailable");
    }

    #[test]
    fn token_refresh_window() {
        let tokens = TokenPair {
            access_token: "a".into(),
            access_expires_at: 1_000,
            refresh_token: "r".into(),
            refresh_expires_at: 5_000,
        };
        assert!(!tokens.needs_refresh(800));
        assert!(tokens.needs_refresh(900));
        assert!(!tokens.refresh_expired(4_999));
        assert!(tokens.refresh_expired(5_000));
        let shown = format!("{tokens:?}");
        assert!(!shown.contains("access_token") && !shown.contains("refresh_token"));
    }
}

#[cfg(all(test, feature = "jbots"))]
#[tokio::test]
async fn nas_alias_patch_contract() {
    openbitfun_services_core::tls_provider::ensure_ring_crypto_provider();
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let directory = Directory::new(
        &format!("http://{}/directory", listener.local_addr().unwrap()),
        reqwest::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(3))
            .build()
            .unwrap(),
    );
    let server = std::thread::spawn(move || {
        for (expected, status) in [
            (Some("平板"), "204 No Content"),
            (None, "204 No Content"),
            (Some("fail"), "403 Forbidden"),
        ] {
            for info in [true, false] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut headers = String::new();
                while !headers.ends_with("\r\n\r\n") {
                    assert_ne!(reader.read_line(&mut headers).unwrap(), 0);
                }
                if info {
                    assert!(headers.starts_with("GET /directory/api/info "));
                    let body = r#"{"capabilities":["device_alias_v1"]}"#;
                    write!(
                        socket,
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .unwrap();
                } else {
                    assert!(headers.starts_with("PATCH /directory/api/devices/self-id "));
                    assert!(headers
                        .to_lowercase()
                        .contains("authorization: bearer test-only"));
                    let len = headers
                        .to_lowercase()
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length: "))
                        .unwrap()
                        .parse::<usize>()
                        .unwrap();
                    let mut body = vec![0; len];
                    reader.read_exact(&mut body).unwrap();
                    assert_eq!(
                        serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
                        serde_json::json!({"device_alias":expected})
                    );
                    write!(
                        socket,
                        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                    )
                    .unwrap();
                }
            }
        }
    });
    for alias in [Some("平板"), None, Some("fail")] {
        let result = directory.rename_self("test-only", "self-id", alias).await;
        assert_eq!(result.is_ok(), alias != Some("fail"));
    }
    server.join().unwrap();
}
