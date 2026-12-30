//! The official text API bases shared by configuration and provider adapters.
//! Legacy bases serve all three protocols. The inference bases split Messages
//! from Chat Completions and Responses.
use super::RemoteModelRouting;

pub const SUPPORTED_FORMATS: [&str; 3] = ["openai", "responses", "anthropic"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Endpoint {
    Zen,
    LegacyGo,
    Console,
    Go,
}

impl Endpoint {
    pub const fn openai(self) -> &'static str {
        match self {
            Self::Zen => "https://opencode.ai/zen/v1",
            Self::LegacyGo => "https://opencode.ai/zen/go/v1",
            Self::Console => "https://opencode.ai/inference/openai/v1",
            Self::Go => "https://opencode.ai/inference/go/openai/v1",
        }
    }

    pub const fn anthropic(self) -> &'static str {
        match self {
            Self::Zen | Self::LegacyGo => self.openai(),
            Self::Console => "https://opencode.ai/inference/anthropic",
            Self::Go => "https://opencode.ai/inference/go/anthropic",
        }
    }

    /// Match bases only. Custom paths, explicit request URLs and '#' overrides
    /// must never be rewritten or used to discover models on a different host.
    pub fn from_base(base: &str) -> Option<Self> {
        let base = base.trim().trim_end_matches('/');
        [Self::Zen, Self::LegacyGo, Self::Console, Self::Go]
            .into_iter()
            .find(|endpoint| base == endpoint.openai() || base == endpoint.anthropic())
    }

    /// Only split bases need a protocol selector. Legacy aliases remain
    /// unchanged when editing a saved connection.
    pub fn protocol_base_urls(self) -> std::collections::BTreeMap<String, String> {
        if self.openai() == self.anthropic() {
            return Default::default();
        }
        SUPPORTED_FORMATS
            .into_iter()
            .filter_map(|format| self.route(format))
            .map(|route| (route.format, route.base_url))
            .collect()
    }

    pub fn route(self, format: &str) -> Option<RemoteModelRouting> {
        let (format, base, resource) = match format.trim().to_ascii_lowercase().as_str() {
            "openai" => ("openai", self.openai(), "chat/completions"),
            "response" | "responses" => ("responses", self.openai(), "responses"),
            "anthropic" => {
                let base = self.anthropic();
                let path = if base.ends_with("/v1") {
                    "messages"
                } else {
                    "v1/messages"
                };
                ("anthropic", base, path)
            }
            _ => return None,
        };
        Some(RemoteModelRouting {
            format: format.into(),
            base_url: base.into(),
            request_url: format!("{base}/{resource}"),
        })
    }
}

pub fn resolve(base: &str, format: &str) -> Option<RemoteModelRouting> {
    Endpoint::from_base(base)?.route(format)
}
