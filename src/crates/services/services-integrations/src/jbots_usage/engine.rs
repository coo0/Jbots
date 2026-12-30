//! CC Switch request/extractor syntax with JBots-owned transport and credentials.

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use reqwest::{
    header::{HeaderMap, HeaderValue},
    StatusCode,
};
use rquickjs::{context::intrinsic, Context, Function, Object, Persistent, Runtime};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use tokio::sync::oneshot;
use url::Url;

use super::Config;

const UNSUPPORTED: &str = "unsupported";
const FAILED: &str = "failed";
const AUTH: &str = "auth";
const RATE_LIMITED: &str = "rate_limited";
const SCRIPT_TIME: Duration = Duration::from_millis(250);
const SCRIPT_BYTES: usize = 32 * 1024;
const BODY_BYTES: usize = 256 * 1024;
const RESULT_BYTES: usize = 16 * 1024;
const MAX_ITEMS: usize = 16;
const VIRTUAL_ORIGIN: &str = "https://jbots-usage.invalid";
const VIRTUAL_BASE_V1: &str = "https://jbots-usage.invalid/v1";
const AMOUNTS: &[&str] = &["remaining", "total", "used"];

type Outcome<T> = Result<T, &'static str>;

pub(super) fn validate(config: &Config) -> Result<(), String> {
    script_size(&config.code)?;
    for base in [VIRTUAL_ORIGIN, VIRTUAL_BASE_V1] {
        run_script(&config.code, base, |request| {
            request.check(None)?;
            request.headers(None)?;
            Ok(None)
        })?;
    }
    Ok(())
}

pub(super) async fn query(base_url: &str, api_key: &str, config: &Config) -> Result<Value, String> {
    query_inner(base_url, api_key, config)
        .await
        .map_err(str::to_owned)
}

async fn query_inner(base_url: &str, api_key: &str, config: &Config) -> Outcome<Value> {
    script_size(&config.code)?;
    let base = https_base(base_url)?;
    let secrets = Secrets {
        api_key,
        access_token: &config.access_token,
        user_id: &config.user_id,
    };
    let (virtual_base, base_prefix) = virtual_base(&base);
    let code = config.code.clone();
    let (request_tx, request_rx) = oneshot::channel();
    let (body_tx, body_rx) = oneshot::channel();

    // QuickJS never crosses threads. Cancellation drops body_tx, which also
    // releases the worker if it is blocked waiting for the network response.
    let worker = tokio::task::spawn_blocking(move || {
        run_script(&code, virtual_base, |request| {
            request_tx.send(request).map_err(|_| FAILED)?;
            body_rx.blocking_recv().map(Some).map_err(|_| FAILED)
        })
    });
    let request = match request_rx.await {
        Ok(request) => request,
        Err(_) => return Err(worker.await.ok().and_then(Result::err).unwrap_or(FAILED)),
    };
    request.check(Some(&base))?;
    let url = request_url(&base, base_prefix, &request.url)?;
    let headers = request.headers(Some(&secrets))?;
    let timeout = Duration::from_secs(config.timeout.clamp(1, 30));
    let mut body = fetch(url, headers, timeout).await?;
    secrets.redact(&mut body);
    body_tx.send(body.to_string()).map_err(|_| FAILED)?;
    let extracted = worker.await.map_err(|_| FAILED)??.ok_or(FAILED)?;
    project(extracted, &secrets)
}

fn script_size(code: &str) -> Outcome<()> {
    if code.len() > SCRIPT_BYTES || code.trim().is_empty() || code.contains('\0') {
        return Err(UNSUPPORTED);
    }
    Ok(())
}

fn set_deadline(runtime: &Runtime) {
    let deadline = Instant::now() + SCRIPT_TIME;
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));
}

fn run_script(
    code: &str,
    base: &str,
    respond: impl FnOnce(ScriptRequest) -> Outcome<Option<String>>,
) -> Outcome<Option<Value>> {
    let runtime = Runtime::new().map_err(|_| FAILED)?;
    runtime.set_memory_limit(16 * 1024 * 1024);
    runtime.set_max_stack_size(256 * 1024);
    // No host bindings, file/network APIs, module loader or async job pump.
    let context = Context::custom::<(intrinsic::Eval, intrinsic::Json, intrinsic::Date)>(&runtime)
        .map_err(|_| FAILED)?;
    // QuickJS's native regex backtracker does not poll the VM interrupt.
    // Translate only CC Switch's literal base URL suffix idiom; do not enable regex.
    let mut source = code.to_owned();
    for quote in ['"', '\''] {
        let cc_switch = format!(
            r#"{quote}{{{{baseUrl}}}}{quote}.replace(/\/+$/, {quote}{quote}).replace(/\/v1$/, {quote}{quote})"#
        );
        source = source.replace(&cc_switch, &format!("{quote}{VIRTUAL_ORIGIN}{quote}"));
    }
    let source = source.replace("{{baseUrl}}", base);
    set_deadline(&runtime);
    let (request, extractor) = context.with(|ctx| -> Outcome<_> {
        let object: Object = ctx.eval(source).map_err(|_| UNSUPPORTED)?;
        let request: Object = object.get("request").map_err(|_| UNSUPPORTED)?;
        let extractor: Function = object.get("extractor").map_err(|_| UNSUPPORTED)?;
        let serialized = ctx
            .json_stringify(request)
            .map_err(|_| UNSUPPORTED)?
            .ok_or(UNSUPPORTED)?
            .to_string()
            .map_err(|_| UNSUPPORTED)?;
        if serialized.len() > RESULT_BYTES {
            return Err(UNSUPPORTED);
        }
        let request: ScriptRequest = serde_json::from_str(&serialized).map_err(|_| UNSUPPORTED)?;
        Ok((request, Persistent::save(&ctx, extractor)))
    })?;
    let Some(response) = respond(request)? else {
        return Ok(None);
    };

    set_deadline(&runtime);
    context.with(|ctx| {
        let extractor = extractor.restore(&ctx).map_err(|_| FAILED)?;
        let body = ctx.json_parse(response).map_err(|_| FAILED)?;
        let output: rquickjs::Value = extractor.call((body,)).map_err(|_| FAILED)?;
        let serialized = ctx
            .json_stringify(output)
            .map_err(|_| FAILED)?
            .ok_or(FAILED)?
            .to_string()
            .map_err(|_| FAILED)?;
        if serialized.len() > RESULT_BYTES {
            return Err(FAILED);
        }
        serde_json::from_str(&serialized)
            .map(Some)
            .map_err(|_| FAILED)
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScriptRequest {
    url: String,
    method: String,
    host: Option<String>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    body: Option<Value>,
}

impl ScriptRequest {
    fn check(&self, base: Option<&Url>) -> Outcome<()> {
        if self.method != "GET" || self.body.is_some() {
            return Err(UNSUPPORTED);
        }
        checked_path(&self.url)?;
        if let Some(host) = &self.host {
            if host.len() > 253
                || !host.contains('.')
                || host.split('.').any(|label| {
                    label.is_empty()
                        || label.len() > 63
                        || label.starts_with('-')
                        || label.ends_with('-')
                        || !label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
            {
                return Err(UNSUPPORTED);
            }
            if let Some(base) = base {
                if !base
                    .domain()
                    .is_some_and(|domain| domain.eq_ignore_ascii_case(host))
                    || base.port_or_known_default() != Some(443)
                {
                    return Err(UNSUPPORTED);
                }
            }
        }
        Ok(())
    }

    fn headers(&self, secrets: Option<&Secrets<'_>>) -> Outcome<HeaderMap> {
        let mut headers = HeaderMap::new();
        for (name, value) in &self.headers {
            let name = name.to_ascii_lowercase();
            let value = match (name.as_str(), value.as_str()) {
                ("authorization", "Bearer {{apiKey}}") => bearer(secrets.map(|s| s.api_key))?,
                ("authorization", "Bearer {{accessToken}}") => {
                    bearer(secrets.map(|s| s.access_token))?
                }
                ("new-api-user", "{{userId}}") => secret_header(secrets.map(|s| s.user_id), "")?,
                ("accept" | "content-type", "application/json") => {
                    HeaderValue::from_static("application/json")
                }
                // Accept the stock CC Switch header, but do not allow arbitrary user agents.
                ("user-agent", "cc-switch/1.0") => HeaderValue::from_static("JBots"),
                ("x-api-key", "{{apiKey}}") => secret_header(secrets.map(|s| s.api_key), "")?,
                _ => return Err(UNSUPPORTED),
            };
            let name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| UNSUPPORTED)?;
            if headers.insert(name, value).is_some() {
                return Err(UNSUPPORTED);
            }
        }
        Ok(headers)
    }
}

fn bearer(secret: Option<&str>) -> Outcome<HeaderValue> {
    secret_header(secret, "Bearer ")
}

fn secret_header(secret: Option<&str>, prefix: &str) -> Outcome<HeaderValue> {
    let Some(secret) = secret else {
        return Ok(HeaderValue::from_static("placeholder"));
    };
    if secret.is_empty() || secret.len() > 4096 || secret.bytes().any(|b| !b.is_ascii_graphic()) {
        return Err(AUTH);
    }
    let mut value = HeaderValue::from_str(&format!("{prefix}{secret}")).map_err(|_| AUTH)?;
    value.set_sensitive(true);
    Ok(value)
}

fn https_base(input: &str) -> Outcome<Url> {
    let rest = input.strip_prefix("https://").ok_or(UNSUPPORTED)?;
    let authority = rest.split(['/', '?', '#']).next().ok_or(UNSUPPORTED)?;
    if input.len() > 2048
        || authority.is_empty()
        || authority.contains('@')
        || input
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return Err(UNSUPPORTED);
    }
    let base = Url::parse(input).map_err(|_| UNSUPPORTED)?;
    if base.host().is_none()
        || !base.username().is_empty()
        || base.password().is_some()
        || base.query().is_some()
        || base.fragment().is_some()
    {
        return Err(UNSUPPORTED);
    }
    Ok(base)
}

fn virtual_base(base: &Url) -> (&'static str, &str) {
    let path = base.path().trim_end_matches('/');
    // Mirror the conventional /v1 suffix in JS, but keep the configured
    // host and path prefix (which may contain tenant information) in Rust.
    match path.strip_suffix("/v1") {
        Some(prefix) => (VIRTUAL_BASE_V1, prefix),
        None => (VIRTUAL_ORIGIN, path),
    }
}

fn checked_path(request: &str) -> Outcome<(&str, bool)> {
    let (path, relative_to_base) = match request.strip_prefix(VIRTUAL_ORIGIN) {
        Some(path) => (path, true),
        None => (request, false),
    };
    if path.len() > 1024
        || !path.starts_with('/')
        || path.contains("//")
        || path.split('/').any(|part| matches!(part, "." | ".."))
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-._~".contains(&b))
    {
        return Err(UNSUPPORTED);
    }
    Ok((path, relative_to_base))
}

fn request_url(base: &Url, base_prefix: &str, request: &str) -> Outcome<Url> {
    let (path, relative_to_base) = checked_path(request)?;
    let mut target = base.clone();
    if relative_to_base {
        target.set_path(&format!("{base_prefix}{path}"));
    } else {
        target.set_path(path);
    }
    if target.origin() != base.origin() {
        return Err(UNSUPPORTED);
    }
    Ok(target)
}

async fn fetch(url: Url, headers: HeaderMap, timeout: Duration) -> Outcome<Value> {
    let client = crate::build_reqwest_client(|builder| {
        builder
            .tls_backend_rustls()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .timeout(timeout)
    })
    .map_err(|_| FAILED)?;
    let mut response = client
        .get(url)
        .headers(headers)
        .send()
        .await
        .map_err(|_| FAILED)?;
    check_status(response.status())?;
    if response
        .content_length()
        .is_some_and(|len| len > BODY_BYTES as u64)
    {
        return Err(FAILED);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| FAILED)? {
        append_body(&mut body, &chunk)?;
    }
    serde_json::from_slice(&body).map_err(|_| FAILED)
}

fn append_body(body: &mut Vec<u8>, chunk: &[u8]) -> Outcome<()> {
    if chunk.len() > BODY_BYTES - body.len() {
        return Err(FAILED);
    }
    body.extend_from_slice(chunk);
    Ok(())
}

fn check_status(status: StatusCode) -> Outcome<()> {
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(AUTH),
        StatusCode::TOO_MANY_REQUESTS => Err(RATE_LIMITED),
        StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED => {
            Err(UNSUPPORTED)
        }
        status if status.is_success() => Ok(()),
        _ => Err(FAILED),
    }
}

struct Secrets<'a> {
    api_key: &'a str,
    access_token: &'a str,
    user_id: &'a str,
}

impl Secrets<'_> {
    fn numeric(&self, value: f64) -> bool {
        [self.api_key, self.access_token, self.user_id]
            .into_iter()
            .any(|secret| secret.parse::<f64>().is_ok_and(|secret| secret == value))
    }

    fn text(&self, value: &str) -> bool {
        [self.api_key, self.access_token]
            .into_iter()
            .any(|secret| !secret.is_empty() && value.contains(secret))
            || (!self.user_id.is_empty()
                && (value == self.user_id
                    || (self.user_id.parse::<f64>().is_err() && value.contains(self.user_id))))
            || value
                .trim()
                .parse::<f64>()
                .is_ok_and(|number| self.numeric(number))
    }

    fn redact(&self, value: &mut Value) {
        match value {
            Value::Array(values) => values.iter_mut().for_each(|value| self.redact(value)),
            Value::Object(values) => {
                values.retain(|key, _| !self.text(key));
                values.values_mut().for_each(|value| self.redact(value));
            }
            Value::String(text) if self.text(text) => *value = Value::Null,
            Value::Number(number) if number.as_f64().is_some_and(|n| self.numeric(n)) => {
                *value = Value::Null
            }
            _ => {}
        }
    }
}

fn project(output: Value, secrets: &Secrets<'_>) -> Outcome<Value> {
    let outputs = match &output {
        Value::Array(items) if !items.is_empty() && items.len() <= MAX_ITEMS => items.as_slice(),
        Value::Object(_) => std::slice::from_ref(&output),
        _ => return Err(FAILED),
    };
    let mut items = Vec::with_capacity(outputs.len());
    let mut raw = Vec::with_capacity(outputs.len());
    for output in outputs {
        let obj = output.as_object().ok_or(FAILED)?;
        if obj.get("isValid").and_then(Value::as_bool) == Some(false) {
            return Err(AUTH);
        }
        let mut amounts = Map::new();
        for &key in AMOUNTS {
            if let Some(value) = obj.get(key).filter(|v| {
                v.as_f64()
                    .is_some_and(|n| n.is_finite() && !secrets.numeric(n))
            }) {
                amounts.insert(key.to_owned(), value.clone());
            }
        }
        let mut item = amounts.clone();
        if let Some(ms) = obj
            .get("resetsAt")
            .and_then(Value::as_u64)
            .filter(|ms| (1..=8_640_000_000_000_000).contains(ms) && !secrets.numeric(*ms as f64))
        {
            item.insert("resetsAt".into(), json!(ms));
        }
        // Text influenced by a response is never returned verbatim. Only
        // fixed display vocabulary is allowed; unknown labels are omitted.
        for (key, allowed) in [
            (
                "unit",
                &[
                    "CNY", "USD", "EUR", "GBP", "JPY", "HKD", "TWD", "KRW", "¥", "$", "€", "%",
                    "元", "quota", "credits", "tokens", "requests", "次",
                ][..],
            ),
            (
                "planName",
                &[
                    "Account balance",
                    "Key quota",
                    "Weekly quota",
                    "Daily quota",
                    "Total usage",
                    "Cumulative usage",
                    "Usage",
                    "Sub2API",
                    "DeepSeek CNY",
                    "DeepSeek USD",
                    "OpenRouter key limit",
                    "OpenRouter cumulative key usage",
                    "SiliconFlow",
                    "StepFun",
                    "Novita AI",
                    "账户余额",
                    "账户可用余额",
                    "密钥额度",
                    "每周额度",
                    "每日额度",
                    "累计用量",
                ][..],
            ),
            ("extra", &["Unlimited", "unlimited", "不限量", "无限量"][..]),
        ] {
            if let Some(text) = obj
                .get(key)
                .and_then(Value::as_str)
                .filter(|text| allowed.contains(text) && !secrets.text(text))
            {
                item.insert(key.to_owned(), json!(text));
            }
        }
        if item.is_empty() {
            return Err(FAILED);
        }
        items.push(item);
        raw.push(amounts);
    }
    Ok(json!({"items": items, "raw": json!({"items": raw}).to_string()}))
}

#[cfg(test)]
mod tests;
