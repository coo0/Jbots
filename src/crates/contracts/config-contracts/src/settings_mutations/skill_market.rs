//! The marketplace editor only sees whether a token is configured on its host.
use crate::SkillMarketSource;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const SOURCES_PATH: &str = "app.skill_market.sources";

/// Shared by the editor and the actual marketplace clients. Environment
/// overrides are resolved only when making a request.
pub fn deployment_root(value: &str) -> Result<String, String> {
    let url = url::Url::parse(value.trim()).map_err(|_| "Invalid marketplace URL")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("Marketplace URL must be an HTTP(S) deployment root without credentials, query or fragment".into());
    }
    Ok(url.as_str().trim_end_matches('/').into())
}

pub fn same_deployment(source: &SkillMarketSource, provider: &str, url: &str) -> bool {
    source.provider == provider
        && matches!((deployment_root(&source.url), deployment_root(url)), (Ok(a), Ok(b)) if a == b)
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct SourceView {
    id: String,
    name: String,
    provider: String,
    url: String,
    enabled: bool,
    has_token: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    token_revision: Option<String>,
}

fn source_views(sources: &[SkillMarketSource], revision: &str) -> Vec<SourceView> {
    sources
        .iter()
        .map(|source| SourceView {
            id: source.id.clone(),
            name: source.name.clone(),
            provider: source.provider.clone(),
            url: source.url.clone(),
            enabled: source.enabled,
            has_token: !source.api_token.is_empty(),
            token_revision: (!source.api_token.is_empty()).then(|| revision.to_owned()),
        })
        .collect()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillMarketSettings {
    sources: Vec<SourceView>,
    new_source: SourceEdit,
}

impl SkillMarketSettings {
    pub fn new(sources: &[SkillMarketSource], revision: &str) -> Self {
        let defaults = SkillMarketSource::default();
        Self {
            sources: source_views(sources, revision),
            new_source: SourceEdit {
                id: None,
                name: String::new(),
                provider: defaults.provider,
                url: String::new(),
                enabled: defaults.enabled,
                api_token: None,
            },
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SourceEdit {
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    name: String,
    provider: String,
    url: String,
    enabled: bool,
    /// Omitted keeps the host's current token. An explicit empty string clears it.
    #[serde(skip_serializing)]
    api_token: Option<String>,
}

#[derive(Deserialize)]
pub struct SetSkillMarketSourcesRequest {
    expected: Vec<SourceView>,
    sources: Vec<SourceEdit>,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum SkillMarketSaveResult {
    Saved { settings: SkillMarketSettings },
    Conflict,
    InvalidUrl { index: usize },
    InvalidProvider { index: usize },
    ConfirmToken { index: usize },
}

impl SetSkillMarketSourcesRequest {
    /// Resolve the whole edit against the locked, committed snapshot.
    pub fn into_sources(
        self,
        current: &[SkillMarketSource],
        revision: &str,
        mut mint_id: impl FnMut() -> String,
    ) -> Result<Vec<SkillMarketSource>, SkillMarketSaveResult> {
        use SkillMarketSaveResult::*;
        if source_views(current, revision) != self.expected {
            return Err(Conflict);
        }
        let mut next = Vec::with_capacity(self.sources.len());
        let mut ids = HashSet::new();
        for (index, edit) in self.sources.into_iter().enumerate() {
            let existing = match &edit.id {
                Some(id) => match current.iter().find(|source| source.id == *id) {
                    Some(source) if ids.insert(id.clone()) => Some(source),
                    _ => return Err(Conflict),
                },
                None => None,
            };
            if !matches!(edit.provider.as_str(), "skills-sh" | "skillhub")
                && !existing.is_some_and(|source| source.provider == edit.provider)
            {
                return Err(InvalidProvider { index });
            }
            let Ok(url) = deployment_root(&edit.url) else {
                return Err(InvalidUrl { index });
            };
            // Older account-sync receivers match local tokens by ID alone.
            // Even an explicit replacement token must not rebind that ID.
            let same = existing.filter(|source| same_deployment(source, &edit.provider, &url));
            let api_token = match (edit.api_token, existing) {
                (Some(token), _) => token.trim().to_owned(),
                (None, Some(source)) if !source.api_token.is_empty() => {
                    if same.is_none() {
                        return Err(ConfirmToken { index });
                    }
                    source.api_token.clone()
                }
                _ => String::new(),
            };
            let name = edit.name.trim();
            next.push(SkillMarketSource {
                id: same
                    .map(|source| source.id.clone())
                    .unwrap_or_else(&mut mint_id),
                name: if name.is_empty() {
                    url.clone()
                } else {
                    name.into()
                },
                provider: edit.provider,
                url,
                enabled: edit.enabled,
                api_token,
            });
        }
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, to_value};

    #[test]
    fn skill_market_rejects_invalid_urls_atomically_and_requires_explicit_token_changes() {
        let sources = vec![SkillMarketSource {
            api_token: "stored".into(),
            ..Default::default()
        }];
        let expected = to_value(source_views(&sources, "revision")).unwrap();
        let mut edit = json!({"expected": expected, "sources": [expected[0], {
            "name": "Internal", "provider": "skills-sh", "enabled": false
        }]});
        let apply = |edit: &serde_json::Value| {
            let mut ids = ["replacement", "new"].into_iter();
            serde_json::from_value::<SetSkillMarketSourcesRequest>(edit.clone())
                .unwrap()
                .into_sources(&sources, "revision", || ids.next().unwrap().into())
        };
        edit["sources"][0]["name"] = json!("Renamed");
        for url in [
            "",
            "file:///tmp/test",
            "https://u:p@a",
            "https://a?q=1",
            "https://a#x",
        ] {
            edit["sources"][1]["url"] = json!(url);
            assert!(matches!(
                apply(&edit),
                Err(SkillMarketSaveResult::InvalidUrl { index: 1 })
            ));
            assert_eq!(
                to_value(source_views(&sources, "revision")).unwrap(),
                expected
            );
        }
        edit["sources"][1]["url"] = json!("http://localhost:8080/hub");
        edit["sources"][0]["url"] = json!("https://new.example");
        assert!(matches!(
            apply(&edit),
            Err(SkillMarketSaveResult::ConfirmToken { index: 0 })
        ));
        assert_eq!(sources[0].api_token, "stored");
        edit["sources"][0]["apiToken"] = json!("");
        let next = apply(&edit).ok().unwrap();
        assert_eq!(next[0].id, "replacement");
        assert!(next[0].api_token.is_empty());
        assert_eq!(next[1].id, "new");
        assert!(!next[1].enabled);
    }

    #[test]
    fn skill_market_identity_follows_the_normalized_deployment_and_provider() {
        let sources = [SkillMarketSource {
            id: "team".into(),
            url: "https://team.example/hub".into(),
            ..Default::default()
        }];
        let expected = to_value(source_views(&sources, "revision")).unwrap();
        let edit = |provider: &str, url: &str| {
            let request = json!({"expected": expected, "sources": [{
                "id": "team", "name": "Renamed", "enabled": false, "provider": provider, "url": url
            }]});
            serde_json::from_value::<SetSkillMarketSourcesRequest>(request)
                .unwrap()
                .into_sources(&sources, "revision", || "fresh".into())
                .ok()
                .unwrap()
        };
        assert_eq!(
            edit("skills-sh", " https://TEAM.example:443/hub/// ")[0].id,
            "team"
        );
        assert_eq!(
            edit("skills-sh", "https://team.example/other")[0].id,
            "fresh"
        );
        assert_eq!(edit("skillhub", "https://team.example/hub")[0].id, "fresh");
    }
}
