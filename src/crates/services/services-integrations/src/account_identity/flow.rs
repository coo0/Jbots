//! Host-owned device sign-in transactions. Desktop uses either GitHub OAuth
//! or direct access-key sign-in with its independent account service.
//! Email sign-in is in-app (`super::email`).
use super::{AccountIdentityClient, DesktopAuthPollRequest, DesktopAuthStart, MarketClientError};
use openbitfun_product_domains::account::{
    validate_github_authorization_url, GitHubAuthPollRequest, GitHubAuthPollResponse,
    GitHubAuthStart,
};
use std::{
    collections::HashMap,
    sync::OnceLock,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::sync::Mutex;

#[path = "jbots/access_key.rs"]
mod access_key;
pub(super) use access_key::AccessKeyAuthStart;
pub use access_key::{start_desktop_sign_in, AccessKeySignInRequest};

struct PendingAuth {
    endpoint: Option<super::NasEndpoint>,
    request: DesktopAuthPollRequest,
    expires_at: i64,
}

fn pending() -> &'static Mutex<HashMap<String, PendingAuth>> {
    static PENDING: OnceLock<Mutex<HashMap<String, PendingAuth>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn validate_started_auth(
    started: DesktopAuthStart,
    independent_api: Option<&str>,
) -> Result<(PendingAuth, GitHubAuthStart), MarketClientError> {
    let valid_url = match independent_api {
        Some(api) => {
            let id = &started.transaction_id;
            id.len() == 64
                && id
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
                && started.authorization_url == format!("{api}/auth/join?transactionId={id}")
        }
        None => validate_github_authorization_url(&started.authorization_url),
    };
    if started.transaction_id.trim().is_empty()
        || started.transaction_secret.trim().is_empty()
        || !valid_url
    {
        let message = if independent_api.is_some() {
            "The account service did not return a valid join URL for this transaction."
        } else {
            "The account service did not return a valid GitHub authorization URL."
        };
        return Err(super::local_error("invalid_auth_url", message));
    }
    let poll_interval_seconds = if started.poll_interval_seconds == 0 {
        3
    } else {
        started.poll_interval_seconds
    };
    let pending = PendingAuth {
        endpoint: None,
        request: DesktopAuthPollRequest {
            transaction_id: started.transaction_id.clone(),
            transaction_secret: started.transaction_secret,
        },
        expires_at: started.expires_at,
    };
    let public = GitHubAuthStart {
        transaction_id: started.transaction_id,
        authorization_url: started.authorization_url,
        expires_at: started.expires_at,
        poll_interval_seconds,
    };
    Ok((pending, public))
}

pub async fn start_auth_flow() -> Result<GitHubAuthStart, MarketClientError> {
    let client = AccountIdentityClient::from_environment().await?;
    let started = client.start_desktop_github_auth().await?;
    let independent_api = super::independent_services().then_some(super::account_api());
    let (entry, public) = validate_started_auth(started, independent_api.as_deref())?;
    Ok(register_pending_auth(entry, public).await)
}

async fn register_pending_auth(entry: PendingAuth, public: GitHubAuthStart) -> GitHubAuthStart {
    let mut transactions = pending().lock().await;
    transactions.retain(|_, transaction| transaction.expires_at > now());
    transactions.insert(public.transaction_id.clone(), entry);
    public
}

/// Drops a pending GitHub authorization transaction (or all pending ones when
/// `transaction_id` is `None`) when the user cancels or restarts sign-in.
pub async fn cancel_auth_flow(transaction_id: Option<&str>) {
    let mut transactions = pending().lock().await;
    match transaction_id {
        Some(id) => {
            transactions.remove(id);
        }
        None => transactions.clear(),
    }
}

pub async fn poll_auth_flow(
    request: GitHubAuthPollRequest,
) -> Result<GitHubAuthPollResponse, MarketClientError> {
    // Release the pending-transaction lock before making network I/O so
    // restarts or cancellations never stall behind a slow HTTP poll.
    let (poll_request, endpoint) = {
        let mut transactions = pending().lock().await;
        let transaction = transactions.get(&request.transaction_id).ok_or_else(|| {
            super::local_error(
                "auth_transaction_missing",
                "GitHub authorization transaction was not found.",
            )
        })?;
        if transaction.expires_at <= now() {
            transactions.remove(&request.transaction_id);
            return Ok(GitHubAuthPollResponse {
                status: "expired".to_string(),
            });
        }
        (transaction.request.clone(), transaction.endpoint.clone())
    };

    if let Some(endpoint) = endpoint {
        let failed =
            || super::local_error("account_poll_failed", "Could not complete NAS binding.");
        let response = super::nas_client(&endpoint)?
            .post(format!("{}/account/auth/desktop/poll", endpoint.origin))
            .json(&poll_request)
            .send()
            .await
            .map_err(|_| failed())?
            .error_for_status()
            .map_err(|_| failed())?;
        let result: super::DesktopAuthPollResponse = response.json().await.map_err(|_| failed())?;
        let mut transactions = pending().lock().await;
        if transactions.remove(&request.transaction_id).is_none() {
            return Err(failed());
        }
        if result.status == "authorized" {
            let credentials = result.tokens.ok_or_else(failed)?.into();
            let store = super::CredentialStore::nas(&endpoint);
            let _guard = store.update_guard().await;
            store.save(&credentials).await.map_err(super::store_error)?;
            openbitfun_services_core::tls_provider::bind_nas(endpoint)
                .map_err(super::store_error)?;
        }
        return Ok(GitHubAuthPollResponse {
            status: result.status,
        });
    }
    let mut client = AccountIdentityClient::from_environment().await?;
    let result = client
        .poll_desktop_auth(&poll_request)
        .await
        .map_err(|error| {
            if super::independent_services() {
                super::local_error("account_poll_failed", "Could not poll the account service.")
            } else {
                error
            }
        })?;
    if result.status != "pending" {
        let mut transactions = pending().lock().await;
        transactions.remove(&request.transaction_id);
    }
    Ok(GitHubAuthPollResponse {
        status: result.status,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_start(url: &str, interval: u32) -> DesktopAuthStart {
        DesktopAuthStart {
            transaction_id: "txn-1".into(),
            transaction_secret: "secret-1".into(),
            authorization_url: url.into(),
            expires_at: now() + 300,
            poll_interval_seconds: interval,
        }
    }

    #[test]
    fn validate_started_auth_checks_url_and_normalizes_interval() {
        let (_, public) = validate_started_auth(
            sample_start(
                "https://github.com/login/oauth/authorize?client_id=Ov23li&redirect_uri=https%3A%2F%2Fauth.openbitfun.com%2Fapi%2Fv1%2Fauth%2Fgithub%2Fcallback&state=abc",
                0,
            ),
            None,
        )
        .unwrap();
        assert_eq!(public.poll_interval_seconds, 3);
        assert_eq!(public.transaction_id, "txn-1");

        let bad_host = match validate_started_auth(
            sample_start("https://evil.example/login/oauth/authorize?state=abc", 3),
            None,
        ) {
            Ok(_) => panic!("expected bad host URL to be rejected"),
            Err(err) => err,
        };
        assert_eq!(bad_host.code, "invalid_auth_url");

        let truncated_redirect = match validate_started_auth(
            sample_start(
                "https://github.com/login/oauth/authorize?client_id=Ov23li&redirect_uri=https%3A%2F%2Fauth.openbitfun.com",
                3,
            ),
            None,
        ) {
            Ok(_) => panic!("expected truncated redirect_uri to be rejected"),
            Err(err) => err,
        };
        assert_eq!(truncated_redirect.code, "invalid_auth_url");
    }

    #[test]
    fn independent_join_url_must_match_the_configured_api_and_transaction_exactly() {
        let api = "https://account.example/api/v1";
        let id = "0123456789abcdef".repeat(4);
        let join_url = format!("{api}/auth/join?transactionId={id}");
        let start = |url: &str, id: &str| DesktopAuthStart {
            transaction_id: id.into(),
            ..sample_start(url, 0)
        };
        let (entry, public) = validate_started_auth(start(&join_url, &id), Some(api)).unwrap();
        assert_eq!(public.authorization_url, join_url);
        assert_eq!(public.transaction_id, id);
        assert_eq!(entry.request.transaction_id, public.transaction_id);
        assert_eq!(entry.request.transaction_secret, "secret-1");
        assert!(serde_json::to_value(&public)
            .unwrap()
            .get("transactionSecret")
            .is_none());
        assert!(validate_started_auth(start(&join_url, &id), None).is_err());

        for url in [
            join_url.replace("https://", "http://"),
            join_url.replace("account.example", "other.example"),
            join_url.replace("account.example", "user:pass@account.example"),
            join_url.replace("account.example", "@account.example"),
            join_url.replace("account.example", "account.example:443"),
            join_url.replace("/api/v1", ""),
            join_url.replace("/auth/join", "/auth/./join"),
            join_url.replace("transactionId=0", "transactionId=%30"),
            format!("{join_url}&transactionId={id}"),
            format!("{join_url}&redirect=https://other.example"),
            format!("{join_url}#"),
            format!("{join_url}\n"),
            "https://github.com/login/oauth/authorize?state=abc".into(),
        ] {
            assert!(
                validate_started_auth(start(&url, &id), Some(api)).is_err(),
                "{url:?}"
            );
        }

        let other_id = "f".repeat(64);
        assert!(validate_started_auth(start(&join_url, &other_id), Some(api)).is_err());
        for bad_id in [
            id.to_uppercase(),
            "f".repeat(63),
            "f".repeat(65),
            "g".repeat(64),
        ] {
            let url = format!("{api}/auth/join?transactionId={bad_id}");
            assert!(validate_started_auth(start(&url, &bad_id), Some(api)).is_err());
        }
    }

    #[tokio::test]
    async fn cancel_auth_flow_removes_pending_transaction() {
        let (entry, public) = validate_started_auth(
            sample_start(
                "https://github.com/login/oauth/authorize?state=cancel-test",
                3,
            ),
            None,
        )
        .unwrap();
        pending()
            .lock()
            .await
            .insert(public.transaction_id.clone(), entry);
        cancel_auth_flow(Some(&public.transaction_id)).await;
        assert!(!pending().lock().await.contains_key(&public.transaction_id));
    }
}
