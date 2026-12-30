use super::super::templates::templates;
use super::*;

fn exercise_preset(base: &str, preset: &Value, sample: &str, path: &str, expected: Value) {
    let id = preset["id"].as_str().unwrap();
    let config = Config {
        code: preset["code"].as_str().unwrap().into(),
        ..Default::default()
    };
    let creds = secrets(["fixture-api-key", "fixture-access-token", "987654321"]);
    validate(&config).unwrap_or_else(|err| panic!("{base} {id}: validate: {err}"));
    let url = https_base(base).unwrap();
    let (script_base, prefix) = virtual_base(&url);
    let mut response: Value = serde_json::from_str(sample).unwrap();
    creds.redact(&mut response);
    let extracted = run_script(&config.code, script_base, |request| {
        request.check(Some(&url))?;
        let target = request_url(&url, prefix, &request.url)?;
        let headers = request.headers(Some(&creds))?;
        assert_eq!(target.origin(), url.origin(), "{base} {id}");
        assert_eq!(target.path(), path, "{base} {id}");
        assert_eq!(headers["accept"], "application/json", "{base} {id}");
        if id == "newapi" {
            assert_eq!(headers["authorization"], "Bearer fixture-access-token");
            assert_eq!(headers["new-api-user"], "987654321");
            assert!(headers["new-api-user"].is_sensitive());
        } else {
            assert_eq!(headers["authorization"], "Bearer fixture-api-key");
            assert!(!headers.contains_key("new-api-user"));
        }
        assert!(headers["authorization"].is_sensitive());
        Ok(Some(response.to_string()))
    })
    .unwrap_or_else(|err| panic!("{base} {id}: script or request: {err}"))
    .unwrap();
    let projected =
        project(extracted, &creds).unwrap_or_else(|err| panic!("{base} {id}: project: {err}"));
    assert_eq!(projected["items"], expected, "{base} {id}");
    let raw: Value = serde_json::from_str(projected["raw"].as_str().unwrap()).unwrap();
    let amounts: Vec<Value> = expected
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            Value::Object(
                item.as_object()
                    .unwrap()
                    .iter()
                    .filter(|(key, _)| matches!(key.as_str(), "remaining" | "total" | "used"))
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
            )
        })
        .collect();
    assert_eq!(raw, json!({"items": amounts}), "{base} {id}");
}

#[test]
fn all_presets_run_with_their_published_samples() {
    let cases = [
        ("https://relay.example:8443/tenant/v1/", None),
        (
            "https://api.deepseek.com/tenant/v1",
            Some((
                "/user/balance",
                json!([{"planName":"DeepSeek CNY","remaining":86.32,"unit":"CNY"}]),
            )),
        ),
        (
            "https://openrouter.ai/tenant/v1",
            Some((
                "/api/v1/key",
                json!([{"planName":"OpenRouter key limit","remaining":15,"total":20,"used":5,"unit":"USD"}]),
            )),
        ),
        (
            "https://api.siliconflow.cn/tenant/v1",
            Some((
                "/v1/user/info",
                json!([{"planName":"SiliconFlow","remaining":12.5,"unit":"CNY"}]),
            )),
        ),
        (
            "https://api.siliconflow.com/tenant/v1",
            Some((
                "/v1/user/info",
                json!([{"planName":"SiliconFlow","remaining":12.5,"unit":"USD"}]),
            )),
        ),
        (
            "https://api.stepfun.com/tenant/v1",
            Some((
                "/v1/accounts",
                json!([{"planName":"StepFun","remaining":12.5,"unit":"CNY"}]),
            )),
        ),
        (
            "https://api.novita.ai/tenant/v1",
            Some((
                "/v3/user/balance",
                json!([{"planName":"Novita AI","remaining":12.5,"unit":"USD"}]),
            )),
        ),
    ];
    for (base, official) in cases {
        let presets = templates(base);
        let mut ids = vec!["sub2api", "newapi", "general", "custom"];
        if official.is_some() {
            ids.insert(0, "official");
        }
        assert_eq!(
            presets
                .iter()
                .map(|preset| preset["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ids,
            "{base}"
        );
        for preset in presets {
            let (path, expected) = match preset["id"].as_str().unwrap() {
                "official" => official.clone().unwrap(),
                "sub2api" => (
                    "/tenant/v1/usage",
                    json!([{"planName":"Key quota","remaining":68,"total":100,"used":32,"unit":"USD"}]),
                ),
                "newapi" => (
                    "/tenant/api/user/self",
                    json!([
                        {"planName":"Account balance","remaining":4200000,"unit":"quota"},
                        {"planName":"Cumulative usage","used":800000,"unit":"quota"}
                    ]),
                ),
                "general" => (
                    "/tenant/user/balance",
                    json!([{"planName":"Account balance","remaining":12.5,"unit":"USD"}]),
                ),
                "custom" => (
                    "/tenant/usage",
                    json!([{"planName":"Usage","remaining":25,"unit":"credits"}]),
                ),
                id => panic!("{base}: missing expectations for {id}"),
            };
            exercise_preset(
                base,
                &preset,
                preset["sample"].as_str().unwrap(),
                path,
                expected,
            );
        }
    }
}

#[test]
fn presets_distinguish_negative_balances_from_unlimited_quota() {
    let base = "https://api.deepseek.com/tenant/v1";
    let presets = templates(base);
    for (id, path, sample, expected) in [
        (
            "official",
            "/user/balance",
            r#"{"is_available":false,"balance_infos":[{"currency":"CNY","total_balance":"-12.50"}]}"#,
            json!([{"planName":"DeepSeek CNY","remaining":-12.5,"unit":"CNY"}]),
        ),
        (
            "newapi",
            "/tenant/api/user/self",
            r#"{"success":true,"data":{"quota":-1,"used_quota":0}}"#,
            json!([{"planName":"Account balance","remaining":-1,"unit":"quota"},{"planName":"Cumulative usage","used":0,"unit":"quota"}]),
        ),
        (
            "sub2api",
            "/tenant/v1/usage",
            r#"{"isValid":true,"remaining":-1}"#,
            json!([{"planName":"Sub2API","extra":"Unlimited"}]),
        ),
    ] {
        let preset = presets.iter().find(|preset| preset["id"] == id).unwrap();
        exercise_preset(base, preset, sample, path, expected);
    }
}

fn secrets([api_key, access_token, user_id]: [&str; 3]) -> Secrets<'_> {
    Secrets {
        api_key,
        access_token,
        user_id,
    }
}

#[test]
fn legacy_sub2api_expression_uses_real_path_without_exposing_real_base() {
    let code = r#"(() => {
        let reads = 0;
        const base = "{{baseUrl}}";
        return {
            get request() {
                reads++;
                return {
                    url: "{{baseUrl}}".replace(/\/+$/, "").replace(/\/v1$/, "") + "/v1/usage",
                    method: "GET",
                    headers: { Authorization: "Bearer {{apiKey}}", "User-Agent": "cc-switch/1.0" }
                };
            },
            extractor: (r) => ({ remaining: r.balance + reads, extra: base })
        };
    })()"#;
    for suffix in ["", "/v1///"] {
        let base = https_base(&format!("https://provider.example:8443/tenant{suffix}")).unwrap();
        let (script_base, prefix) = virtual_base(&base);
        let value = run_script(code, script_base, |request| {
            assert_eq!(request.headers["Authorization"], "Bearer {{apiKey}}");
            let url = request_url(&base, prefix, &request.url).unwrap();
            let headers = request
                .headers(Some(&secrets(["sk-test", "", ""])))
                .unwrap();
            assert_eq!(
                url.as_str(),
                "https://provider.example:8443/tenant/v1/usage"
            );
            assert_eq!(headers["authorization"], "Bearer sk-test");
            assert!(headers["authorization"].is_sensitive());
            Ok(Some(r#"{"balance":41}"#.into()))
        })
        .unwrap()
        .unwrap();
        assert_eq!(value["remaining"], 42);
        assert!(value["extra"].as_str().unwrap().starts_with(VIRTUAL_ORIGIN));
    }
}

#[test]
fn routes_cannot_change_the_authorized_origin_or_pass_query_data() {
    for url in [
        "http://localhost",
        "https://name:key@provider.example/v1",
        "https://provider.example/?key=secret",
    ] {
        assert!(https_base(url).is_err());
    }
    let base = https_base("https://provider.example/tenant/v1").unwrap();
    for url in [
        "//other.example/usage",
        "https://other.example/usage",
        "https://provider.example/usage",
        "https://jbots-usage.invalid.other.example/usage",
        "/a/../b",
        "/a/%2e%2e/b",
        "/a\\b",
        "/a?apiKey={{apiKey}}",
        "/a#fragment",
    ] {
        assert_eq!(
            request_url(&base, virtual_base(&base).1, url),
            Err(UNSUPPORTED),
            "{url}"
        );
    }
    assert_eq!(
        request_url(&base, virtual_base(&base).1, "/user/balance")
            .unwrap()
            .as_str(),
        "https://provider.example/user/balance"
    );
}

#[test]
fn only_get_and_allowlisted_headers_are_accepted() {
    let base = https_base("https://provider.example").unwrap();
    let mut request = ScriptRequest {
        url: "/api/user/self".into(),
        method: "GET".into(),
        host: Some("provider.example".into()),
        headers: BTreeMap::from([
            ("Authorization".into(), "Bearer {{accessToken}}".into()),
            ("New-Api-User".into(), "{{userId}}".into()),
        ]),
        body: None,
    };
    assert_eq!(request.check(Some(&base)), Ok(()));
    assert_eq!(
        request.check(Some(&https_base("https://other.example").unwrap())),
        Err(UNSUPPORTED)
    );
    assert_eq!(
        request.check(Some(&https_base("https://provider.example:8443").unwrap())),
        Err(UNSUPPORTED)
    );
    let creds = secrets(["key", "{{apiKey}}", "7"]);
    let headers = request.headers(Some(&creds)).unwrap();
    assert_eq!(headers["authorization"], "Bearer {{apiKey}}"); // no recursive expansion
    assert_eq!(headers["new-api-user"], "7");
    assert_eq!(
        request
            .headers(Some(&secrets(["", "token\r\nvalue", "7"])))
            .unwrap_err(),
        AUTH
    );
    request.method = "POST".into();
    assert_eq!(request.check(Some(&base)).unwrap_err(), UNSUPPORTED);
    request.method = "GET".into();
    request.body = Some(json!({}));
    assert_eq!(request.check(Some(&base)).unwrap_err(), UNSUPPORTED);
    request.body = None;
    for (header, value) in [
        ("Host", "other.example"),
        ("Cookie", "opaque"),
        ("authorization", "Bearer {{apiKey}}"),
        ("x-api-key", "hardcoded"),
    ] {
        request.headers.insert(header.into(), value.into());
        assert_eq!(request.headers(Some(&creds)).unwrap_err(), UNSUPPORTED);
        request.headers.remove(header);
    }
}

#[test]
fn script_has_no_host_apis_and_bounds_evaluation_and_extraction() {
    let code = r#"(() => {
        if ([typeof fetch, typeof process, typeof require, typeof std, typeof os,
             typeof RegExp, typeof WebSocket, typeof Promise].some(v => v !== 'undefined')) throw Error();
        return { request: {url: '/usage', method: 'GET'}, extractor: r => ({remaining: r.balance}) };
    })()"#;
    let result = run_script(code, VIRTUAL_ORIGIN, |_| {
        Ok(Some(r#"{"balance":0}"#.into()))
    })
    .unwrap()
    .unwrap();
    assert_eq!(result["remaining"], 0);
    let no_request = |_| panic!("invalid script produced a request");
    assert_eq!(
        run_script("while (true) {}", VIRTUAL_ORIGIN, no_request),
        Err(UNSUPPORTED)
    );
    assert_eq!(
        run_script("'a'.repeat(64 * 1024 * 1024)", VIRTUAL_ORIGIN, no_request),
        Err(UNSUPPORTED)
    );
    assert_eq!(
        run_script("(function f() { f(); })()", VIRTUAL_ORIGIN, no_request),
        Err(UNSUPPORTED)
    );
    assert_eq!(
        run_script("/unsafe/.test('unsafe')", VIRTUAL_ORIGIN, no_request),
        Err(UNSUPPORTED)
    );
    let spin =
        "({ request: {url: '/usage', method: 'GET'}, extractor: () => { while (true) {} } })";
    assert_eq!(
        run_script(spin, VIRTUAL_ORIGIN, |_| Ok(Some("{}".into()))),
        Err(FAILED)
    );
}

#[test]
fn provider_reflections_and_free_text_do_not_reach_results() {
    let secrets = secrets(["sk-hidden", "USD", "1234567"]);
    let mut body = json!({ "echo-sk-hidden": true, "data": ["Bearer sk-hidden", "USD", "1234567.0", 1234567, 0] });
    secrets.redact(&mut body);
    assert_eq!(body, json!({"data":[null, null, null, null, 0]}));

    let result = project(json!([
        {"remaining":0, "total":100, "used":50, "resetsAt":1234567890_u64, "unit":"CNY", "planName":"Weekly quota"},
        {"remaining":1234567, "total":{"credential":"reflected"}, "used":"sk-hidden", "extra":"reflected",
         "planName":"reflected", "unit":"USD", "input":"secret", "resetsAt":2222},
        {"extra":"Unlimited"},
    ]), &secrets).unwrap();
    assert_eq!(
        result["items"],
        json!([
            {"remaining":0,"total":100,"used":50,"resetsAt":1234567890_u64,"unit":"CNY","planName":"Weekly quota"},
            {"resetsAt":2222}, {"extra":"Unlimited"}
        ])
    );
    let raw: Value = serde_json::from_str(result["raw"].as_str().unwrap()).unwrap();
    assert_eq!(
        raw,
        json!({"items":[{"remaining":0,"total":100,"used":50},{},{}]})
    );
    assert_eq!(
        project(
            json!({"isValid": false, "invalidMessage":"sk-hidden"}),
            &secrets
        ),
        Err(AUTH)
    );
}

#[tokio::test]
async fn public_entry_points_reject_unauthorized_requests_before_network() {
    let mut config = Config {
        code: r#"({ request: { url: '/user/balance', host: 'official.example', method: 'GET',
            headers: { Authorization: 'Bearer {{apiKey}}' } }, extractor: r => ({remaining: r.balance}) })"#.into(),
        ..Default::default()
    };
    assert_eq!(validate(&config), Ok(()));
    assert_eq!(
        query("https://proxy.example/v1", "sk-fixture", &config).await,
        Err(UNSUPPORTED.into())
    );
    assert_eq!(
        query("https://official.example/v1", "", &config).await,
        Err(AUTH.into())
    );
    config.code = "({ request: { url: 'https://other.example/usage', method: 'GET' }, extractor: () => ({}) })".into();
    assert_eq!(validate(&config), Err(UNSUPPORTED.into()));
}

#[test]
fn status_and_stream_limits_do_not_include_response_content() {
    assert_eq!(check_status(StatusCode::UNAUTHORIZED), Err(AUTH));
    assert_eq!(check_status(StatusCode::FORBIDDEN), Err(AUTH));
    assert_eq!(
        check_status(StatusCode::TOO_MANY_REQUESTS),
        Err(RATE_LIMITED)
    );
    assert_eq!(check_status(StatusCode::NOT_FOUND), Err(UNSUPPORTED));
    assert_eq!(check_status(StatusCode::TEMPORARY_REDIRECT), Err(FAILED));
    let mut body = vec![0; BODY_BYTES - 1];
    append_body(&mut body, &[0]).unwrap();
    assert_eq!(append_body(&mut body, &[1]), Err(FAILED));
    assert_eq!(body.len(), BODY_BYTES);
}
