use crate::client::utils::{
    build_request_body_subset, is_trim_custom_request_body_mode, merge_json_value,
};
use crate::client::AIClient;
use crate::types::{Message, ReasoningPresetAction, ReasoningPresetDescriptor};
use anyhow::{anyhow, Result};
use reqwest::RequestBuilder;
use serde::ser::{SerializeMap, SerializeSeq};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

/// Recursive key-order skeleton parsed from a validated raw JSON string so
/// provider serializers (Anthropic `tool_use.input`, Gemini `functionCall.args`)
/// can replay object properties in the exact order the model emitted rather than
/// `BTreeMap` alphabetical order.
#[derive(Debug, Clone)]
pub(crate) enum JsonKeyOrderNode {
    Object(Vec<(String, JsonKeyOrderNode)>),
    Array(Vec<JsonKeyOrderNode>),
    Primitive,
}

impl JsonKeyOrderNode {
    pub(crate) fn parse_str(raw: &str) -> Option<Self> {
        let mut parser = JsonOrderParser {
            bytes: raw.as_bytes(),
            pos: 0,
        };
        let node = parser.parse_value(0)?;
        parser.skip_ws();
        (parser.pos == parser.bytes.len()).then_some(node)
    }
}

struct JsonOrderParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonOrderParser<'a> {
    const MAX_DEPTH: usize = 64;

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self, depth: usize) -> Option<JsonKeyOrderNode> {
        if depth > Self::MAX_DEPTH {
            return None;
        }
        self.skip_ws();
        match self.peek()? {
            b'{' => self.parse_object(depth + 1),
            b'[' => self.parse_array(depth + 1),
            b'"' => {
                self.parse_string()?;
                Some(JsonKeyOrderNode::Primitive)
            }
            b't' => self.consume_literal(b"true").map(|()| JsonKeyOrderNode::Primitive),
            b'f' => self.consume_literal(b"false").map(|()| JsonKeyOrderNode::Primitive),
            b'n' => self.consume_literal(b"null").map(|()| JsonKeyOrderNode::Primitive),
            b'-' | b'0'..=b'9' => {
                self.skip_number()?;
                Some(JsonKeyOrderNode::Primitive)
            }
            _ => None,
        }
    }

    fn parse_object(&mut self, depth: usize) -> Option<JsonKeyOrderNode> {
        self.pos += 1; // '{'
        self.skip_ws();
        let mut entries = Vec::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Some(JsonKeyOrderNode::Object(entries));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return None;
            }
            self.pos += 1;
            let val = self.parse_value(depth)?;
            entries.push((key, val));
            self.skip_ws();
            match self.peek()? {
                b',' => {
                    self.pos += 1;
                }
                b'}' => {
                    self.pos += 1;
                    return Some(JsonKeyOrderNode::Object(entries));
                }
                _ => return None,
            }
        }
    }

    fn parse_array(&mut self, depth: usize) -> Option<JsonKeyOrderNode> {
        self.pos += 1; // '['
        self.skip_ws();
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Some(JsonKeyOrderNode::Array(items));
        }
        loop {
            let item = self.parse_value(depth)?;
            items.push(item);
            self.skip_ws();
            match self.peek()? {
                b',' => {
                    self.pos += 1;
                }
                b']' => {
                    self.pos += 1;
                    return Some(JsonKeyOrderNode::Array(items));
                }
                _ => return None,
            }
        }
    }

    fn parse_string(&mut self) -> Option<String> {
        if self.peek() != Some(b'"') {
            return None;
        }
        let start = self.pos;
        self.pos += 1;
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b'\\' => {
                    self.pos += 2;
                    if self.pos > self.bytes.len() {
                        return None;
                    }
                }
                b'"' => {
                    self.pos += 1;
                    let slice = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
                    return serde_json::from_str::<String>(slice).ok();
                }
                _ => self.pos += 1,
            }
        }
        None
    }

    fn consume_literal(&mut self, lit: &[u8]) -> Option<()> {
        if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            Some(())
        } else {
            None
        }
    }

    fn skip_number(&mut self) -> Option<()> {
        let start = self.pos;
        while self.pos < self.bytes.len()
            && matches!(
                self.bytes[self.pos],
                b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E'
            )
        {
            self.pos += 1;
        }
        (self.pos > start).then_some(())
    }
}

/// Lookup table of model-emitted raw tool argument key orders derived from
/// `Message.tool_calls[].raw_arguments`.
#[derive(Debug, Default, Clone)]
pub(crate) struct RawToolArgsIndex {
    by_id: HashMap<String, (Value, JsonKeyOrderNode)>,
    by_name: HashMap<String, Vec<(Value, JsonKeyOrderNode)>>,
}

impl RawToolArgsIndex {
    pub(crate) fn from_messages(messages: &[Message]) -> Self {
        let mut index = Self::default();
        for msg in messages {
            let Some(tool_calls) = msg.tool_calls.as_deref() else {
                continue;
            };
            for tc in tool_calls {
                let Some(raw) = tc.raw_arguments.as_deref() else {
                    continue;
                };
                let Ok(parsed) = serde_json::from_str::<Value>(raw) else {
                    continue;
                };
                if !parsed.is_object() {
                    continue;
                }
                let Some(order) = JsonKeyOrderNode::parse_str(raw) else {
                    continue;
                };
                if !tc.id.is_empty() {
                    index
                        .by_id
                        .insert(tc.id.clone(), (parsed.clone(), order.clone()));
                }
                if !tc.name.is_empty() {
                    index
                        .by_name
                        .entry(tc.name.clone())
                        .or_default()
                        .push((parsed, order));
                }
            }
        }
        index
    }

    fn is_empty(&self) -> bool {
        self.by_id.is_empty() && self.by_name.is_empty()
    }

    fn lookup(&self, id: Option<&str>, name: Option<&str>, value: &Value) -> Option<&JsonKeyOrderNode> {
        if let Some(id) = id.filter(|id| !id.is_empty()) {
            if let Some((expected, order)) = self.by_id.get(id) {
                if expected == value {
                    return Some(order);
                }
            }
        }
        if let Some(name) = name.filter(|name| !name.is_empty()) {
            if let Some(candidates) = self.by_name.get(name) {
                for (expected, order) in candidates {
                    if expected == value {
                        return Some(order);
                    }
                }
            }
        }
        None
    }
}

struct OrderedRawJsonValue<'a>(&'a Value, &'a JsonKeyOrderNode);

impl Serialize for OrderedRawJsonValue<'_> {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match (self.0, self.1) {
            (Value::Object(map), JsonKeyOrderNode::Object(order)) => {
                let mut ser = serializer.serialize_map(Some(map.len()))?;
                let mut emitted = HashSet::with_capacity(map.len());
                for (key, child_order) in order {
                    if let Some((k, v)) = map.get_key_value(key) {
                        if emitted.insert(k.as_str()) {
                            ser.serialize_entry(k, &OrderedRawJsonValue(v, child_order))?;
                        }
                    }
                }
                for (k, v) in map {
                    if emitted.insert(k.as_str()) {
                        ser.serialize_entry(k, v)?;
                    }
                }
                ser.end()
            }
            (Value::Array(items), JsonKeyOrderNode::Array(order_items))
                if items.len() == order_items.len() =>
            {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for (item, child_order) in items.iter().zip(order_items.iter()) {
                    seq.serialize_element(&OrderedRawJsonValue(item, child_order))?;
                }
                seq.end()
            }
            (other, _) => other.serialize(serializer),
        }
    }
}

struct OrderedMessagesValue<'a>(&'a Value, &'a RawToolArgsIndex);

impl Serialize for OrderedMessagesValue<'_> {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self.0 {
            Value::Array(items) => {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(&OrderedMessagesValue(item, self.1))?;
                }
                seq.end()
            }
            Value::Object(obj) => {
                // Anthropic `{"type": "tool_use", "id": ..., "name": ..., "input": {...}}`
                let is_anthropic_tool_use =
                    obj.get("type").and_then(Value::as_str) == Some("tool_use")
                        && obj.get("input").is_some_and(Value::is_object);
                // Gemini `{"name": ..., "id": ..., "args": {...}}` inside `functionCall`
                let is_gemini_function_call = obj.contains_key("name")
                    && obj.get("args").is_some_and(Value::is_object)
                    && obj.len() <= 3;

                let mut map = serializer.serialize_map(Some(obj.len()))?;
                for (k, v) in obj {
                    if is_anthropic_tool_use && k == "input" {
                        let id = obj.get("id").and_then(Value::as_str);
                        let name = obj.get("name").and_then(Value::as_str);
                        if let Some(order) = self.1.lookup(id, name, v) {
                            map.serialize_entry(k, &OrderedRawJsonValue(v, order))?;
                            continue;
                        }
                    } else if is_gemini_function_call && k == "args" {
                        let id = obj.get("id").and_then(Value::as_str);
                        let name = obj.get("name").and_then(Value::as_str);
                        if let Some(order) = self.1.lookup(id, name, v) {
                            map.serialize_entry(k, &OrderedRawJsonValue(v, order))?;
                            continue;
                        }
                    } else if matches!(k.as_str(), "content" | "parts" | "functionCall" | "contents")
                    {
                        map.serialize_entry(k, &OrderedMessagesValue(v, self.1))?;
                        continue;
                    }
                    map.serialize_entry(k, v)?;
                }
                map.end()
            }
            other => other.serialize(serializer),
        }
    }
}

/// Wire serializer wrapper for provider request bodies that preserves intentional
/// JSON Schema property ordering inside `tools` and `response_format` (`x-property-order`
/// first, then `required` order, then remaining keys alphabetically) and optionally
/// preserves model-emitted key ordering in replayed Anthropic/Gemini tool arguments.
/// Strips internal `x-property-order` metadata before emission.
pub(crate) struct OrderedRequestBody<'a> {
    value: &'a Value,
    raw_tool_args: Option<&'a RawToolArgsIndex>,
}

impl<'a> OrderedRequestBody<'a> {
    pub(crate) fn new(value: &'a Value) -> Self {
        Self {
            value,
            raw_tool_args: None,
        }
    }

    pub(crate) fn with_raw_tool_args(
        value: &'a Value,
        raw_tool_args: Option<&'a RawToolArgsIndex>,
    ) -> Self {
        Self {
            value,
            raw_tool_args: raw_tool_args.filter(|idx| !idx.is_empty()),
        }
    }
}

struct OrderedSchemaValue<'a>(&'a Value);

struct OrderedPropertiesMap<'a>(&'a Map<String, Value>, Vec<&'a str>);

impl Serialize for OrderedPropertiesMap<'_> {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        let mut emitted = HashSet::with_capacity(self.0.len());
        for key in &self.1 {
            if let Some((k, v)) = self.0.get_key_value(*key) {
                if emitted.insert(k.as_str()) {
                    map.serialize_entry(k, &OrderedSchemaValue(v))?;
                }
            }
        }
        for (k, v) in self.0 {
            if emitted.insert(k.as_str()) {
                map.serialize_entry(k, &OrderedSchemaValue(v))?;
            }
        }
        map.end()
    }
}

impl Serialize for OrderedSchemaValue<'_> {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self.0 {
            Value::Array(items) => {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(&OrderedSchemaValue(item))?;
                }
                seq.end()
            }
            Value::Object(obj) => {
                let has_properties = obj.get("properties").is_some_and(Value::is_object);
                let visible_len = obj.len() - usize::from(obj.contains_key("x-property-order"));
                let mut map = serializer.serialize_map(Some(visible_len))?;
                if has_properties {
                    let prop_order: Vec<&str> = obj
                        .get("x-property-order")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .chain(
                            obj.get("required")
                                .and_then(Value::as_array)
                                .into_iter()
                                .flatten()
                                .filter_map(Value::as_str),
                        )
                        .collect();
                    const PRIORITY_KEYS: &[&str] =
                        &["type", "description", "enum", "required", "properties"];
                    let mut emitted = HashSet::with_capacity(visible_len);
                    for key in PRIORITY_KEYS {
                        if let Some((k, v)) = obj.get_key_value(*key) {
                            emitted.insert(k.as_str());
                            if *key == "properties" {
                                if let Some(props) = v.as_object() {
                                    map.serialize_entry(
                                        k,
                                        &OrderedPropertiesMap(props, prop_order.clone()),
                                    )?;
                                    continue;
                                }
                            }
                            map.serialize_entry(k, &OrderedSchemaValue(v))?;
                        }
                    }
                    for (k, v) in obj {
                        if k == "x-property-order" || !emitted.insert(k.as_str()) {
                            continue;
                        }
                        map.serialize_entry(k, &OrderedSchemaValue(v))?;
                    }
                } else {
                    for (k, v) in obj {
                        if k == "x-property-order" {
                            continue;
                        }
                        map.serialize_entry(k, &OrderedSchemaValue(v))?;
                    }
                }
                map.end()
            }
            other => other.serialize(serializer),
        }
    }
}

impl Serialize for OrderedRequestBody<'_> {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self.value {
            Value::Object(obj) => {
                let mut map = serializer.serialize_map(Some(obj.len()))?;
                for (k, v) in obj {
                    if k == "request" {
                        if let Some(raw_args) = self.raw_tool_args {
                            map.serialize_entry(
                                k,
                                &OrderedRequestBody {
                                    value: v,
                                    raw_tool_args: Some(raw_args),
                                },
                            )?;
                        } else {
                            map.serialize_entry(k, &OrderedSchemaValue(v))?;
                        }
                    } else if matches!(
                        k.as_str(),
                        "tools"
                            | "response_format"
                            | "text"
                            | "output_config"
                            | "generationConfig"
                    ) {
                        map.serialize_entry(k, &OrderedSchemaValue(v))?;
                    } else if matches!(k.as_str(), "messages" | "contents") {
                        if let Some(raw_args) = self.raw_tool_args {
                            map.serialize_entry(k, &OrderedMessagesValue(v, raw_args))?;
                        } else {
                            map.serialize_entry(k, v)?;
                        }
                    } else {
                        map.serialize_entry(k, v)?;
                    }
                }
                map.end()
            }
            other => other.serialize(serializer),
        }
    }
}

/// Internal execution identity for best-effort reasoning controls offered when
/// neither models.dev nor a model-specific adapter projection has a preset.
/// The field is host-only and is never serialized to Web or remote clients.
pub(crate) const GENERIC_REASONING_PROVIDER_ID: &str = "openbitfun-generic";

pub(crate) fn is_generic_reasoning_preset(preset: &ReasoningPresetDescriptor) -> bool {
    preset.execution_provider.as_deref() == Some(GENERIC_REASONING_PROVIDER_ID)
}

pub(super) fn official_https_url(raw: &str, host: &str) -> Option<reqwest::Url> {
    reqwest::Url::parse(raw).ok().filter(|url| {
        url.scheme() == "https"
            && url.host_str() == Some(host)
            && url.port_or_known_default() == Some(443)
            && url.username().is_empty()
            && url.password().is_none()
    })
}

pub(crate) fn is_https_endpoint(raw: &str, host: &str, path: &str) -> bool {
    official_https_url(raw, host).is_some_and(|url| {
        url.path() == path
            || url
                .path()
                .strip_prefix(path)
                .is_some_and(|suffix| suffix.starts_with('/'))
    })
}

/// OpenCode requires an affinity header even for standalone calls such as
/// connection tests and auxiliary summaries. Allocate their identity once per
/// logical call, before retries; never share a fallback across a cached client.
pub(crate) fn prepare_request_context(
    client: &AIClient,
    context: Option<crate::types::ModelRequestContext>,
) -> Option<crate::types::ModelRequestContext> {
    if !super::opencode::uses_affinity(&client.config.request_url)
        || context
            .as_ref()
            .and_then(|context| context.prompt_cache_route_key.as_deref())
            .is_some_and(|key| !key.trim().is_empty())
    {
        return context;
    }
    use std::collections::hash_map::RandomState;
    use std::hash::BuildHasher;
    use std::sync::{
        atomic::{AtomicU64, Ordering},
        OnceLock,
    };
    // Process-random hashing plus a monotonic nonce gives concurrent calls
    // distinct opaque routing labels without exposing prompts or machine IDs.
    // This is a cache label, not an authentication credential.
    static HASHER: OnceLock<RandomState> = OnceLock::new();
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
    let hasher = HASHER.get_or_init(RandomState::new);
    let mut context = context.unwrap_or_default();
    context.prompt_cache_route_key = Some(format!(
        "openbitfun-call-{:016x}{:016x}",
        hasher.hash_one((nonce, 0_u8)),
        hasher.hash_one((nonce, 1_u8)),
    ));
    Some(context)
}

/// A client is cached across conversations; affinity belongs to each request.
/// Only forward the runtime's opaque routing key to the owning provider origin.
/// HeaderMap replacement ensures a stale custom header cannot create duplicates.
pub(crate) fn apply_affinity_headers(
    client: &AIClient,
    builder: RequestBuilder,
    url: &str,
    context: Option<&crate::types::ModelRequestContext>,
) -> RequestBuilder {
    let Some(key) = context
        .and_then(|context| context.prompt_cache_route_key.as_deref())
        .map(str::trim)
        .filter(|key| !key.is_empty())
    else {
        return builder;
    };
    if !super::opencode::uses_affinity(url) {
        return builder;
    }
    let Ok(value) = reqwest::header::HeaderValue::from_str(key) else {
        return builder.header("x-opencode-session", key);
    };
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("x-opencode-session", value);
    let builder = builder.headers(headers);
    super::opencode::headers(client, builder, url, key)
}

pub(crate) fn apply_header_policy<F>(
    client: &AIClient,
    builder: RequestBuilder,
    apply_defaults: F,
) -> RequestBuilder
where
    F: FnOnce(RequestBuilder) -> RequestBuilder,
{
    let has_custom_headers = client
        .config
        .custom_headers
        .as_ref()
        .is_some_and(|headers| !headers.is_empty());
    let is_merge_mode = client.config.custom_headers_mode.as_deref() != Some("replace");

    if has_custom_headers && !is_merge_mode {
        return apply_custom_headers(client, builder);
    }

    let mut builder = apply_defaults(builder);

    if has_custom_headers && is_merge_mode {
        builder = apply_custom_headers(client, builder);
    }

    builder
}

pub(crate) fn apply_custom_headers(
    client: &AIClient,
    mut builder: RequestBuilder,
) -> RequestBuilder {
    if let Some(custom_headers) = &client.config.custom_headers {
        if !custom_headers.is_empty() {
            let mut sorted: Vec<(&String, &String)> = custom_headers.iter().collect();
            sorted.sort_by(|(a, _), (b, _)| a.cmp(b));
            for (key, value) in sorted {
                if super::opencode::uses_free_zen(client)
                    && key.eq_ignore_ascii_case("x-opencode-request")
                {
                    continue;
                }
                builder = builder.header(key.as_str(), value.as_str());
            }
        }
    }

    builder
}

pub(crate) fn protect_request_body(
    client: &AIClient,
    request_body: &mut serde_json::Value,
    top_level_keys: &[&str],
    nested_fields: &[(&str, &str)],
) -> Option<serde_json::Value> {
    let protected_body = is_trim_custom_request_body_mode(&client.config)
        .then(|| build_request_body_subset(request_body, top_level_keys, nested_fields));

    if let Some(protected_body) = &protected_body {
        *request_body = protected_body.clone();
    }

    protected_body
}

pub(crate) fn restore_protected_body(
    request_body: &mut serde_json::Value,
    protected_body: Option<serde_json::Value>,
) {
    if let Some(protected_body) = protected_body {
        merge_json_value(request_body, protected_body);
    }
}

pub(crate) fn merge_extra_body(
    request_body: &mut serde_json::Value,
    extra_obj: &serde_json::Map<String, serde_json::Value>,
) {
    for (key, value) in extra_obj {
        request_body[key] = value.clone();
    }
}

pub(crate) fn merge_extra_body_recursively(
    request_body: &mut serde_json::Value,
    extra_obj: serde_json::Map<String, serde_json::Value>,
) {
    for (key, value) in extra_obj {
        if let Some(request_obj) = request_body.as_object_mut() {
            let target = request_obj.entry(key).or_insert(serde_json::Value::Null);
            merge_json_value(target, value);
        }
    }
}

pub(crate) fn capture_reasoning_fields(
    request_body: &serde_json::Value,
    top_level_keys: &[&str],
    nested_fields: &[(&str, &str)],
) -> Option<serde_json::Value> {
    Some(build_request_body_subset(
        request_body,
        top_level_keys,
        nested_fields,
    ))
}

pub(crate) fn reset_reasoning_fields(
    request_body: &mut serde_json::Value,
    captured_reasoning_fields: Option<&serde_json::Value>,
    reasoning_top_level_keys: &[&str],
    reasoning_nested_fields: &[(&str, &str)],
) {
    if let Some(request_object) = request_body.as_object_mut() {
        for key in reasoning_top_level_keys {
            request_object.remove(*key);
        }
        for (parent, child) in reasoning_nested_fields {
            if let Some(parent_object) = request_object
                .get_mut(*parent)
                .and_then(serde_json::Value::as_object_mut)
            {
                parent_object.remove(*child);
            }
        }
    }
    if let Some(captured_reasoning_fields) = captured_reasoning_fields {
        merge_json_value(request_body, captured_reasoning_fields.clone());
    }
}

pub(crate) fn apply_reasoning_request_patch(
    action: &ReasoningPresetAction,
    request_body: &mut serde_json::Value,
    protected_top_level_keys: &[&str],
    protected_nested_fields: &[(&str, &str)],
) -> Result<()> {
    let ReasoningPresetAction::RequestPatch { body } = action else {
        return Ok(());
    };
    let mut patch = body.clone();
    let Some(patch_object) = patch.as_object_mut() else {
        return Err(anyhow!(
            "Reasoning preset request_patch body must be a JSON object"
        ));
    };
    let protected_body = build_request_body_subset(
        request_body,
        protected_top_level_keys,
        protected_nested_fields,
    );
    for key in protected_top_level_keys {
        patch_object.remove(*key);
    }
    for (parent, child) in protected_nested_fields {
        if let Some(parent_object) = patch_object
            .get_mut(*parent)
            .and_then(serde_json::Value::as_object_mut)
        {
            parent_object.remove(*child);
        }
    }
    apply_json_merge_patch(request_body, &patch);
    // A merge patch can replace or delete a protected field's parent with
    // null, a scalar, or an array. Restore the captured paths after every
    // patch so nested runtime fields survive those parent-level changes.
    merge_json_value(request_body, protected_body);
    Ok(())
}

pub(crate) fn apply_reasoning_actions<F>(
    preset: &ReasoningPresetDescriptor,
    request_body: &mut serde_json::Value,
    protected_top_level_keys: &[&str],
    protected_nested_fields: &[(&str, &str)],
    mut compile_typed_action: F,
) -> Result<()>
where
    F: FnMut(&ReasoningPresetAction, &mut serde_json::Value) -> Result<bool>,
{
    for action in &preset.actions {
        if matches!(action, ReasoningPresetAction::RequestPatch { .. }) {
            apply_reasoning_request_patch(
                action,
                request_body,
                protected_top_level_keys,
                protected_nested_fields,
            )?;
        } else if !compile_typed_action(action, request_body)? {
            return Err(anyhow!(
                "Reasoning preset '{}' contains an action unsupported by this provider: {:?}",
                preset.id,
                action
            ));
        }
    }
    Ok(())
}

fn apply_json_merge_patch(target: &mut serde_json::Value, patch: &serde_json::Value) {
    let serde_json::Value::Object(patch) = patch else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = serde_json::json!({});
    }
    let target = target
        .as_object_mut()
        .expect("merge patch target should be an object");
    for (key, patch_value) in patch {
        if patch_value.is_null() {
            target.remove(key);
            continue;
        }
        let target_value = target.entry(key.clone()).or_insert(serde_json::Value::Null);
        apply_json_merge_patch(target_value, patch_value);
    }
}

pub(crate) fn log_extra_body_keys(
    target: &str,
    extra_obj: &serde_json::Map<String, serde_json::Value>,
) {
    log::trace!(
        target: target,
        "Applied extra_body overrides: fields={}",
        extra_obj.len()
    );
}

// Explicit trace diagnostics may sample the wire payload. Serialize directly into a
// fixed buffer so long conversations and inline images cannot grow the log entry.
fn request_preview(body: &serde_json::Value) -> String {
    const MAX_BYTES: usize = 1024;
    let mut buffer = [0; MAX_BYTES];
    let mut remaining = &mut buffer[..];
    let truncated = serde_json::to_writer(&mut remaining, body).is_err();
    let used = MAX_BYTES - remaining.len();
    let bytes = &buffer[..used];
    let prefix = std::str::from_utf8(bytes).unwrap_or_else(|error| {
        std::str::from_utf8(&bytes[..error.valid_up_to()]).expect("valid serialized JSON prefix")
    });
    let mut preview = prefix.to_owned();
    if truncated {
        preview.push_str(" [truncated]");
    }
    preview
}

pub(crate) fn log_request_body(target: &str, body: &serde_json::Value) {
    if crate::diagnostics::include_sensitive_diagnostics() {
        log::trace!(target: target, "Model request preview: {}", request_preview(body));
    }
}

#[cfg(test)]
mod tests {
    use super::request_preview;

    fn request_client(url: &str) -> crate::client::AIClient {
        crate::client::AIClient::new(
            serde_json::from_value(serde_json::json!({
                "name": "synthetic", "base_url": url, "request_url": url, "api_key": "synthetic",
                "model": "test", "format": "openai", "context_window": 4096,
                "inline_think_in_text": false, "skip_ssl_verify": false
            }))
            .unwrap(),
        )
    }

    #[test]
    fn unrelated_api_requests_keep_headers_and_context_even_at_subscription_origins() {
        use crate::types::ModelRequestContext;
        for url in [
            "https://opencode.ai/zen/v1/models",
            "https://opencode.ai/zen/go/v1/models",
            "https://chatgpt.com/backend-api/codex/responses",
            "https://api.x.ai/v1/responses",
            "https://cli-chat-proxy.grok.com/v1/responses",
            "https://inference-api.nousresearch.com/v1/chat/completions",
        ] {
            for mode in ["merge", "replace"] {
                let mut client = request_client(url);
                client.config.custom_headers_mode = Some(mode.into());
                client.config.custom_headers = Some(std::collections::HashMap::from([
                    ("x-opencode-session".into(), "user-managed".into()),
                    ("session_id".into(), "user-session".into()),
                    ("x-grok-conv-id".into(), "user-grok".into()),
                    ("user-agent".into(), "user-agent-value".into()),
                ]));
                for context in [
                    None,
                    Some(ModelRequestContext {
                        conversation_scope: None,
                        prompt_cache_route_key: Some("runtime-lineage".into()),
                        output_schema: Some(serde_json::json!({"type": "object"})),
                        ..Default::default()
                    }),
                ] {
                    assert_eq!(
                        super::prepare_request_context(&client, context.clone()),
                        context
                    );
                    let original =
                        super::apply_header_policy(&client, client.client.post(url), |builder| {
                            builder.bearer_auth("synthetic")
                        });
                    let before = original.try_clone().unwrap().build().unwrap();
                    let after =
                        super::apply_affinity_headers(&client, original, url, context.as_ref())
                            .build()
                            .unwrap();
                    assert_eq!(before.headers(), after.headers(), "{url} {mode}");
                    assert!(!after.headers().contains_key("x-client-request-id"));
                }
                let empty = super::apply_affinity_headers(
                    &client,
                    client.client.post(url),
                    url,
                    Some(&ModelRequestContext {
                        conversation_scope: None,
                        prompt_cache_route_key: Some("runtime-lineage".into()),
                        ..Default::default()
                    }),
                )
                .build()
                .unwrap();
                assert!(empty.headers().is_empty(), "{url}");
            }
        }
    }

    #[test]
    fn api_key_opencode_calls_keep_auth_and_send_per_call_affinity_on_every_wire() {
        use super::{apply_affinity_headers, apply_header_policy, prepare_request_context};
        use crate::types::ModelRequestContext;
        let mut generated = std::collections::HashSet::new();
        for (chat_base, messages_base) in [
            ("zen", "zen"),
            ("zen/go", "zen/go"),
            ("inference/openai", "inference/anthropic"),
            ("inference/go/openai", "inference/go/anthropic"),
        ] {
            for (base, wire) in [
                (chat_base, "chat/completions"),
                (chat_base, "responses"),
                (messages_base, "messages"),
            ] {
                let url = format!("https://opencode.ai/{base}/v1/{wire}");
                let mut client = request_client(&url);
                for mode in ["merge", "replace"] {
                    client.config.custom_headers_mode = Some(mode.into());
                    client.config.custom_headers = Some(std::collections::HashMap::from([
                        ("X-OpenCode-Session".into(), "stale".into()),
                        ("Authorization".into(), "Bearer user-key".into()),
                    ]));
                    for initial in [
                        None,
                        Some(ModelRequestContext::default()),
                        Some(ModelRequestContext {
                            conversation_scope: None,
                            prompt_cache_route_key: Some(" ".into()),
                            output_schema: Some(serde_json::json!({"type":"object"})),
                            ..Default::default()
                        }),
                        Some(ModelRequestContext {
                            conversation_scope: None,
                            prompt_cache_route_key: Some("conversation-a".into()),
                            ..Default::default()
                        }),
                        Some(ModelRequestContext {
                            conversation_scope: None,
                            prompt_cache_route_key: Some("conversation-b".into()),
                            ..Default::default()
                        }),
                    ] {
                        let schema = initial
                            .as_ref()
                            .and_then(|value| value.output_schema.clone());
                        let existing = initial
                            .as_ref()
                            .and_then(|value| value.prompt_cache_route_key.clone())
                            .filter(|value| !value.trim().is_empty());
                        let context = prepare_request_context(&client, initial).unwrap();
                        assert_eq!(context.output_schema, schema);
                        let key = context.prompt_cache_route_key.as_ref().unwrap();
                        if let Some(existing) = existing {
                            assert_eq!(*key, existing);
                        } else {
                            assert!(generated.insert(key.clone()));
                        }
                        for _ in 0..3 {
                            let retry = prepare_request_context(&client, Some(context.clone()));
                            let builder =
                                apply_header_policy(&client, client.client.post(&url), |builder| {
                                    builder.bearer_auth("synthetic")
                                });
                            let before = builder.try_clone().unwrap().build().unwrap();
                            let request =
                                apply_affinity_headers(&client, builder, &url, retry.as_ref())
                                    .build()
                                    .unwrap();
                            assert_eq!(request.headers()["x-opencode-session"], key.as_str());
                            assert_eq!(
                                request
                                    .headers()
                                    .get_all("x-opencode-session")
                                    .iter()
                                    .count(),
                                1
                            );
                            assert_eq!(
                                request.headers()["authorization"],
                                before.headers()["authorization"]
                            );
                            assert!(!request.headers().contains_key("x-org-id"));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn api_key_opencode_affinity_is_limited_to_official_inference_endpoints() {
        for url in [
            "http://opencode.ai/zen/go/v1/messages",
            "https://opencode.ai:444/zen/go/v1/messages",
            "https://opencode.ai.evil.test/zen/go/v1/messages",
            "https://user:password@opencode.ai/zen/go/v1/messages",
            "https://opencode.ai/zen-other/v1/messages",
            "https://opencode.ai/zen/go/v1/messages/other",
            "https://opencode.ai/zen/go/v1/models",
            "http://opencode.ai/inference/go/openai/v1/responses",
            "https://opencode.ai:444/inference/go/openai/v1/responses",
            "https://opencode.ai.evil.test/inference/go/openai/v1/responses",
            "https://user:password@opencode.ai/inference/go/openai/v1/responses",
            "https://opencode.ai/inference-other/v1/responses",
            "https://opencode.ai/inference/go/openai/v1/models",
            "https://opencode.ai/inference/go/v1/usage",
            "https://opencode.ai/console/api/config",
        ] {
            let client = request_client(url);
            assert!(
                super::prepare_request_context(&client, None).is_none(),
                "{url}"
            );
            let context = crate::types::ModelRequestContext {
                conversation_scope: None,
                prompt_cache_route_key: Some("private-scope".into()),
                ..Default::default()
            };
            let request = super::apply_affinity_headers(
                &client,
                client.client.post(url),
                url,
                Some(&context),
            )
            .build()
            .unwrap();
            assert!(
                !request.headers().contains_key("x-opencode-session"),
                "{url}"
            );
        }
    }

    #[test]
    fn request_preview_bounds_large_payloads_and_preserves_small_ones() {
        let small = serde_json::json!({"stream": true});
        assert_eq!(request_preview(&small), small.to_string());
        let large = serde_json::json!({"messages": ["测".repeat(100_000), "private tail"]});
        let preview = request_preview(&large);
        assert!(preview.len() <= 1024 + " [truncated]".len());
        assert!(preview.ends_with(" [truncated]"));
        assert!(!preview.contains("private tail"));
    }

    #[test]
    fn ordered_request_body_strips_property_order_across_all_schema_envelopes() {
        let schema = serde_json::json!({
            "type": "object",
            "x-property-order": ["zeta", "alpha"],
            "properties": {
                "alpha": { "type": "string" },
                "zeta": { "type": "string" }
            }
        });
        let body = serde_json::json!({
            "text": { "format": { "type": "json_schema", "schema": schema.clone() } },
            "output_config": { "format": { "type": "json_schema", "schema": schema.clone() } },
            "generationConfig": { "responseJsonSchema": schema }
        });

        let wire =
            serde_json::to_string(&super::OrderedRequestBody::new(&body)).expect("serialize");
        assert!(
            !wire.contains("x-property-order"),
            "wire payload must never leak x-property-order: {wire}"
        );
        // Inside every schema envelope, `"zeta"` must serialize before `"alpha"`.
        for marker in ["\"text\":", "\"output_config\":", "\"generationConfig\":"] {
            let start = wire.find(marker).expect("envelope present");
            let slice = &wire[start..];
            let zeta_pos = slice.find("\"zeta\"").expect("zeta present");
            let alpha_pos = slice.find("\"alpha\"").expect("alpha present");
            assert!(
                zeta_pos < alpha_pos,
                "expected zeta before alpha inside {marker}, got {slice}"
            );
        }
    }

    #[test]
    fn ordered_request_body_preserves_raw_tool_args_key_order_for_anthropic_and_gemini() {
        let messages = vec![crate::types::Message {
            role: "assistant".to_string(),
            content: None,
            reasoning_content: None,
            thinking_signature: None,
            tool_calls: Some(vec![crate::types::ToolCall {
                id: "call_1".to_string(),
                name: "edit_file".to_string(),
                arguments: serde_json::json!({
                    "alpha": "a",
                    "zeta": { "second": 2, "first": 1 }
                }),
                raw_arguments: Some(
                    r#"{"zeta":{"second":2,"first":1},"alpha":"a"}"#.to_string(),
                ),
            }]),
            tool_call_id: None,
            name: None,
            is_error: None,
            model_response_replay: None,
            tool_image_attachments: None,
        }];
        let raw_index = super::RawToolArgsIndex::from_messages(&messages);

        let anthropic_body = serde_json::json!({
            "messages": [{
                "role": "assistant",
                "content": [{
                    "type": "tool_use",
                    "id": "call_1",
                    "name": "edit_file",
                    "input": { "alpha": "a", "zeta": { "first": 1, "second": 2 } }
                }]
            }]
        });
        let anthropic_wire = serde_json::to_string(
            &super::OrderedRequestBody::with_raw_tool_args(&anthropic_body, Some(&raw_index)),
        )
        .expect("anthropic serialize");
        let input_slice = &anthropic_wire[anthropic_wire.find("\"input\":").unwrap()..];
        assert!(
            input_slice.find("\"zeta\"").unwrap() < input_slice.find("\"alpha\"").unwrap(),
            "Anthropic tool_use.input must keep model-emitted key order: {input_slice}"
        );
        assert!(
            input_slice.find("\"second\"").unwrap() < input_slice.find("\"first\"").unwrap(),
            "Anthropic nested tool_use.input must keep model-emitted key order: {input_slice}"
        );

        let gemini_body = serde_json::json!({
            "contents": [{
                "role": "model",
                "parts": [{
                    "functionCall": {
                        "id": "call_1",
                        "name": "edit_file",
                        "args": { "alpha": "a", "zeta": { "first": 1, "second": 2 } }
                    }
                }]
            }]
        });
        let gemini_wire = serde_json::to_string(&super::OrderedRequestBody::with_raw_tool_args(
            &gemini_body,
            Some(&raw_index),
        ))
        .expect("gemini serialize");
        let args_slice = &gemini_wire[gemini_wire.find("\"args\":").unwrap()..];
        assert!(
            args_slice.find("\"zeta\"").unwrap() < args_slice.find("\"alpha\"").unwrap(),
            "Gemini functionCall.args must keep model-emitted key order: {args_slice}"
        );
        assert!(
            args_slice.find("\"second\"").unwrap() < args_slice.find("\"first\"").unwrap(),
            "Gemini nested functionCall.args must keep model-emitted key order: {args_slice}"
        );
    }
}
