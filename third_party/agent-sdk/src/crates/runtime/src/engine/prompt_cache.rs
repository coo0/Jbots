use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const PROMPT_CACHE_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_PROMPT_CACHE_PERSISTENCE_TTL: Duration = Duration::from_secs(60 * 60 * 24);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptCachePolicy {
    pub cache_ttl: Option<Duration>,
    pub persistence_ttl: Option<Duration>,
}

impl Default for PromptCachePolicy {
    fn default() -> Self {
        Self {
            cache_ttl: None,
            persistence_ttl: Some(DEFAULT_PROMPT_CACHE_PERSISTENCE_TTL),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemPromptCacheIdentity {
    pub scope_key: String,
}

impl SystemPromptCacheIdentity {
    pub fn new(scope_key: impl Into<String>) -> Self {
        Self {
            scope_key: scope_key.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserContextCacheIdentity {
    pub scope_key: String,
}

impl UserContextCacheIdentity {
    pub fn new(scope_key: impl Into<String>) -> Self {
        Self {
            scope_key: scope_key.into(),
        }
    }
}

pub fn prompt_cache_scope_key(
    system_prompt: &SystemPromptCacheIdentity,
    user_context: &UserContextCacheIdentity,
) -> String {
    format!("{}||{}", system_prompt.scope_key, user_context.scope_key)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedPromptText {
    pub content: String,
    pub created_at_ms: u64,
}

impl CachedPromptText {
    pub fn new(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            created_at_ms: current_time_ms(),
        }
    }

    pub fn is_expired(&self, ttl: Option<Duration>, now_ms: u64) -> bool {
        ttl.is_some_and(|ttl| {
            let ttl_ms = ttl.as_millis().try_into().unwrap_or(u64::MAX);
            now_ms.saturating_sub(self.created_at_ms) >= ttl_ms
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedSystemPrompt {
    #[serde(flatten)]
    pub text: CachedPromptText,
    pub identity: SystemPromptCacheIdentity,
}

impl CachedSystemPrompt {
    pub fn new(identity: SystemPromptCacheIdentity, content: impl Into<String>) -> Self {
        Self {
            text: CachedPromptText::new(content),
            identity,
        }
    }

    pub fn is_usable(
        &self,
        identity: &SystemPromptCacheIdentity,
        ttl: Option<Duration>,
        now_ms: u64,
    ) -> bool {
        self.identity == *identity && !self.text.is_expired(ttl, now_ms)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedUserContext {
    #[serde(flatten)]
    pub text: CachedPromptText,
    pub identity: UserContextCacheIdentity,
}

impl CachedUserContext {
    pub fn new(identity: UserContextCacheIdentity, content: impl Into<String>) -> Self {
        Self {
            text: CachedPromptText::new(content),
            identity,
        }
    }

    pub fn is_usable(
        &self,
        identity: &UserContextCacheIdentity,
        ttl: Option<Duration>,
        now_ms: u64,
    ) -> bool {
        self.identity == *identity && !self.text.is_expired(ttl, now_ms)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeContextCacheIdentity {
    pub scope_key: String,
}

impl RuntimeContextCacheIdentity {
    pub fn new(scope_key: impl Into<String>) -> Self {
        Self {
            scope_key: scope_key.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedRuntimeContext {
    #[serde(flatten)]
    pub text: CachedPromptText,
    pub identity: RuntimeContextCacheIdentity,
}

impl CachedRuntimeContext {
    pub fn new(identity: RuntimeContextCacheIdentity, content: impl Into<String>) -> Self {
        Self {
            text: CachedPromptText::new(content),
            identity,
        }
    }

    pub fn is_usable(
        &self,
        identity: &RuntimeContextCacheIdentity,
        ttl: Option<Duration>,
        now_ms: u64,
    ) -> bool {
        self.identity == *identity && !self.text.is_expired(ttl, now_ms)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PtcToolCallingGuideCacheIdentity {
    pub scope_key: String,
}

impl PtcToolCallingGuideCacheIdentity {
    pub fn new(scope_key: impl Into<String>) -> Self {
        Self {
            scope_key: scope_key.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedPtcToolCallingGuide {
    #[serde(flatten)]
    pub text: CachedPromptText,
    pub identity: PtcToolCallingGuideCacheIdentity,
}

impl CachedPtcToolCallingGuide {
    pub fn new(identity: PtcToolCallingGuideCacheIdentity, content: impl Into<String>) -> Self {
        Self {
            text: CachedPromptText::new(content),
            identity,
        }
    }

    pub fn is_usable(
        &self,
        identity: &PtcToolCallingGuideCacheIdentity,
        ttl: Option<Duration>,
        now_ms: u64,
    ) -> bool {
        self.identity == *identity && !self.text.is_expired(ttl, now_ms)
    }
}

const MAX_PROMPT_CACHE_VARIANTS: usize = 8;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPromptCache {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<CachedSystemPrompt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_context: Option<CachedUserContext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_context: Option<CachedRuntimeContext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ptc_tool_calling_guide: Option<CachedPtcToolCallingGuide>,
    /// Secondary cache slots preserving earlier identities within the same
    /// session (for example when smart routing alternates between primary and
    /// economy models or when capabilities shift temporarily). Backward-
    /// compatible with older single-slot snapshots.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub system_prompt_variants: Vec<CachedSystemPrompt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub user_context_variants: Vec<CachedUserContext>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runtime_context_variants: Vec<CachedRuntimeContext>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ptc_tool_calling_guide_variants: Vec<CachedPtcToolCallingGuide>,
}

fn remove_matching_entries<T>(
    active: &mut Option<T>,
    variants: &mut Vec<T>,
    remove: impl Fn(&T) -> bool,
) -> bool {
    let removed_active = active.as_ref().is_some_and(&remove);
    if removed_active {
        *active = None;
    }
    let before = variants.len();
    variants.retain(|entry| !remove(entry));
    removed_active || variants.len() != before
}

fn store_variant_entry<T, Id: PartialEq>(
    active: &mut Option<T>,
    variants: &mut Vec<T>,
    entry: T,
    identity_of: impl Fn(&T) -> &Id,
) {
    variants.retain(|existing| identity_of(existing) != identity_of(&entry));
    if let Some(previous) = active.replace(entry) {
        if identity_of(&previous) != identity_of(active.as_ref().expect("active just set")) {
            variants.retain(|existing| identity_of(existing) != identity_of(&previous));
            variants.push(previous);
            if variants.len() > MAX_PROMPT_CACHE_VARIANTS {
                let overflow = variants.len() - MAX_PROMPT_CACHE_VARIANTS;
                variants.drain(..overflow);
            }
        }
    }
}

impl SessionPromptCache {
    pub fn find_system_prompt(
        &self,
        identity: &SystemPromptCacheIdentity,
    ) -> Option<&CachedPromptText> {
        self.system_prompt
            .iter()
            .chain(&self.system_prompt_variants)
            .find(|entry| entry.identity == *identity)
            .map(|entry| &entry.text)
    }

    pub fn find_user_context(
        &self,
        identity: &UserContextCacheIdentity,
    ) -> Option<&CachedPromptText> {
        self.user_context
            .iter()
            .chain(&self.user_context_variants)
            .find(|entry| entry.identity == *identity)
            .map(|entry| &entry.text)
    }

    pub fn find_runtime_context(
        &self,
        identity: &RuntimeContextCacheIdentity,
    ) -> Option<&CachedPromptText> {
        self.runtime_context
            .iter()
            .chain(&self.runtime_context_variants)
            .find(|entry| entry.identity == *identity)
            .map(|entry| &entry.text)
    }

    pub fn find_ptc_tool_calling_guide(
        &self,
        identity: &PtcToolCallingGuideCacheIdentity,
    ) -> Option<&CachedPromptText> {
        self.ptc_tool_calling_guide
            .iter()
            .chain(&self.ptc_tool_calling_guide_variants)
            .find(|entry| entry.identity == *identity)
            .map(|entry| &entry.text)
    }

    pub fn apply_persistence_ttl(&mut self, ttl: Option<Duration>) -> bool {
        let now_ms = current_time_ms();
        self.remove_matching(PromptCacheScope::All, |text| text.is_expired(ttl, now_ms))
    }

    fn remove_matching(
        &mut self,
        scope: PromptCacheScope,
        remove: impl Fn(&CachedPromptText) -> bool,
    ) -> bool {
        let mut changed = false;
        if scope.clears_system_prompt() {
            changed |= remove_matching_entries(
                &mut self.system_prompt,
                &mut self.system_prompt_variants,
                |entry| remove(&entry.text),
            );
        }
        if scope.clears_user_context() {
            changed |= remove_matching_entries(
                &mut self.user_context,
                &mut self.user_context_variants,
                |entry| remove(&entry.text),
            );
        }
        if scope.clears_runtime_context() {
            changed |= remove_matching_entries(
                &mut self.runtime_context,
                &mut self.runtime_context_variants,
                |entry| remove(&entry.text),
            );
        }
        if scope.clears_ptc_tool_calling_guide() {
            changed |= remove_matching_entries(
                &mut self.ptc_tool_calling_guide,
                &mut self.ptc_tool_calling_guide_variants,
                |entry| remove(&entry.text),
            );
        }
        changed
    }

    pub fn is_empty(&self) -> bool {
        self.system_prompt.is_none()
            && self.user_context.is_none()
            && self.runtime_context.is_none()
            && self.ptc_tool_calling_guide.is_none()
            && self.system_prompt_variants.is_empty()
            && self.user_context_variants.is_empty()
            && self.runtime_context_variants.is_empty()
            && self.ptc_tool_calling_guide_variants.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptCachePersistenceWriteAction {
    Save,
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptCacheRestoreDecision {
    Keep(SessionPromptCache),
    SavePruned(SessionPromptCache),
    DeleteExpired,
}

impl PromptCacheRestoreDecision {
    pub fn into_cache(self) -> Option<SessionPromptCache> {
        match self {
            Self::Keep(cache) | Self::SavePruned(cache) => Some(cache),
            Self::DeleteExpired => None,
        }
    }
}

pub fn reconcile_prompt_cache_restore(
    mut cache: SessionPromptCache,
    persistence_ttl: Option<Duration>,
) -> PromptCacheRestoreDecision {
    if !cache.apply_persistence_ttl(persistence_ttl) {
        return PromptCacheRestoreDecision::Keep(cache);
    }

    if cache.is_empty() {
        PromptCacheRestoreDecision::DeleteExpired
    } else {
        PromptCacheRestoreDecision::SavePruned(cache)
    }
}

pub fn prompt_cache_persist_action(
    cache: &SessionPromptCache,
) -> PromptCachePersistenceWriteAction {
    if cache.is_empty() {
        PromptCachePersistenceWriteAction::Delete
    } else {
        PromptCachePersistenceWriteAction::Save
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptCacheScope {
    SystemPrompt,
    UserContext,
    RuntimeContext,
    PtcToolCallingGuide,
    All,
}

impl PromptCacheScope {
    fn clears_system_prompt(self) -> bool {
        matches!(self, Self::SystemPrompt | Self::All)
    }

    fn clears_user_context(self) -> bool {
        matches!(self, Self::UserContext | Self::All)
    }

    fn clears_runtime_context(self) -> bool {
        matches!(self, Self::RuntimeContext | Self::All)
    }

    fn clears_ptc_tool_calling_guide(self) -> bool {
        matches!(self, Self::PtcToolCallingGuide | Self::All)
    }
}

pub struct SessionPromptCacheStore {
    session_caches: Arc<DashMap<String, SessionPromptCache>>,
    user_context_generations: Arc<DashMap<String, u64>>,
}

pub enum PromptCacheLookup {
    Hit(String),
    Miss,
    Expired,
}

impl Default for SessionPromptCacheStore {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionPromptCacheStore {
    pub fn new() -> Self {
        Self {
            session_caches: Arc::new(DashMap::new()),
            user_context_generations: Arc::new(DashMap::new()),
        }
    }

    pub fn create_session(&self, session_id: &str) {
        self.user_context_generations
            .entry(session_id.to_string())
            .or_insert(0);
        self.session_caches
            .entry(session_id.to_string())
            .or_default();
    }

    pub fn has_session(&self, session_id: &str) -> bool {
        self.session_caches.contains_key(session_id)
    }

    pub fn replace_cache(&self, session_id: &str, cache: SessionPromptCache) {
        self.user_context_generations
            .entry(session_id.to_string())
            .or_insert(0);
        self.session_caches.insert(session_id.to_string(), cache);
    }

    pub fn get_cache(&self, session_id: &str) -> Option<SessionPromptCache> {
        self.session_caches
            .get(session_id)
            .map(|cache| cache.clone())
    }

    fn lookup(
        &self,
        session_id: &str,
        scope: PromptCacheScope,
        ttl: Option<Duration>,
        find: impl Fn(&SessionPromptCache) -> Option<&CachedPromptText>,
    ) -> PromptCacheLookup {
        let now_ms = current_time_ms();
        let Some(cache) = self.session_caches.get(session_id) else {
            return PromptCacheLookup::Miss;
        };
        let Some(text) = find(&cache) else {
            return PromptCacheLookup::Miss;
        };
        if !text.is_expired(ttl, now_ms) {
            return PromptCacheLookup::Hit(text.content.clone());
        }
        drop(cache);

        // Recheck timestamps under the write lock. Another lookup may have
        // already refreshed this identity, and sibling variants have their own TTLs.
        self.remove_matching(session_id, scope, |text| text.is_expired(ttl, now_ms));
        PromptCacheLookup::Expired
    }

    pub fn lookup_system_prompt(
        &self,
        session_id: &str,
        identity: &SystemPromptCacheIdentity,
        ttl: Option<Duration>,
    ) -> PromptCacheLookup {
        self.lookup(session_id, PromptCacheScope::SystemPrompt, ttl, |cache| {
            cache.find_system_prompt(identity)
        })
    }

    pub fn lookup_user_context(
        &self,
        session_id: &str,
        identity: &UserContextCacheIdentity,
        ttl: Option<Duration>,
    ) -> PromptCacheLookup {
        self.lookup(session_id, PromptCacheScope::UserContext, ttl, |cache| {
            cache.find_user_context(identity)
        })
    }

    pub fn lookup_runtime_context(
        &self,
        session_id: &str,
        identity: &RuntimeContextCacheIdentity,
        ttl: Option<Duration>,
    ) -> PromptCacheLookup {
        self.lookup(session_id, PromptCacheScope::RuntimeContext, ttl, |cache| {
            cache.find_runtime_context(identity)
        })
    }

    pub fn lookup_ptc_tool_calling_guide(
        &self,
        session_id: &str,
        identity: &PtcToolCallingGuideCacheIdentity,
        ttl: Option<Duration>,
    ) -> PromptCacheLookup {
        self.lookup(
            session_id,
            PromptCacheScope::PtcToolCallingGuide,
            ttl,
            |cache| cache.find_ptc_tool_calling_guide(identity),
        )
    }

    pub fn set_system_prompt(&self, session_id: &str, entry: CachedSystemPrompt) {
        if let Some(mut cache) = self.session_caches.get_mut(session_id) {
            let cache = cache.value_mut();
            store_variant_entry(
                &mut cache.system_prompt,
                &mut cache.system_prompt_variants,
                entry,
                |item| &item.identity,
            );
        } else {
            self.session_caches.insert(
                session_id.to_string(),
                SessionPromptCache {
                    system_prompt: Some(entry),
                    ..Default::default()
                },
            );
        }
    }

    pub fn set_user_context(&self, session_id: &str, entry: CachedUserContext) {
        if let Some(mut cache) = self.session_caches.get_mut(session_id) {
            let cache = cache.value_mut();
            store_variant_entry(
                &mut cache.user_context,
                &mut cache.user_context_variants,
                entry,
                |item| &item.identity,
            );
        } else {
            self.session_caches.insert(
                session_id.to_string(),
                SessionPromptCache {
                    user_context: Some(entry),
                    ..Default::default()
                },
            );
        }
    }

    pub fn set_runtime_context(&self, session_id: &str, entry: CachedRuntimeContext) {
        if let Some(mut cache) = self.session_caches.get_mut(session_id) {
            let cache = cache.value_mut();
            store_variant_entry(
                &mut cache.runtime_context,
                &mut cache.runtime_context_variants,
                entry,
                |item| &item.identity,
            );
        } else {
            self.session_caches.insert(
                session_id.to_string(),
                SessionPromptCache {
                    runtime_context: Some(entry),
                    ..Default::default()
                },
            );
        }
    }

    pub fn set_ptc_tool_calling_guide(&self, session_id: &str, entry: CachedPtcToolCallingGuide) {
        if let Some(mut cache) = self.session_caches.get_mut(session_id) {
            let cache = cache.value_mut();
            store_variant_entry(
                &mut cache.ptc_tool_calling_guide,
                &mut cache.ptc_tool_calling_guide_variants,
                entry,
                |item| &item.identity,
            );
        } else {
            self.session_caches.insert(
                session_id.to_string(),
                SessionPromptCache {
                    ptc_tool_calling_guide: Some(entry),
                    ..Default::default()
                },
            );
        }
    }

    pub fn user_context_generation(&self, session_id: &str) -> u64 {
        *self
            .user_context_generations
            .entry(session_id.to_string())
            .or_insert(0)
    }

    pub fn set_user_context_if_generation(
        &self,
        session_id: &str,
        expected_generation: u64,
        entry: CachedUserContext,
    ) -> bool {
        let generation = self
            .user_context_generations
            .entry(session_id.to_string())
            .or_insert(0);
        if *generation != expected_generation {
            return false;
        }
        self.set_user_context(session_id, entry);
        true
    }

    pub fn invalidate(&self, session_id: &str, scope: PromptCacheScope) -> bool {
        self.remove_matching(session_id, scope, |_| true)
    }

    fn remove_matching(
        &self,
        session_id: &str,
        scope: PromptCacheScope,
        remove: impl Fn(&CachedPromptText) -> bool,
    ) -> bool {
        let _user_context_generation = if scope.clears_user_context() {
            let mut generation = self
                .user_context_generations
                .entry(session_id.to_string())
                .or_insert(0);
            *generation = generation.saturating_add(1);
            Some(generation)
        } else {
            None
        };
        let Some(mut cache) = self.session_caches.get_mut(session_id) else {
            return false;
        };

        cache.remove_matching(scope, remove)
    }

    pub fn delete_session(&self, session_id: &str) {
        self.user_context_generations.remove(session_id);
        self.session_caches.remove(session_id);
    }
}

fn current_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::{
        CachedSystemPrompt, CachedUserContext, PromptCacheLookup, PromptCachePolicy,
        PromptCacheScope, SessionPromptCacheStore, SystemPromptCacheIdentity,
        UserContextCacheIdentity, DEFAULT_PROMPT_CACHE_PERSISTENCE_TTL,
    };
    use std::time::Duration;

    #[test]
    fn default_prompt_cache_policy_uses_one_day_persistence_ttl() {
        let policy = PromptCachePolicy::default();

        assert_eq!(policy.cache_ttl, None);
        assert_eq!(
            policy.persistence_ttl,
            Some(DEFAULT_PROMPT_CACHE_PERSISTENCE_TTL)
        );
    }

    #[test]
    fn system_prompt_cache_requires_matching_identity() {
        let store = SessionPromptCacheStore::new();
        store.create_session("session-1");
        store.set_system_prompt(
            "session-1",
            CachedSystemPrompt::new(
                SystemPromptCacheIdentity::new("template:standard_mode"),
                "prompt-a",
            ),
        );

        assert_eq!(
            match store.lookup_system_prompt(
                "session-1",
                &SystemPromptCacheIdentity::new("template:standard_mode"),
                None,
            ) {
                PromptCacheLookup::Hit(value) => Some(value),
                _ => None,
            },
            Some("prompt-a".to_string())
        );
        assert!(matches!(
            store.lookup_system_prompt(
                "session-1",
                &SystemPromptCacheIdentity::new("template:claw_mode"),
                None,
            ),
            PromptCacheLookup::Miss
        ));
    }

    #[test]
    fn expired_user_context_is_evicted_on_read() {
        let store = SessionPromptCacheStore::new();
        store.create_session("session-1");
        store.set_user_context(
            "session-1",
            CachedUserContext::new(
                UserContextCacheIdentity::new("workspace_context|workspace_instructions"),
                "stale context",
            ),
        );

        assert!(matches!(
            store.lookup_user_context(
                "session-1",
                &UserContextCacheIdentity::new("workspace_context|workspace_instructions"),
                Some(Duration::from_millis(0)),
            ),
            PromptCacheLookup::Expired
        ));
        assert!(store
            .get_cache("session-1")
            .expect("session cache")
            .user_context
            .is_none());
    }

    #[test]
    fn invalidate_scope_can_clear_all_cached_prompt_parts() {
        let store = SessionPromptCacheStore::new();
        store.create_session("session-1");
        store.set_system_prompt(
            "session-1",
            CachedSystemPrompt::new(
                SystemPromptCacheIdentity::new("template:standard_mode"),
                "prompt-a",
            ),
        );
        store.set_user_context(
            "session-1",
            CachedUserContext::new(
                UserContextCacheIdentity::new("workspace_context"),
                "context",
            ),
        );

        assert!(store.invalidate("session-1", PromptCacheScope::All));

        let cache = store.get_cache("session-1").expect("session cache");
        assert!(cache.system_prompt.is_none());
        assert!(cache.user_context.is_none());
    }

    #[test]
    fn invalidation_rejects_a_stale_user_context_write_even_when_cache_is_empty() {
        let store = SessionPromptCacheStore::new();
        store.create_session("session-1");
        let generation = store.user_context_generation("session-1");

        assert!(!store.invalidate("session-1", PromptCacheScope::UserContext));
        assert!(!store.set_user_context_if_generation(
            "session-1",
            generation,
            CachedUserContext::new(UserContextCacheIdentity::new("workspace_context"), "stale"),
        ));
        assert!(store
            .get_cache("session-1")
            .expect("session cache")
            .user_context
            .is_none());
    }

    #[test]
    fn expired_variant_does_not_evict_a_fresh_prompt_or_context() {
        let store = SessionPromptCacheStore::new();
        let ttl = Some(Duration::from_secs(3600));
        let old = SystemPromptCacheIdentity::new("old");
        let live = SystemPromptCacheIdentity::new("live");
        let mut stale = CachedSystemPrompt::new(old.clone(), "stale");
        stale.text.created_at_ms = 0;
        store.set_system_prompt("s", stale);
        store.set_system_prompt("s", CachedSystemPrompt::new(live.clone(), "fresh"));
        assert!(matches!(
            store.lookup_system_prompt("s", &old, ttl),
            PromptCacheLookup::Expired
        ));
        assert!(
            matches!(store.lookup_system_prompt("s", &live, ttl), PromptCacheLookup::Hit(text) if text == "fresh")
        );
        assert!(matches!(
            store.lookup_system_prompt("s", &old, None),
            PromptCacheLookup::Miss
        ));

        let fresh = UserContextCacheIdentity::new("live");
        let mut expired = CachedUserContext::new(UserContextCacheIdentity::new("old"), "stale");
        expired.text.created_at_ms = 0;
        store.set_user_context("s", CachedUserContext::new(fresh.clone(), "current"));
        store.set_user_context("s", expired.clone());
        let generation = store.user_context_generation("s");
        assert!(matches!(
            store.lookup_user_context("s", &expired.identity, ttl),
            PromptCacheLookup::Expired
        ));
        assert!(
            matches!(store.lookup_user_context("s", &fresh, ttl), PromptCacheLookup::Hit(text) if text == "current")
        );
        assert!(!store.set_user_context_if_generation("s", generation, expired));
        assert!(store.invalidate("s", PromptCacheScope::All));
        assert!(store.get_cache("s").unwrap().is_empty());
    }

    #[test]
    fn session_prompt_cache_keeps_multiple_model_variants_and_reads_legacy_single_slot() {
        let store = SessionPromptCacheStore::new();
        store.create_session("session-1");
        let primary_id = SystemPromptCacheIdentity::new("template:standard|model:primary");
        let economy_id = SystemPromptCacheIdentity::new("template:standard|model:economy");

        store.set_system_prompt(
            "session-1",
            CachedSystemPrompt::new(primary_id.clone(), "primary-prompt"),
        );
        store.set_system_prompt(
            "session-1",
            CachedSystemPrompt::new(economy_id.clone(), "economy-prompt"),
        );

        // Switching back to primary must still hit the cached primary prompt variant.
        assert_eq!(
            match store.lookup_system_prompt("session-1", &primary_id, None) {
                PromptCacheLookup::Hit(entry) => Some(entry),
                _ => None,
            },
            Some("primary-prompt".to_string())
        );
        assert_eq!(
            match store.lookup_system_prompt("session-1", &economy_id, None) {
                PromptCacheLookup::Hit(entry) => Some(entry),
                _ => None,
            },
            Some("economy-prompt".to_string())
        );

        // Legacy persisted JSON without `*_variants` must deserialize cleanly.
        let legacy_json = serde_json::json!({
            "system_prompt": {
                "identity": { "scope_key": "template:legacy" },
                "content": "legacy-prompt",
                "created_at_ms": 123456789u64
            }
        });
        let legacy_cache: super::SessionPromptCache =
            serde_json::from_value(legacy_json).expect("legacy single-slot cache deserializes");
        assert_eq!(
            legacy_cache
                .system_prompt
                .as_ref()
                .map(|p| p.text.content.as_str()),
            Some("legacy-prompt")
        );
        assert!(legacy_cache.system_prompt_variants.is_empty());
    }
}
