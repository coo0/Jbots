use reqwest::{redirect::Policy, Client, Response, StatusCode};
use std::{error::Error, io, time::Duration};

#[cfg(all(target_os = "linux", feature = "process-runtime"))]
#[path = "proxy.rs"]
mod proxy;

pub(super) async fn client(
    resource: &'static str,
    redirects: Policy,
    total_secs: u64,
    read_secs: u64,
) -> Result<Client, &'static str> {
    let builder = Client::builder()
        .tls_backend_preconfigured(crate::tls_provider::bundled_tls_client_config(&[
            b"http/1.1",
        ]))
        .https_only(true)
        .referer(false)
        .redirect(redirects)
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(read_secs))
        .timeout(Duration::from_secs(total_secs));
    #[cfg(all(target_os = "linux", feature = "process-runtime"))]
    let builder = match proxy::gnome_https().await {
        Some(proxy) => builder.proxy(proxy),
        None => builder,
    };
    builder
        .build()
        .map_err(|error| Failure::transport("client", error, false).report(resource, 1, false))
}

// Only these fixed labels and numeric HTTP statuses reach the log. Even a
// reqwest error with its outer URL stripped can have sensitive nested causes.
#[derive(Debug)]
enum Detail {
    Client,
    Tls,
    ConnectTimeout,
    Timeout,
    Connect,
    Redirect,
    Transport,
    Http(u16),
    LengthMismatch,
}

pub(super) struct Failure {
    phase: &'static str,
    detail: Detail,
    retryable: bool,
}

impl Failure {
    pub(super) fn transport(phase: &'static str, error: reqwest::Error, retryable: bool) -> Self {
        let (detail, transient) = if phase == "client" || error.is_builder() {
            (Detail::Client, false)
        } else if error.is_redirect() {
            (Detail::Redirect, false)
        } else if is_tls_error(&error) {
            (Detail::Tls, false)
        } else if error.is_timeout() && error.is_connect() {
            (Detail::ConnectTimeout, true)
        } else if error.is_timeout() {
            (Detail::Timeout, true)
        } else if error.is_connect() {
            (Detail::Connect, true)
        } else {
            (Detail::Transport, true)
        };
        Self {
            phase,
            detail,
            retryable: retryable && transient,
        }
    }

    fn status(status: StatusCode, has_retry_after: bool) -> Self {
        Self {
            phase: "headers",
            detail: Detail::Http(status.as_u16()),
            // Do not immediately retry throttling, refusals, or a server's
            // explicit request to wait. Never retry a disallowed redirect.
            retryable: !has_retry_after && matches!(status.as_u16(), 408 | 500 | 502..=504),
        }
    }

    pub(super) fn length_mismatch() -> Self {
        Self {
            phase: "headers",
            detail: Detail::LengthMismatch,
            retryable: false,
        }
    }

    pub(super) fn report(&self, resource: &'static str, attempt: u8, retry: bool) -> &'static str {
        let phase = self.phase;
        match self.detail {
            Detail::Http(status) => log::warn!(
                "JBots update network failure: resource={resource} phase={phase} http_status={status} attempt={attempt} retry={retry}"
            ),
            ref detail => log::warn!(
                "JBots update network failure: resource={resource} phase={phase} kind={detail:?} attempt={attempt} retry={retry}"
            ),
        }
        "network"
    }
}

fn is_tls_error(error: &reqwest::Error) -> bool {
    let mut source = error.source();
    while let Some(cause) = source {
        if cause.is::<rustls::Error>()
            || cause
                .downcast_ref::<io::Error>()
                .and_then(io::Error::get_ref)
                .is_some_and(|inner| inner.is::<rustls::Error>())
        {
            return true;
        }
        source = cause.source();
    }
    false
}

pub(super) async fn get(client: &Client, url: &str) -> Result<Response, Failure> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|error| Failure::transport("request", error, true))?;
    if response.status() != StatusCode::OK {
        return Err(Failure::status(
            response.status(),
            response
                .headers()
                .contains_key(reqwest::header::RETRY_AFTER),
        ));
    }
    Ok(response)
}

// One fresh GET after a transient failure; no alternate source or stale data.
pub(super) async fn retry<T, F: std::future::Future<Output = Result<T, Failure>>>(
    resource: &'static str,
    mut request: impl FnMut(u8) -> F,
) -> Result<T, &'static str> {
    match request(1).await {
        Err(error) if error.retryable => {
            error.report(resource, 1, true);
            request(2)
                .await
                .map_err(|error| error.report(resource, 2, false))
        }
        Err(error) => Err(error.report(resource, 1, false)),
        Ok(result) => Ok(result),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn retries_transient_status_at_most_once() {
        let mut attempts = 0;
        let result = retry("catalog", |_| {
            attempts += 1;
            std::future::ready(if attempts == 1 {
                Err(Failure::status(StatusCode::BAD_GATEWAY, false))
            } else {
                Ok("fresh response")
            })
        })
        .await;
        assert_eq!(result, Ok("fresh response"));
        assert_eq!(attempts, 2);

        attempts = 0;
        let result = retry("catalog", |_| {
            attempts += 1;
            std::future::ready(Err::<(), _>(Failure::status(
                StatusCode::GATEWAY_TIMEOUT,
                false,
            )))
        })
        .await;
        assert_eq!(result, Err("network"));
        assert_eq!(attempts, 2);
    }

    #[tokio::test]
    async fn does_not_retry_redirects_rate_limits_or_invalid_lengths() {
        for failure in [
            Failure::status(StatusCode::FOUND, false),
            Failure::status(StatusCode::FORBIDDEN, false),
            Failure::status(StatusCode::TOO_MANY_REQUESTS, false),
            Failure::status(StatusCode::SERVICE_UNAVAILABLE, true),
            Failure::length_mismatch(),
        ] {
            let mut first = Some(failure);
            assert_eq!(
                retry("asset", |_| std::future::ready(Err::<(), _>(
                    first.take().unwrap()
                )))
                .await,
                Err("network")
            );
        }
    }
}
