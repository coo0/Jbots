//! fnOS release discovery on the private admin gateway only.
use axum::{
    http::{HeaderValue, Method},
    middleware,
    response::Response,
    Router,
};
use openbitfun_relay_service::jbots_admin;
use std::path::PathBuf;

#[cfg(test)]
#[path = "updates_tests.rs"]
mod tests;

const VERSION_HEADER: &str = "x-jbots-fnos-version";

pub(super) fn with_routes(
    port: u16,
    identity: PathBuf,
    version: Option<&'static str>,
) -> anyhow::Result<Router> {
    let version = version.filter(|v| !v.is_empty());
    let version_header = version
        .and_then(|v| HeaderValue::from_str(v).ok())
        .unwrap_or_else(|| HeaderValue::from_static(""));
    let updates = jbots_admin::release_routes(version);
    Ok(
        jbots_admin::gateway_router(identity, port, Some(updates))?.layer(
            middleware::map_response(move |method: Method, mut response: Response| {
                let version_header = version_header.clone();
                async move {
                    // The authenticated groups GET carries the local version without querying GitHub.
                    if method == Method::GET && response.status().is_success() {
                        response
                            .headers_mut()
                            .insert(VERSION_HEADER, version_header);
                    }
                    response
                }
            }),
        ),
    )
}
