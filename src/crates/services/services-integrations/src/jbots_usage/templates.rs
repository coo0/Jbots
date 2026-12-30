//! Request/extractor presets adapted from CC Switch (farion1231/cc-switch@c8ee9d0c4):
//! `src/components/UsageScriptModal.tsx` and `src-tauri/src/services/balance.rs`.
//! Copyright (c) 2025 Jason Young. See LICENSE-CC-SWITCH.txt (MIT).

use serde_json::{json, Value};

const SUB2API: &str = r#"    if (!response || typeof response !== "object") throw new Error("Invalid Sub2API response");
    if (response.isValid === false) {
      return [{ isValid: false, invalidMessage: "Sub2API reports invalid key status" }];
    }
    const quota = response.quota || {};
    const remaining = number(response.remaining);
    const limit = number(quota.limit);
    const item = {
      planName: text(response.planName) || "Sub2API",
      unit: text(response.unit) || text(quota.unit),
    };
    // Sub2API uses -1 for unlimited; that is not a negative balance.
    if (remaining !== null && remaining >= 0) item.remaining = remaining;
    if (limit !== null && limit > 0) {
      item.total = limit;
      const used = number(quota.used);
      if (used !== null && used >= 0) item.used = used;
    }
    if (remaining === -1) item.extra = "Unlimited";
    if (item.remaining === undefined && item.total === undefined && !item.extra) {
      throw new Error("Missing Sub2API balance or quota");
    }
    return [item];"#;

const NEW_API: &str = r#"    if (response?.success !== true || !response.data) throw new Error("New API account query failed");
    const data = response.data;
    // Raw quota units: set a conversion only after verifying this site's rate and currency.
    const items = [{ planName: "Account balance", remaining: requiredNumber(data.quota), unit: "quota" }];
    const used = number(data.used_quota);
    if (used !== null) items.push({ planName: "Cumulative usage", used, unit: "quota" });
    return items;"#;

const GENERAL: &str = r#"    if (response?.is_active === false) {
      return [{ isValid: false, invalidMessage: "The provider reports an inactive account" }];
    }
    return [{ planName: "Account balance", remaining: requiredNumber(response?.balance), unit: text(response?.unit) }];"#;

const CUSTOM: &str = r#"    // Example only: adjust the request path and these fields to your provider's API.
    return [{
      planName: text(response?.planName) || "Usage",
      remaining: requiredNumber(response?.remaining),
      unit: text(response?.unit),
    }];"#;

const DEEPSEEK: &str = r#"    const wallets = response?.balance_infos;
    if (!Array.isArray(wallets) || wallets.length === 0) throw new Error("Missing DeepSeek wallets");
    // is_available describes funds, not authorization. Keep each wallet separate.
    return wallets.map(wallet => {
      const unit = text(wallet?.currency);
      if (!unit) throw new Error("Missing DeepSeek wallet currency");
      return { planName: "DeepSeek " + unit, remaining: requiredNumber(wallet.total_balance), unit };
    });"#;

const OPENROUTER: &str = r#"    // /key works with inference keys. It does not report the account wallet.
    const data = response?.data;
    if (!data) throw new Error("Missing OpenRouter key data");
    if (data.limit === null && data.limit_remaining === null) {
      return [{ planName: "OpenRouter cumulative key usage", used: requiredNumber(data.usage), unit: "USD" }];
    }
    const total = requiredNumber(data.limit);
    const remaining = requiredNumber(data.limit_remaining);
    return [{ planName: "OpenRouter key limit", remaining, total, used: requiredNumber(total - remaining), unit: "USD" }];"#;

const API_KEY_HEADER: &str = "Authorization: 'Bearer {{apiKey}}'";
const ACCOUNT_HEADERS: &str =
    "Authorization: 'Bearer {{accessToken}}', 'New-Api-User': '{{userId}}'";

fn preset(
    id: &str,
    path: &str,
    host: Option<&str>,
    headers: &str,
    extract: &str,
    sample: Value,
) -> Value {
    // Only the virtual origin and optional /v1 reach JS. Rust restores the
    // configured mount prefix for virtual URLs and checks official hosts itself.
    let (base, url, host_field) = match host {
        Some(host) => ("", format!("{path:?}"), format!("\n      host: {host:?},")),
        None => (
            r#"
  const baseUrl = "{{baseUrl}}";
  const base = baseUrl.endsWith("/v1") ? baseUrl.slice(0, -3) : baseUrl;"#,
            format!("base + {path:?}"),
            String::new(),
        ),
    };
    let code = format!(
        r#"(() => {{{base}
  const number = value => {{
    if (typeof value === "string" && value.trim() !== "") value = Number(value);
    return Number.isFinite(value) ? value : null;
  }};
  const requiredNumber = value => {{
    const amount = number(value);
    if (amount === null) throw new Error("Missing or invalid usage amount");
    return amount;
  }};
  const text = value => typeof value === "string" && value.trim() ? value : undefined;
  return {{
    request: {{
      url: {url},{host_field}
      method: "GET",
      headers: {{ Accept: "application/json", {headers} }},
    }},
    extractor: function (response) {{
{extract}
    }},
  }};
}})()"#
    );
    json!({ "id": id, "code": code, "sample": sample.to_string() })
}

fn official(base_url: &str) -> Option<Value> {
    let rest = base_url.strip_prefix("https://")?;
    if base_url.len() > 2048
        || rest.contains(['?', '#'])
        || rest
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return None;
    }
    let authority = rest.split('/').next()?.to_ascii_lowercase();
    let host = authority.strip_suffix(":443").unwrap_or(&authority);
    let (path, extract, sample) = match host {
        "api.deepseek.com" => (
            "/user/balance",
            DEEPSEEK,
            json!({"is_available": true, "balance_infos": [{"currency": "CNY", "total_balance": "86.32"}]}),
        ),
        "openrouter.ai" => (
            "/api/v1/key",
            OPENROUTER,
            json!({"data": {"limit": 20, "limit_remaining": 15, "usage": 8}}),
        ),
        "api.siliconflow.cn" | "api.siliconflow.com" => (
            "/v1/user/info",
            if host.ends_with(".cn") {
                r#"    return [{ planName: "SiliconFlow", remaining: requiredNumber(response?.data?.totalBalance), unit: "CNY" }];"#
            } else {
                r#"    return [{ planName: "SiliconFlow", remaining: requiredNumber(response?.data?.totalBalance), unit: "USD" }];"#
            },
            json!({"code": 20000, "data": {"totalBalance": "12.50"}}),
        ),
        "api.stepfun.com" => (
            "/v1/accounts",
            r#"    return [{ planName: "StepFun", remaining: requiredNumber(response?.balance), unit: "CNY" }];"#,
            json!({"balance": "12.50"}),
        ),
        "api.novita.ai" => (
            "/v3/user/balance",
            r#"    return [{ planName: "Novita AI", remaining: requiredNumber(response?.availableBalance) / 10000, unit: "USD" }];"#,
            json!({"availableBalance": 125000}),
        ),
        _ => return None,
    };
    Some(preset(
        "official",
        path,
        Some(host),
        API_KEY_HEADER,
        extract,
        sample,
    ))
}

/// Returns public, editable presets, ordered with the recommended preset first.
pub(super) fn templates(base_url: &str) -> Vec<Value> {
    let mut presets = Vec::with_capacity(5);
    presets.extend(official(base_url));
    presets.extend([
        preset(
            "sub2api",
            "/v1/usage",
            None,
            API_KEY_HEADER,
            SUB2API,
            json!({"isValid": true, "planName": "Key quota", "remaining": 68, "quota": {"limit": 100, "used": 32, "unit": "USD"}}),
        ),
        preset(
            "newapi",
            "/api/user/self",
            None,
            ACCOUNT_HEADERS,
            NEW_API,
            json!({"success": true, "data": {"quota": 4200000, "used_quota": 800000}}),
        ),
        preset(
            "general",
            "/user/balance",
            None,
            API_KEY_HEADER,
            GENERAL,
            json!({"is_active": true, "balance": "12.50", "unit": "USD"}),
        ),
        preset(
            "custom",
            "/usage",
            None,
            API_KEY_HEADER,
            CUSTOM,
            json!({"planName": "Usage", "remaining": 25, "unit": "credits"}),
        ),
    ]);
    presets
}

#[cfg(test)]
mod tests {
    use super::super::{engine, Config};
    use super::*;
    use rquickjs::{context::intrinsic, Context, Runtime};

    const VIRTUAL_BASE: &str = "https://jbots-usage.invalid";
    const VIRTUAL_BASE_V1: &str = "https://jbots-usage.invalid/v1";

    fn config(preset: &Value) -> Config {
        Config {
            code: preset["code"].as_str().unwrap().to_owned(),
            ..Default::default()
        }
    }

    fn evaluate(preset: &Value, base: &str, response: &Value) -> rquickjs::Result<Value> {
        let runtime = Runtime::new()?;
        let context =
            Context::custom::<(intrinsic::Eval, intrinsic::Json, intrinsic::Date)>(&runtime)?;
        let code = preset["code"]
            .as_str()
            .unwrap()
            .replace("{{baseUrl}}", base);
        context.with(|ctx| {
            let result: String = ctx.eval(format!(
                "const config = {code}; JSON.stringify([config.request, config.extractor({response})]);"
            ))?;
            Ok(serde_json::from_str(&result).unwrap())
        })
    }

    fn sample(preset: &Value) -> Value {
        serde_json::from_str(preset["sample"].as_str().unwrap()).unwrap()
    }

    #[test]
    fn recommends_only_verified_https_origins() {
        for base in [
            "https://api.deepseek.com.example/v1",
            "https://sub.api.deepseek.com/v1",
            "https://api.deepseek.com@proxy.example/v1",
            "https://proxy.example/api.deepseek.com/v1",
            "https://proxy.example/?url=https://api.deepseek.com",
            "https://api.deepseek.com:8443/v1",
            "https://api.deepseek.com/v1?query=value",
            "https://api.deepseek.com/v1#fragment",
            "HTTPS://api.deepseek.com/v1",
            "http://api.deepseek.com/v1",
            "api.deepseek.com/v1",
        ] {
            let ids: Vec<_> = templates(base)
                .into_iter()
                .map(|preset| preset["id"].as_str().unwrap().to_owned())
                .collect();
            assert_eq!(ids, ["sub2api", "newapi", "general", "custom"], "{base}");
        }
    }

    #[test]
    fn official_presets_declare_a_host_and_use_a_root_path() {
        for (authority, host, path, remaining, unit) in [
            (
                "API.DEEPSEEK.COM:443",
                "api.deepseek.com",
                "/user/balance",
                86.32,
                "CNY",
            ),
            ("openrouter.ai", "openrouter.ai", "/api/v1/key", 15.0, "USD"),
            (
                "api.siliconflow.cn",
                "api.siliconflow.cn",
                "/v1/user/info",
                12.5,
                "CNY",
            ),
            (
                "api.siliconflow.com",
                "api.siliconflow.com",
                "/v1/user/info",
                12.5,
                "USD",
            ),
            (
                "api.stepfun.com",
                "api.stepfun.com",
                "/v1/accounts",
                12.5,
                "CNY",
            ),
            (
                "api.novita.ai",
                "api.novita.ai",
                "/v3/user/balance",
                12.5,
                "USD",
            ),
        ] {
            let presets = templates(&format!("https://{authority}/mount/v1/"));
            let preset = &presets[0];
            assert_eq!(preset["id"], "official");
            assert_eq!(presets[1]["id"], "sub2api");
            assert_eq!(engine::validate(&config(preset)), Ok(()));
            let result = evaluate(preset, VIRTUAL_BASE_V1, &sample(preset)).unwrap();
            let request = &result[0];
            assert_eq!(request["host"], host);
            assert_eq!(request["url"], path);
            assert_eq!(request["method"], "GET");
            assert_eq!(request["headers"]["Authorization"], "Bearer {{apiKey}}");
            assert_eq!(result[1][0]["remaining"].as_f64(), Some(remaining));
            assert_eq!(result[1][0]["unit"], unit);
        }
    }

    #[tokio::test]
    async fn engine_checks_official_host_before_credentials_or_network() {
        let official = "https://api.deepseek.com/v1";
        let cfg = config(&templates(official)[0]);
        // Empty credentials keep both outcomes offline even if routing regresses.
        for base in [
            "https://relay.example/v1",
            "https://api.deepseek.com:8443/v1",
        ] {
            assert_eq!(
                engine::query(base, "", &cfg).await,
                Err("unsupported".into())
            );
        }
        assert_eq!(engine::query(official, "", &cfg).await, Err("auth".into()));
    }

    #[test]
    fn generic_presets_normalize_both_virtual_bases_and_keep_header_tokens() {
        for (preset, path) in templates("https://relay.example/mount/v1").iter().zip([
            "/v1/usage",
            "/api/user/self",
            "/user/balance",
            "/usage",
        ]) {
            assert_eq!(engine::validate(&config(preset)), Ok(()));
            for base in [VIRTUAL_BASE, VIRTUAL_BASE_V1] {
                let result = evaluate(preset, base, &sample(preset)).unwrap();
                let request = &result[0];
                assert!(request.get("host").is_none());
                assert_eq!(request["url"], format!("{VIRTUAL_BASE}{path}"));
                assert_eq!(request["method"], "GET");
                assert_eq!(request["headers"]["Accept"], "application/json");
                if preset["id"] == "newapi" {
                    assert_eq!(
                        request["headers"]["Authorization"],
                        "Bearer {{accessToken}}"
                    );
                    assert_eq!(request["headers"]["New-Api-User"], "{{userId}}");
                    assert!(result[1][0].get("total").is_none());
                    assert_eq!(result[1][1]["used"], 800000);
                } else {
                    assert_eq!(request["headers"]["Authorization"], "Bearer {{apiKey}}");
                }
                assert!(result[1][0]["remaining"].is_number());
            }
        }
    }

    #[test]
    fn unlimited_missing_and_zero_are_distinct() {
        let base = "https://relay.example";
        let sub2api = &templates(base)[0];
        let unlimited = evaluate(sub2api, VIRTUAL_BASE, &json!({"remaining": -1})).unwrap();
        assert!(unlimited[1][0].get("remaining").is_none());
        assert_eq!(unlimited[1][0]["extra"], "Unlimited");
        assert!(unlimited[1][0].get("resetsAt").is_none());
        let zero = evaluate(sub2api, VIRTUAL_BASE, &json!({"remaining": 0})).unwrap();
        assert_eq!(zero[1][0]["remaining"], 0);
        assert!(evaluate(sub2api, VIRTUAL_BASE, &json!({"remaining": null})).is_err());

        let base = "https://api.deepseek.com/v1";
        let deepseek = &templates(base)[0];
        let wallets = evaluate(
            deepseek,
            VIRTUAL_BASE_V1,
            &json!({"is_available": false, "balance_infos": [
                {"currency": "CNY", "total_balance": "0.00"},
                {"currency": "USD", "total_balance": "-1.50"}
            ]}),
        )
        .unwrap();
        assert_eq!(wallets[1][0]["remaining"], 0);
        assert_eq!(wallets[1][1]["remaining"], -1.5);
        assert!(evaluate(
            deepseek,
            VIRTUAL_BASE_V1,
            &json!({"balance_infos": [{"currency": "CNY"}]})
        )
        .is_err());

        let base = "https://openrouter.ai/api/v1";
        let openrouter = &templates(base)[0];
        let uncapped = evaluate(
            openrouter,
            VIRTUAL_BASE_V1,
            &json!({"data": {"limit": null, "limit_remaining": null, "usage": 0}}),
        )
        .unwrap();
        assert!(uncapped[1][0].get("remaining").is_none());
        assert_eq!(uncapped[1][0]["used"], 0);
        assert!(evaluate(
            openrouter,
            VIRTUAL_BASE_V1,
            &json!({"data": {"limit": 20, "usage": 0}})
        )
        .is_err());
    }
}
