//! fnOS owns installation. Only query public release metadata, never fetch an asset.
use axum::{http::StatusCode, routing::post, Json, Router};
use serde::Deserialize;
use serde_json::json;
use std::{
    future::Future,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

const DAY: Duration = Duration::from_secs(24 * 3600);

#[derive(Deserialize)]
struct Release {
    draft: bool,
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: u64,
}

fn version(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.split('.');
    let mut result = [0; 3];
    for part in &mut result {
        let raw = parts.next()?;
        *part = raw.parse().ok()?;
        if part.to_string() != raw {
            return None;
        }
    }
    (parts.next().is_none() && result[0] > 0 && result[1] < 1000 && result[2] < 1000)
        .then_some(result)
}

impl Release {
    fn candidate(&self) -> Option<[u32; 3]> {
        let tag = self.tag_name.strip_prefix("jbots-v")?;
        let number = version(tag)?;
        let name = format!("JBots-Server-{tag}-x86_64-debug.fpk");
        (!self.draft
            && self
                .assets
                .iter()
                .any(|a| a.name == name && a.state == "uploaded" && a.size > 0))
        .then_some(number)
    }
}

async fn latest() -> anyhow::Result<[u32; 3]> {
    let client = crate::identity::https_client()?;
    let mut best = None;
    for page in 1.. {
        let response = client
            .get(format!(
                "https://api.github.com/repos/coo0/Jbots/releases?per_page=100&page={page}"
            ))
            .header("User-Agent", "JBots-Server")
            .send()
            .await?;
        anyhow::ensure!(
            response.status() == reqwest::StatusCode::OK,
            "Release listing failed"
        );
        let more = response
            .headers()
            .get("link")
            .is_some_and(|v| v.to_str().is_ok_and(|s| s.contains("rel=\"next\"")));
        let releases: Vec<Release> = response.json().await?;
        best = best.max(releases.iter().filter_map(Release::candidate).max());
        if !more {
            break;
        }
    }
    best.ok_or_else(|| anyhow::anyhow!("No fnOS release found"))
}

#[derive(Default)]
struct Cache(Option<(Instant, Option<String>)>);

impl Cache {
    async fn check(
        &mut self,
        manual: bool,
        installed: [u32; 3],
        fetch: impl Future<Output = anyhow::Result<[u32; 3]>>,
    ) -> anyhow::Result<serde_json::Value> {
        if let Some((at, value)) = &self.0 {
            if !manual && at.elapsed() < DAY {
                return Ok(json!({"version":value,"cached":true}));
            }
        }
        let newest = tokio::time::timeout(Duration::from_secs(12), fetch).await??;
        let value =
            (newest > installed).then(|| format!("{}.{}.{}", newest[0], newest[1], newest[2]));
        let result = json!({"version":value,"cached":false});
        self.0 = Some((Instant::now(), value));
        Ok(result)
    }
}

pub fn release_routes(installed: Option<&str>) -> Router {
    let installed = installed.and_then(version);
    let cache = Arc::new(Mutex::new(Cache::default()));
    Router::new().route(
        "/check",
        post(move |Json(request): Json<serde_json::Value>| {
            let cache = cache.clone();
            async move {
                let manual = request["manual"].as_bool().ok_or(StatusCode::BAD_REQUEST)?;
                let installed = installed.ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
                let mut cache = cache.lock().await;
                cache
                    .check(manual, installed, latest())
                    .await
                    .map(Json)
                    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
            }
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_matching_fpk_including_previews() {
        let mut r: Release = serde_json::from_value(json!({"draft":false,"prerelease":true,"tag_name":"jbots-v2.0.10","assets":[{"name":"JBots-Server-2.0.10-x86_64-debug.fpk","size":42,"state":"uploaded"}]})).unwrap();
        assert!(r.candidate() > version("2.0.9"));
        r.draft = true;
        assert_eq!(r.candidate(), None);
        r.draft = false;
        r.tag_name = "jbots-v2.0.11".into();
        assert_eq!(r.candidate(), None);
        for bad in ["2.0.1-rc", "2.0.01", "2.0", "2.0.0.1", "2.0.+1", "2.0.1000"] {
            assert_eq!(version(bad), None);
        }
    }

    #[tokio::test]
    async fn manual_bypasses_cache_failure_preserves_success_and_expired_results_refresh() {
        let mut cache = Cache::default();
        let local = [2, 0, 9];
        let fail = || async { anyhow::bail!("offline") };
        assert!(cache.check(false, local, fail()).await.is_err());
        assert_eq!(
            cache
                .check(false, local, async { Ok([2, 0, 10]) })
                .await
                .unwrap()["version"],
            "2.0.10"
        );
        assert!(cache.check(true, local, fail()).await.is_err());
        assert_eq!(
            cache.check(false, local, fail()).await.unwrap(),
            json!({"version":"2.0.10","cached":true})
        );
        cache.0.as_mut().unwrap().0 -= DAY;
        assert_eq!(
            cache
                .check(false, local, async { Ok(local) })
                .await
                .unwrap(),
            json!({"version":null,"cached":false})
        );
        assert!(cache
            .check(true, local, async { Ok([2, 0, 8]) })
            .await
            .unwrap()["version"]
            .is_null());
    }
}
