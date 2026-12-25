//! Update discovery and verified FPK download on the fnOS admin listener only.
use axum::{
    http::{header, HeaderValue, Method, StatusCode},
    middleware,
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use openbitfun_relay_service::jbots_admin;
use openbitfun_services_core::jbots_updates::{check, InstalledVersion, Report, Target};
use std::path::PathBuf;

#[cfg(test)]
#[path = "updates_tests.rs"]
mod tests;

const VERSION_HEADER: &str = "x-jbots-fnos-version";

pub(super) fn with_routes(
    admin: jbots_admin::Admin,
    identity: PathBuf,
    root: PathBuf,
    version: Option<&'static str>,
) -> Router {
    let version = version.filter(|v| !v.is_empty());
    let version_header = version
        .and_then(|v| HeaderValue::from_str(v).ok())
        .unwrap_or_else(|| HeaderValue::from_static(""));
    let download_root = root.clone();
    let download = post(move |Json(input): Json<serde_json::Value>| {
        let root = download_root.clone();
        async move {
            let Some(expected) = input["url"].as_str().filter(|url| !url.is_empty()) else {
                return StatusCode::BAD_REQUEST.into_response();
            };
            let Some(version) = version else {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            };
            // The supplied URL only confirms a previously displayed selection. The host
            // downloads the fresh signed catalog's own FPK URL, never this parameter.
            let package = match openbitfun_services_core::jbots_updates::prepare(
                &root,
                Target::FnosX64,
                InstalledVersion::Semver(version),
                expected,
                false,
            )
            .await
            {
                Ok(package) => package,
                Err("busy") => return StatusCode::TOO_MANY_REQUESTS.into_response(),
                Err(_) => return StatusCode::PRECONDITION_FAILED.into_response(),
            };
            let Some(url) = package.report.url.as_deref().filter(|url| *url == expected) else {
                return StatusCode::PRECONDITION_FAILED.into_response();
            };
            let name = url.rsplit('/').next().unwrap_or_default();
            let Ok(attachment) = HeaderValue::from_str(&format!("attachment; filename=\"{name}\""))
            else {
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            };
            let Ok(digest) = HeaderValue::from_str(&package.sha256) else {
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            };
            let path = package.path.clone();
            match jbots_admin::stream_verified_package(&path, package).await {
                Ok(mut response) => {
                    let headers = response.headers_mut();
                    headers.insert(header::CONTENT_DISPOSITION, attachment);
                    headers.insert(
                        header::CONTENT_TYPE,
                        HeaderValue::from_static("application/octet-stream"),
                    );
                    headers.insert("x-jbots-sha256", digest);
                    response
                }
                Err(code) => code.into_response(),
            }
        }
    });
    let check_update = post(move || {
        let root = root.clone();
        async move {
            let Some(version) = version else {
                return Json(Report::failed("installed"));
            };
            Json(
                check(
                    &root,
                    Target::FnosX64,
                    InstalledVersion::Semver(version),
                    true,
                )
                .await,
            )
        }
    });
    let updates = Router::new()
        .route("/check", check_update)
        .route("/download", download);
    jbots_admin::nas_router_with_updates(admin, identity, updates).layer(middleware::map_response(
        move |method: Method, mut response: Response| {
            let version_header = version_header.clone();
            async move {
                // The authenticated groups GET carries the local version without checking the catalog.
                if method == Method::GET && response.status().is_success() {
                    response
                        .headers_mut()
                        .insert(VERSION_HEADER, version_header);
                }
                response
            }
        },
    ))
}
