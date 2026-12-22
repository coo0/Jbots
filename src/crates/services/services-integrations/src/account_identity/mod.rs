//! The OpenBitFun account identity (email or GitHub) shared by every product
//! surface: the token pair, the in-app email sign-in, the GitHub browser
//! sign-in, and the one identity projection surfaces show.
mod bootstrap;
mod credentials;
use openbitfun_services_core::tls_provider::{nas_endpoint, NasEndpoint};
mod email;
mod flow;
#[cfg(test)]
mod refresh_tests;
#[cfg_attr(not(feature = "remote-connect"), allow(unused_imports))]
pub(crate) use credentials::profile_credential_vault;
use credentials::CredentialStore;
pub use credentials::{
    clear_market_credentials, load_market_credentials, save_market_credentials,
    StoredMarketCredentials,
};
pub use email::{cancel_email_sign_in, start_email_sign_in, verify_email_sign_in};
pub use flow::{
    cancel_auth_flow, poll_auth_flow, start_auth_flow, start_desktop_sign_in,
    AccessKeySignInRequest,
};
use openbitfun_product_domains::account::{AccountIdentityView, GitHubUser};
use reqwest::{RequestBuilder, Response, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
pub const DEFAULT_ACCOUNT_API_URL: &str = "https://auth.openbitfun.com/api/v1";

pub(crate) fn independent_services() -> bool {
    option_env!("JBOTS_SERVICES") == Some("1")
}

/// Link already checks the identity through the directory. After a failed
/// check only a confirmed empty vault for the same NAS means signed out.
/// A network failure, a vault read failure or a route change is inconclusive.
pub async fn nas_signed_out() -> bool {
    let Some(endpoint) = nas_endpoint().filter(|_| independent_services()) else {
        return false;
    };
    let store = CredentialStore::nas(&endpoint);
    matches!(store.load().await, Ok(None)) && nas_endpoint().as_ref() == Some(&endpoint)
}

pub(crate) fn account_api() -> String {
    if let Some(nas) = nas_endpoint() {
        return format!("{}/account", nas.origin);
    }
    if independent_services() {
        option_env!("JBOTS_ACCOUNT_URL")
            .unwrap_or_default()
            .trim()
            .trim_end_matches('/')
            .to_owned()
    } else {
        DEFAULT_ACCOUNT_API_URL.to_owned()
    }
}

fn enabled_account_api() -> Result<String, MarketClientError> {
    let url = account_api();
    if url.is_empty() {
        return Err(local_error("unavailable", "Account service is disabled."));
    }
    if independent_services() && !valid_independent_account_api(&url) {
        return Err(local_error(
            "invalid_market_url",
            "The configured account API must be a canonical HTTPS URL without credentials, a query, or a fragment.",
        ));
    }
    Ok(url)
}

fn valid_independent_account_api(base: &str) -> bool {
    reqwest::Url::parse(base).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            // The product build supplies a serialized URL. Do not silently
            // normalize a different origin or path before appending API routes.
            && url.as_str().trim_end_matches('/') == base
    })
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopAuthStart {
    pub transaction_id: String,
    pub transaction_secret: String,
    pub authorization_url: String,
    pub expires_at: i64,
    pub poll_interval_seconds: u32,
}

impl std::fmt::Debug for DesktopAuthStart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopAuthStart").finish_non_exhaustive()
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopAuthPollRequest {
    pub transaction_id: String,
    pub transaction_secret: String,
}

impl std::fmt::Debug for DesktopAuthPollRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopAuthPollRequest")
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopAuthPollResponse {
    pub status: String,
    pub tokens: Option<MarketTokenPair>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketTokenPair {
    pub access_token: String,
    pub access_expires_at: i64,
    pub refresh_token: String,
    pub refresh_expires_at: i64,
}

impl From<MarketTokenPair> for StoredMarketCredentials {
    fn from(value: MarketTokenPair) -> Self {
        Self {
            access_token: value.access_token,
            access_expires_at: value.access_expires_at,
            refresh_token: value.refresh_token,
            refresh_expires_at: value.refresh_expires_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketMe {
    pub user: GitHubUser,
    /// Verified email is private account metadata, never a public owner name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    pub is_admin: bool,
}

impl MarketMe {
    /// The account as every surface shows it (`None` when the profile names
    /// no account or no name to show).
    pub fn identity(&self) -> Option<AccountIdentityView> {
        AccountIdentityView::from_profile(&self.user, self.email.as_deref())
    }
}

/// The signed-in account of this profile as surfaces show it, or `None`.
pub async fn current_identity() -> Result<Option<AccountIdentityView>, MarketClientError> {
    if account_api().is_empty() {
        return Ok(None);
    }
    let mut client = AccountIdentityClient::from_environment().await?;
    Ok(client.me().await?.and_then(|me| me.identity()))
}

/// The identity service's answer to `/auth/email/send`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EmailCodeSent {
    #[serde(default)]
    pub(crate) challenge_id: String,
    #[serde(default)]
    pub(crate) retry_after_seconds: u32,
}

#[derive(Debug, Clone, Serialize, thiserror::Error)]
#[error("{message}")]
pub struct MarketClientError {
    pub code: String,
    pub message: String,
    pub request_id: Option<String>,
}

impl MarketClientError {
    /// `<code>: <message>`, the form host commands answer with so a surface
    /// can word the failure by its code.
    pub fn coded_message(&self) -> String {
        format!("{}: {}", self.code, self.message)
    }
}

#[derive(Debug, Deserialize)]
struct ErrorEnvelope {
    error: ErrorBody,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ErrorBody {
    code: String,
    message: String,
    request_id: Option<String>,
}

#[derive(Debug)]
pub struct AccountIdentityClient {
    base_url: String,
    client: reqwest::Client,
    credentials: Option<StoredMarketCredentials>,
    store: CredentialStore,
}

/// An access token this close to its expiry is refreshed before use.
const ACCESS_REFRESH_MARGIN_SECS: i64 = 30;
/// Bounds a refresh or logout request, which runs under the credential update guard.
const REFRESH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
/// Default timeouts for account API HTTP requests.
const DEFAULT_HTTP_CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const DEFAULT_HTTP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

fn nas_client(endpoint: &NasEndpoint) -> Result<reqwest::Client, MarketClientError> {
    let error = || local_error("nas_tls", "Invalid NAS identity.");
    crate::reqwest_client_builder()
        .no_proxy()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(DEFAULT_HTTP_CONNECT_TIMEOUT)
        .timeout(DEFAULT_HTTP_TIMEOUT)
        .tls_backend_preconfigured(endpoint.tls_config().map_err(|_| error())?)
        .build()
        .map_err(|_| error())
}

fn shared_account_client() -> Result<reqwest::Client, MarketClientError> {
    static CLIENT: std::sync::OnceLock<Result<reqwest::Client, String>> =
        std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| {
            crate::build_reqwest_client(|builder| {
                builder
                    .user_agent(format!("OpenBitFun/{}", env!("CARGO_PKG_VERSION")))
                    .redirect(reqwest::redirect::Policy::none())
                    .connect_timeout(DEFAULT_HTTP_CONNECT_TIMEOUT)
                    .timeout(DEFAULT_HTTP_TIMEOUT)
            })
            .map_err(|error| error.to_string())
        })
        .clone()
        .map_err(|error| local_error("market_client_init_failed", error))
}

fn shared_verify_client() -> Result<reqwest::Client, MarketClientError> {
    static CLIENT: std::sync::OnceLock<Result<reqwest::Client, String>> =
        std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| {
            crate::build_reqwest_client(|builder| {
                builder
                    .redirect(reqwest::redirect::Policy::none())
                    .connect_timeout(std::time::Duration::from_secs(3))
                    .timeout(std::time::Duration::from_secs(5))
            })
            .map_err(|error| error.to_string())
        })
        .clone()
        .map_err(|error| local_error("identity_client_failed", error))
}

impl AccountIdentityClient {
    /// Verify a controller credential without reading or mutating host credentials.
    pub async fn verify_access_token(access_token: &str) -> Result<MarketMe, MarketClientError> {
        if access_token.is_empty()
            || access_token.len() > 8192
            || access_token.chars().any(char::is_control)
        {
            return Err(local_error(
                "invalid_identity_token",
                "Invalid GitHub account credential.",
            ));
        }
        let api = enabled_account_api()?;
        let client = match nas_endpoint() {
            Some(endpoint) => nas_client(&endpoint)?,
            None => shared_verify_client()?,
        };
        let response = client
            .get(format!("{api}/me"))
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(transport_error)?;
        let mut response = checked_response(response).await?;
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
            if body.len() + chunk.len() > 65536 {
                return Err(local_error(
                    "invalid_identity_response",
                    "Account response is too large.",
                ));
            }
            body.extend_from_slice(&chunk);
        }
        let me: MarketMe = serde_json::from_slice(&body)
            .map_err(|_| local_error("invalid_identity_response", "Invalid account response."))?;
        if me.user.identity_id().is_none() || me.user.login.trim().is_empty() {
            return Err(local_error(
                "invalid_identity_response",
                "Invalid account identity.",
            ));
        }
        Ok(me)
    }

    pub async fn from_environment() -> Result<Self, MarketClientError> {
        if independent_services() {
            return Self::new(enabled_account_api()?).await;
        }
        let base_url = std::env::var("OPENBITFUN_ACCOUNT_API_URL")
            .or_else(|_| std::env::var("OPENBITFUN_MINIAPP_MARKET_API_URL"))
            .unwrap_or_else(|_| DEFAULT_ACCOUNT_API_URL.to_string());
        Self::new(base_url).await
    }

    pub async fn new(base_url: impl Into<String>) -> Result<Self, MarketClientError> {
        Self::with_store(base_url, CredentialStore::Profile).await
    }

    async fn with_store(
        base_url: impl Into<String>,
        store: CredentialStore,
    ) -> Result<Self, MarketClientError> {
        let base_url = base_url.into().trim_end_matches('/').to_string();
        let parsed = reqwest::Url::parse(&base_url)
            .map_err(|error| local_error("invalid_market_url", error.to_string()))?;
        let local_http = parsed.scheme() == "http"
            && parsed
                .host_str()
                .is_some_and(|host| matches!(host, "127.0.0.1" | "localhost" | "::1"));
        if parsed.scheme() != "https" && !local_http {
            return Err(local_error(
                "invalid_market_url",
                "The GitHub account API must use HTTPS.",
            ));
        }
        let (client, store) = match nas_endpoint() {
            Some(nas) if independent_services() => {
                if base_url != format!("{}/account", nas.origin) {
                    return Err(local_error("invalid_market_url", "NAS endpoint mismatch."));
                }
                (nas_client(&nas)?, CredentialStore::nas(&nas))
            }
            _ => (shared_account_client()?, store),
        };
        let credentials = store.load().await.map_err(store_error)?;
        Ok(Self {
            base_url,
            client,
            credentials,
            store,
        })
    }

    pub async fn start_desktop_auth(&self) -> Result<DesktopAuthStart, MarketClientError> {
        self.json(
            self.client
                .post(self.url("/auth/desktop/start?methods=all")),
        )
        .await
    }

    /// A device sign-in that goes straight to GitHub (no email page): the
    /// browser sign-in the surfaces keep as the secondary option.
    pub async fn start_desktop_github_auth(&self) -> Result<DesktopAuthStart, MarketClientError> {
        self.json(self.client.post(self.url("/auth/desktop/start")))
            .await
    }

    /// Sends the email code for a device sign-in's ticket.
    pub(crate) async fn send_email_code(
        &self,
        ticket: &str,
        email: &str,
        locale: &str,
    ) -> Result<EmailCodeSent, MarketClientError> {
        self.json(
            self.client
                .post(self.url("/auth/email/send"))
                .json(&serde_json::json!({ "ticket": ticket, "email": email, "locale": locale })),
        )
        .await
    }

    /// Checks the email code; the device sign-in is authorized on success.
    pub(crate) async fn verify_email_code(
        &self,
        ticket: &str,
        challenge_id: &str,
        code: &str,
    ) -> Result<(), MarketClientError> {
        self.json::<serde_json::Value>(self.client.post(self.url("/auth/email/verify")).json(
            &serde_json::json!({ "ticket": ticket, "challengeId": challenge_id, "code": code }),
        ))
        .await
        .map(|_| ())
    }

    pub async fn poll_desktop_auth(
        &mut self,
        request: &DesktopAuthPollRequest,
    ) -> Result<DesktopAuthPollResponse, MarketClientError> {
        let response: DesktopAuthPollResponse = self
            .json(
                self.client
                    .post(self.url("/auth/desktop/poll"))
                    .json(request),
            )
            .await?;
        if let Some(tokens) = response.tokens.clone() {
            let credentials: StoredMarketCredentials = tokens.into();
            // Under the update guard, so a refresh that is about to clear a
            // rejected pair never removes this new sign-in.
            let _guard = self.store.update_guard().await;
            self.store.save(&credentials).await.map_err(store_error)?;
            self.credentials = Some(credentials);
        }
        Ok(response)
    }

    pub async fn me(&mut self) -> Result<Option<MarketMe>, MarketClientError> {
        if self.credentials.is_none() {
            return Ok(None);
        }
        self.refresh_if_needed().await?;
        let Some(credentials) = self.credentials.as_ref() else {
            return Ok(None);
        };
        let rejected = credentials.access_token.clone();
        let response = self.get_me(&rejected).await?;
        if response.status() != StatusCode::UNAUTHORIZED {
            return Ok(Some(decode_json(checked_response(response).await?).await?));
        }
        // A refresh anywhere on this sign-in (another task, or another process
        // on the profile) revokes the earlier access tokens of its family, so
        // a 401 here is first recovered from the store or with the refresh
        // token. Only a pair the service still rejects after that is cleared.
        self.refresh_serialized(Some(&rejected)).await?;
        let Some(credentials) = self.credentials.as_ref() else {
            return Ok(None);
        };
        let retried = credentials.access_token.clone();
        let response = self.get_me(&retried).await?;
        if response.status() == StatusCode::UNAUTHORIZED {
            let _guard = self.store.update_guard().await;
            let stored = self.store.load().await.map_err(store_error)?;
            if stored
                .as_ref()
                .is_some_and(|stored| stored.access_token == retried)
            {
                self.store.clear().await.map_err(store_error)?;
            }
            self.credentials = None;
            return Ok(None);
        }
        Ok(Some(decode_json(checked_response(response).await?).await?))
    }

    async fn get_me(&self, access_token: &str) -> Result<Response, MarketClientError> {
        self.client
            .get(self.url("/me"))
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(transport_error)
    }

    pub async fn access_token(&mut self) -> Result<Option<String>, MarketClientError> {
        self.refresh_if_needed().await?;
        Ok(self
            .credentials
            .as_ref()
            .map(|credentials| credentials.access_token.clone()))
    }

    pub async fn logout(&mut self) -> Result<(), MarketClientError> {
        self.logout_with_status().await.map(|_| ())
    }

    /// False means the local NAS sign-out succeeded but revocation is unconfirmed.
    pub async fn logout_with_status(&mut self) -> Result<bool, MarketClientError> {
        self.logout_inner(matches!(self.store, CredentialStore::Nas(_)))
            .await
    }

    async fn logout_inner(&mut self, nas: bool) -> Result<bool, MarketClientError> {
        let _guard = self.store.update_guard().await;
        let stored = self.store.load().await.map_err(store_error)?;
        let credentials = stored.as_ref().or(self.credentials.as_ref());
        let mut confirmed = true;
        if let Some(credentials) = credentials {
            let response = self
                .client
                .post(self.url("/auth/logout"))
                .bearer_auth(&credentials.access_token)
                .timeout(if nas {
                    std::time::Duration::from_secs(3)
                } else {
                    REFRESH_TIMEOUT
                })
                .send()
                .await;
            match response {
                Ok(response) if response.status().is_success() => {}
                _ if nas => confirmed = false,
                Ok(response) if response.status() == StatusCode::UNAUTHORIZED => {}
                Ok(response) => return Err(response_error(response).await),
                Err(error) => return Err(transport_error(error)),
            }
        }
        self.store.clear().await.map_err(store_error)?;
        self.credentials = None;
        Ok(confirmed)
    }

    async fn refresh_if_needed(&mut self) -> Result<(), MarketClientError> {
        match self.credentials.as_ref() {
            Some(credentials) if needs_refresh(credentials, chrono::Utc::now().timestamp()) => {
                self.refresh_serialized(None).await
            }
            _ => Ok(()),
        }
    }

    /// Brings the token pair up to date under the update guard. The pair is
    /// re-read from the store first: another task or process may already have
    /// rotated it (a refresh token is single use) or signed out. `rejected`
    /// is an access token the service answered 401 for; a stored pair that
    /// still holds it is refreshed even though it has not expired.
    async fn refresh_serialized(
        &mut self,
        rejected: Option<&str>,
    ) -> Result<(), MarketClientError> {
        let _guard = self.store.update_guard().await;
        let Some(current) = self.store.load().await.map_err(store_error)? else {
            self.credentials = None;
            return Ok(());
        };
        let now = chrono::Utc::now().timestamp();
        if current.refresh_expires_at <= now {
            self.store.clear().await.map_err(store_error)?;
            self.credentials = None;
            return Ok(());
        }
        let was_rejected = rejected.is_some_and(|token| token == current.access_token);
        if !was_rejected && !needs_refresh(&current, now) {
            self.credentials = Some(current);
            return Ok(());
        }
        let response = self
            .client
            .post(self.url("/auth/refresh"))
            .json(&serde_json::json!({ "refreshToken": current.refresh_token }))
            // The update guard is held across this request.
            .timeout(REFRESH_TIMEOUT)
            .send()
            .await
            .map_err(transport_error)?;
        if response.status() == StatusCode::UNAUTHORIZED {
            // The refresh token was spent elsewhere (a process that does not
            // take the update lock, such as an older build) or the sign-in was
            // revoked. A newer pair in the store is adopted; only the pair the
            // service rejected is cleared.
            let latest = self.store.load().await.map_err(store_error)?;
            match latest {
                Some(latest) if latest.refresh_token != current.refresh_token => {
                    log::info!(
                        "Account sign-in was refreshed by another process; using its tokens"
                    );
                    self.credentials = Some(latest);
                }
                Some(_) => {
                    log::warn!("Account refresh token was rejected; signing this profile out");
                    self.store.clear().await.map_err(store_error)?;
                    self.credentials = None;
                }
                None => self.credentials = None,
            }
            return Ok(());
        }
        let tokens: MarketTokenPair = decode_json(checked_response(response).await?).await?;
        let stored: StoredMarketCredentials = tokens.into();
        self.store.save(&stored).await.map_err(store_error)?;
        self.credentials = Some(stored);
        Ok(())
    }

    async fn json<T: DeserializeOwned>(
        &self,
        request: RequestBuilder,
    ) -> Result<T, MarketClientError> {
        let response = request.send().await.map_err(transport_error)?;
        decode_json(checked_response(response).await?).await
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }
}
async fn checked_response(response: Response) -> Result<Response, MarketClientError> {
    if response.status().is_success() {
        Ok(response)
    } else {
        Err(response_error(response).await)
    }
}

async fn decode_json<T: DeserializeOwned>(response: Response) -> Result<T, MarketClientError> {
    response
        .json()
        .await
        .map_err(|error| local_error("invalid_market_response", error.to_string()))
}

async fn response_error(response: Response) -> MarketClientError {
    let status = response.status();
    match response.json::<ErrorEnvelope>().await {
        Ok(envelope) => MarketClientError {
            code: envelope.error.code,
            message: envelope.error.message,
            request_id: envelope.error.request_id,
        },
        Err(_) => local_error(
            "market_request_failed",
            format!("The GitHub account service returned HTTP {status}."),
        ),
    }
}

fn needs_refresh(credentials: &StoredMarketCredentials, now: i64) -> bool {
    credentials.refresh_expires_at <= now
        || credentials.access_expires_at <= now + ACCESS_REFRESH_MARGIN_SECS
}

fn store_error(error: String) -> MarketClientError {
    local_error("credential_store_unavailable", error)
}

fn transport_error(error: reqwest::Error) -> MarketClientError {
    local_error("account_unavailable", error.to_string())
}

fn local_error(code: impl Into<String>, message: impl Into<String>) -> MarketClientError {
    MarketClientError {
        code: code.into(),
        message: message.into(),
        request_id: None,
    }
}

impl std::fmt::Debug for MarketTokenPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountTokenPair").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod endpoint_tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    #[test]
    fn independent_account_api_requires_an_unambiguous_https_base() {
        assert!(valid_independent_account_api("https://account.example"));
        assert!(valid_independent_account_api(
            "https://account.example:8443/api/v1"
        ));
        for base in [
            "",
            "http://127.0.0.1/api/v1",
            "https://user:pass@account.example/api/v1",
            "https://@account.example/api/v1",
            "https://account.example/api/v1?",
            "https://account.example/api/v1#",
            "https://account.example/api/../v1",
            "https://account.example\\api/v1",
        ] {
            assert!(!valid_independent_account_api(base), "{base:?}");
        }
    }

    #[tokio::test]
    async fn account_http_client_does_not_follow_redirects() {
        // The loopback fixture exercises the shared transport, not JBots' HTTPS gate.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            loop {
                line.clear();
                assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
            }
            stream
                .get_mut()
                .write_all(b"HTTP/1.1 307 Temporary Redirect\r\nLocation: /elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
        });
        let response = shared_account_client()
            .unwrap()
            .post(format!("http://{address}/auth/desktop/start"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
        assert_eq!(
            checked_response(response).await.unwrap_err().code,
            "market_request_failed"
        );
        server.await.unwrap();
    }
}

#[cfg(test)]
mod profile_tests {
    use super::MarketMe;

    #[test]
    fn verified_email_is_optional_and_survives_host_projection() {
        let legacy = r#"{"user":{"githubId":42,"login":"alice","avatarUrl":""},"isAdmin":false}"#;
        let github: MarketMe = serde_json::from_str(legacy).unwrap();
        assert!(github.email.is_none());
        assert_eq!(github.user.identity_id().as_deref(), Some("42"));
        let email = r#"{"user":{"githubId":0,"accountId":"email-7","login":"user-internal","avatarUrl":""},"email":"alice@example.com","isAdmin":false}"#;
        let account: MarketMe = serde_json::from_str(email).unwrap();
        let projected = serde_json::to_value(&account).unwrap();
        assert_eq!(projected["email"], "alice@example.com");
        assert_eq!(account.user.identity_id().as_deref(), Some("email-7"));
        assert_eq!(account.user.login, "user-internal");
    }
}
