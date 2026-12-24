//! JBots-only control plane. Both consumers use the same local authority;
//! no upstream identity URL or network fallback is constructed here.
pub(crate) mod link;
use crate::{identity::IdentityVerifier, jbots, mesh_issuer};
use axum::{Extension, Router};
pub use link::local_link_router;
use std::{path::Path, sync::Arc, time::Instant};

pub async fn build_jbots_router(
    origin: &str,
    identity_path: &Path,
    directory: Arc<crate::db::DbPool>,
    issuer: mesh_issuer::MeshIssuerConfig,
    version: &'static str,
) -> anyhow::Result<Router> {
    let url = reqwest::Url::parse(origin)?;
    anyhow::ensure!(
        url.scheme() == "https" && url.origin().ascii_serialization() == origin,
        "Expected a canonical HTTPS origin without a path"
    );
    let accounts = jbots::router(&format!("{origin}/account"), identity_path).await?;
    let verifier = IdentityVerifier::Groups(jbots::open_pool(identity_path).await?);
    jbots::enrollment::initialize(&directory).await?;
    let devices =
        crate::build_directory_router(Instant::now(), directory, version, vec![origin.to_owned()])
            .layer(Extension(verifier.clone()));
    Ok(mesh_issuer::validated_router(issuer, verifier)?
        .nest("/account", accounts)
        .nest("/directory", devices))
}

#[cfg(test)]
mod tests;

/// Native clients resolve the fixed WebSocket path against their own trusted
/// HTTPS endpoint. Neither Host nor forwarded headers determine peer addresses.
pub async fn build_nas_router(
    identity: &Path,
    directory: Arc<crate::db::DbPool>,
    key: [u8; 32],
    version: &'static str,
    link_port: u16,
) -> anyhow::Result<Router> {
    let pool = jbots::open_pool(identity).await?;
    let verifier = IdentityVerifier::Groups(pool.clone());
    let issuer = mesh_issuer::MeshIssuerConfig {
        key,
        peers: vec!["/mesh/et/".into()],
        easytier_version: "2.7.1".into(),
    };
    jbots::enrollment::initialize(&directory).await?;
    let admission = link::NasLink {
        identity_path: tokio::fs::canonicalize(identity).await?,
        identity: pool.clone(),
        directory: directory.clone(),
        verifier: crate::link_token::JoinTokenSigner::from_issuer_key(&key).verifier(),
    };
    let revocations = jbots::revocations::router(pool.clone(), directory.clone());
    let devices = crate::build_directory_router(Instant::now(), directory, version, vec![])
        .layer(Extension(verifier.clone()))
        .merge(revocations);
    Ok(mesh_issuer::router_with_verifier(issuer, verifier)
        .layer(Extension(admission.clone()))
        .nest("/account", jbots::native_router(pool))
        .nest("/directory", devices)
        .merge(link::nas_router(link_port, admission))
        .layer(axum::middleware::from_fn(
            |req: axum::extract::Request, next: axum::middleware::Next| async move {
                use axum::{http::StatusCode, response::IntoResponse};
                if req.uri().path().starts_with("/directory/api/internal/") {
                    return StatusCode::NOT_FOUND.into_response();
                }
                next.run(req).await
            },
        )))
}
