use super::{
    now, register_pending_auth, start_auth_flow, DesktopAuthPollRequest, GitHubAuthStart,
    MarketClientError, PendingAuth,
};
use crate::account_identity;
use serde::{Deserialize, Serialize};

// Secret-bearing request: deliberately not Debug.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessKeySignInRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    server_address: Option<String>,
    access_key: String,
    device_name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::account_identity) struct AccessKeyAuthStart {
    transaction_id: String,
    transaction_secret: String,
    expires_at: i64,
    poll_interval_seconds: u32,
}

fn desktop_access_key_request(
    independent: bool,
    request: Option<AccessKeySignInRequest>,
) -> Result<Option<AccessKeySignInRequest>, MarketClientError> {
    match (independent, request) {
        (false, None) => Ok(None),
        (false, Some(_)) => Err(account_identity::local_error(
            "unsupported",
            "Access-key sign-in is not supported by this product.",
        )),
        (true, Some(request))
            if !request.access_key.trim().is_empty() && !request.device_name.trim().is_empty() =>
        {
            Ok(Some(request))
        }
        (true, _) => Err(account_identity::local_error(
            "invalid_access_key_request",
            "An access key and a device name are required.",
        )),
    }
}

pub async fn start_desktop_sign_in(
    request: Option<AccessKeySignInRequest>,
) -> Result<GitHubAuthStart, MarketClientError> {
    let Some(request) =
        desktop_access_key_request(account_identity::independent_services(), request)?
    else {
        return start_auth_flow().await;
    };
    if let Some(address) = request.server_address.as_deref() {
        let (endpoint, started) =
            account_identity::bootstrap::join(address, &request.access_key, &request.device_name)
                .await?;
        let (mut entry, public) = validate_access_key_start(started)?;
        entry.endpoint = Some(endpoint);
        return Ok(register_pending_auth(entry, public).await);
    }
    if account_identity::nas_endpoint().is_some() {
        return Err(account_identity::local_error(
            "invalid_server_address",
            "Server address is required.",
        ));
    }
    let api = account_identity::enabled_account_api()?;
    let client = account_identity::shared_account_client()?;
    let response = access_key_start_request(&client, &api, &request)
        .send()
        .await
        .map_err(|_| {
            account_identity::local_error(
                "account_unavailable",
                "Could not reach the account service.",
            )
        })?;
    let status = response.status();
    if !status.is_success() {
        // Never expose an error envelope or network error that could echo the key.
        return Err(account_identity::local_error(
            "access_key_request_failed",
            format!("The account service rejected access-key sign-in (HTTP {status})."),
        ));
    }
    let started = response
        .json()
        .await
        .map_err(|_| invalid_access_key_response())?;
    let (entry, public) = validate_access_key_start(started)?;
    Ok(register_pending_auth(entry, public).await)
}

fn access_key_start_request(
    client: &reqwest::Client,
    api: &str,
    request: &AccessKeySignInRequest,
) -> reqwest::RequestBuilder {
    client.post(format!("{api}/auth/access-key")).json(request)
}

fn invalid_access_key_response() -> MarketClientError {
    account_identity::local_error(
        "invalid_access_key_response",
        "The account service did not return a valid sign-in transaction.",
    )
}

fn validate_access_key_start(
    started: AccessKeyAuthStart,
) -> Result<(PendingAuth, GitHubAuthStart), MarketClientError> {
    if started.transaction_id.trim().is_empty()
        || started.transaction_secret.trim().is_empty()
        || started.expires_at <= now()
        || started.poll_interval_seconds == 0
    {
        return Err(invalid_access_key_response());
    }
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
        authorization_url: String::new(),
        expires_at: started.expires_at,
        poll_interval_seconds: started.poll_interval_seconds,
    };
    Ok((pending, public))
}

#[cfg(test)]
mod tests {
    use super::super::{pending, poll_auth_flow, GitHubAuthPollRequest};
    use super::*;
    use serde_json::json;

    fn access_key_request(access_key: &str, device_name: &str) -> AccessKeySignInRequest {
        AccessKeySignInRequest {
            server_address: None,
            access_key: access_key.into(),
            device_name: device_name.into(),
        }
    }

    #[test]
    fn legacy_access_key_request_round_trips_without_server_address() {
        let wire = json!({"accessKey": "test-key", "deviceName": "desk"});
        let request: AccessKeySignInRequest = serde_json::from_value(wire.clone()).unwrap();
        assert!(request.server_address.is_none());
        assert_eq!(serde_json::to_value(request).unwrap(), wire);
    }

    #[test]
    fn desktop_start_only_accepts_access_key_on_the_independent_product() {
        assert!(matches!(desktop_access_key_request(false, None), Ok(None)));
        assert!(matches!(
            desktop_access_key_request(false, Some(access_key_request("test-key", "desk"))),
            Err(error) if error.code == "unsupported"
        ));
        for request in [
            None,
            Some(access_key_request(" \t", "desk")),
            Some(access_key_request("test-key", " \n")),
        ] {
            assert!(matches!(
                desktop_access_key_request(true, request),
                Err(error) if error.code == "invalid_access_key_request"
            ));
        }
        assert!(matches!(
            desktop_access_key_request(true, Some(access_key_request("test-key", "desk"))),
            Ok(Some(_))
        ));
    }

    #[test]
    fn access_key_start_posts_only_the_two_fields_to_the_independent_api() {
        let client = account_identity::shared_account_client().unwrap();
        let request = access_key_start_request(
            &client,
            "https://account.example/api/v1",
            &access_key_request("test-key", "my desk"),
        )
        .build()
        .unwrap();
        assert_eq!(request.method(), reqwest::Method::POST);
        assert_eq!(
            request.url().as_str(),
            "https://account.example/api/v1/auth/access-key"
        );
        assert!(!request
            .headers()
            .contains_key(reqwest::header::AUTHORIZATION));
        let body = request.body().and_then(reqwest::Body::as_bytes).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(body).unwrap(),
            json!({
                "accessKey": "test-key", "deviceName": "my desk",
            })
        );
    }

    #[tokio::test]
    async fn access_key_start_keeps_the_secret_in_pending_and_reuses_expiry_polling() {
        let expires_at = now() + 300;
        let started = serde_json::from_value(json!({
            "transactionId": "access-key-txn",
            "transactionSecret": "test-transaction-secret",
            "expiresAt": expires_at,
            "pollIntervalSeconds": 4,
        }))
        .unwrap();
        let (entry, public) = validate_access_key_start(started).unwrap();
        let public = register_pending_auth(entry, public).await;
        assert_eq!(
            serde_json::to_value(&public).unwrap(),
            json!({
                "transactionId": "access-key-txn",
                "authorizationUrl": "",
                "expiresAt": expires_at,
                "pollIntervalSeconds": 4,
            })
        );
        {
            let mut transactions = pending().lock().await;
            let entry = transactions.get_mut(&public.transaction_id).unwrap();
            assert_eq!(entry.request.transaction_id, public.transaction_id);
            assert_eq!(entry.request.transaction_secret, "test-transaction-secret");
            assert!(!format!("{:?}", entry.request).contains("test-transaction-secret"));
            entry.expires_at = now();
        }
        let response = poll_auth_flow(GitHubAuthPollRequest {
            transaction_id: public.transaction_id.clone(),
        })
        .await
        .unwrap();
        assert_eq!(response.status, "expired");
        assert!(!pending().lock().await.contains_key(&public.transaction_id));
    }

    #[test]
    fn access_key_start_rejects_invalid_transactions() {
        for (id, secret, expires_at, interval) in [
            ("", "test-secret", now() + 300, 3),
            ("txn", "  ", now() + 300, 3),
            ("txn", "test-secret", now(), 3),
            ("txn", "test-secret", now() + 300, 0),
        ] {
            assert!(matches!(
                validate_access_key_start(AccessKeyAuthStart {
                    transaction_id: id.into(),
                    transaction_secret: secret.into(),
                    expires_at,
                    poll_interval_seconds: interval,
                }),
                Err(error) if error.code == "invalid_access_key_response"
            ));
        }
    }
}
