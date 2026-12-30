use super::*;
use crate::service::session::UserMessageData;
use serde_json::json;
use sha2::{Digest, Sha256};

fn options() -> Options {
    Options {
        scope: Scope::Full,
        images: true,
        tools: true,
        details: false,
        thinking: false,
        zip: false,
        labels: Labels {
            user: "You".into(),
            assistant: "OpenBitFun".into(),
            missing: "Missing".into(),
            static_only: "Static only".into(),
            turns: "Turns".into(),
            tools: "Tool calls".into(),
            contents: "Contents".into(),
            thinking: "Thinking".into(),
        },
    }
}

fn sample() -> DialogTurnData {
    let mut turn = DialogTurnData::new(
        "t".into(),
        0,
        "s".into(),
        UserMessageData {
            id: "user".into(),
            content: "What changed?".into(),
            timestamp: 1,
            metadata: None,
        },
    );
    turn.model_rounds.push(serde_json::from_value(json!({
        "id":"r","turnId":"t","roundIndex":0,"startTime":1,"timestamp":1,"status":"completed",
        "textItems":[
            {"id":"old","content":"superseded","isStreaming":false,"timestamp":1,"attemptIndex":0},
            {"id":"hidden","content":"subagent secret","isStreaming":false,"timestamp":1,"isSubagentItem":true,"attemptIndex":1},
            {"id":"a","content":"Before","isStreaming":false,"orderIndex":1,"timestamp":1,"attemptIndex":1},
            {"id":"b","content":"After","isStreaming":false,"orderIndex":3,"timestamp":1,"attemptIndex":1}
        ],
        "thinkingItems":[{"id":"think","content":"private reasoning","isStreaming":false,"isCollapsed":true,"timestamp":1,"attemptIndex":1}],
        "toolItems":[{"id":"tool","toolName":"Read","toolCall":{"id":"tool","input":{"secret":"secret-input"}},
            "toolResult":{"result":"secret-output","success":true},"startTime":1,"attemptIndex":1,"orderIndex":2}]
    })).unwrap());
    turn
}

fn render(turn: &DialogTurnData, opts: &Options) -> (String, usize) {
    let (mut file, missing) = document::render(
        PathBuf::new(),
        None,
        "<Title>",
        std::slice::from_ref(turn),
        opts,
    )
    .unwrap();
    let mut text = String::new();
    file.read_to_string(&mut text).unwrap();
    (text, missing)
}

#[test]
fn visibility_order_and_privacy_are_applied_before_serialization() {
    let mut opts = options();
    let mut turn = sample();
    let (text, _) = render(&turn, &opts);
    assert!(
        text.find("Before").unwrap() < text.find("Read").unwrap()
            && text.find("Read").unwrap() < text.find("After").unwrap()
    );
    for hidden in [
        "superseded",
        "subagent secret",
        "secret-input",
        "secret-output",
        "private reasoning",
    ] {
        assert!(!text.contains(hidden));
    }
    opts.details = true;
    opts.thinking = true;
    let (text, _) = render(&turn, &opts);
    assert!(text.contains("secret-output") && text.contains("private reasoning"));
    let mut last = turn.model_rounds[0].clone();
    last.text_items.truncate(1);
    last.text_items[0].attempt_index = Some(1);
    last.text_items[0].content = "Final response".into();
    turn.model_rounds.push(last);
    opts.scope = Scope::Answers;
    let (text, _) = render(&turn, &opts);
    assert!(text.contains("What changed?") && text.contains("Final response"));
    assert!(
        !text.contains("Before")
            && !text.contains("secret-output")
            && !text.contains("private reasoning")
    );
    opts.scope = Scope::Final;
    assert!(!render(&turn, &opts).0.contains("What changed?"));
}

#[test]
fn offline_rich_text_does_not_copy_active_content() {
    let mut turn = sample();
    turn.user_message.content = r#"<script>alert('unsafe')</script>

[ok](https://example.org) [unsafe](javascript:alert) ![pixel](https://tracker.invalid/p)

|One|Two|
|---|---|
|a|b|

$\frac{x}{2}$ and $$x^2$$

```rust
let x = "<script>";
```

```diff
+new
-old
```"#
        .into();
    let (text, missing) = render(&turn, &options());
    assert_eq!(missing, 1);
    for needle in [
        "&lt;Title&gt;",
        "<table>",
        "<math",
        "<mfrac",
        "<msup",
        "noopener noreferrer",
        "class=\"added\"",
        "class=\"source rust\"",
    ] {
        assert!(
            text.contains(needle),
            "missing {needle} in {}",
            text.split("</style>").last().unwrap()
        );
    }
    assert!(
        !text.contains("<script")
            && !text.contains("javascript:")
            && !text.contains("tracker.invalid")
    );
}

#[test]
fn sealed_chart_and_legacy_image_are_portable() {
    let mut turn = sample();
    let image = crate::agentic::image_analysis::attachments::test_image()
        .data_url
        .unwrap();
    turn.user_message.metadata = Some(json!({"images":[{"dataUrl":image}]}));
    let source = r#"<figure data-openbitfun-visualize><script type="application/json">{"type":"bar","title":"Latency","rows":[{"x":"A","y":123}]}</script></figure>"#;
    let uri = "openbitfun://current-session/artifacts/visualizations/v2/test.html";
    turn.published_figures.insert(
        uri.into(),
        Some(serde_json::from_value(json!({"source":source,"contentBytes":source.len()})).unwrap()),
    );
    turn.model_rounds[0].text_items[2].content =
        "visualize{\"path\":\"artifacts/visualizations/v2/test.html\"}".into();
    let (text, missing) = render(&turn, &options());
    assert_eq!(missing, 0);
    assert!(text.contains(&image) && text.contains("<rect") && text.contains("123</td>"));
    assert_eq!(text.matches("<figure>").count(), 1);
    assert!(!text.contains("<script") && !text.contains("visualizations/v2"));
    let mut opts = options();
    opts.images = false;
    let (text, _) = render(&turn, &opts);
    assert!(!text.contains("<img") && !text.contains("<figure>"));
}

#[tokio::test]
async fn zip_assets_are_deduplicated_and_ranges_are_session_bound() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("attachments/images");
    std::fs::create_dir_all(&dir).unwrap();
    let image = crate::agentic::image_analysis::attachments::test_image()
        .data_url
        .unwrap();
    let bytes = STANDARD.decode(image.split_once(',').unwrap().1).unwrap();
    let name = format!("{:x}.png", Sha256::digest(&bytes));
    std::fs::write(dir.join(&name), &bytes).unwrap();
    let path = format!("openbitfun://current-session/attachments/images/{name}");
    let mut turn = sample();
    turn.user_message.metadata = Some(
        json!({"images":[{"imagePath":path},{"image_path":path},{"image_path":"/etc/passwd"}]}),
    );
    let mut opts = options();
    opts.zip = true;
    let root_path = root.path().to_path_buf();
    let ExportResponse::File { id, size, missing } =
        start(root_path.clone(), None, "Offline".into(), vec![turn], opts)
            .await
            .unwrap()
    else {
        panic!()
    };
    assert_eq!(missing, 1);
    let read = || ExportOperation::Read { id, offset: 0 };
    assert!(transfer(root_path.join("wrong"), read()).await.is_err());
    let ExportResponse::Chunk { next, base64, .. } =
        transfer(root_path.clone(), read()).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(next, size);
    let mut zip = zip::ZipArchive::new(io::Cursor::new(STANDARD.decode(base64).unwrap())).unwrap();
    assert_eq!(zip.len(), 2);
    let mut html = String::new();
    zip.by_name("index.html")
        .unwrap()
        .read_to_string(&mut html)
        .unwrap();
    assert!(
        html.contains(&format!("assets/{name}"))
            && !html.contains("passwd")
            && !html.contains("openbitfun://")
    );
    assert!(zip.by_name(&format!("assets/{name}")).is_ok());
    transfer(root_path.clone(), ExportOperation::Release { id })
        .await
        .unwrap();
    assert!(transfer(root_path, read()).await.is_err());
}

#[test]
fn only_recorded_runtime_snapshots_from_this_workspace_are_embedded() {
    let root = tempfile::tempdir().unwrap();
    let assets = root.path().join("attachments/images");
    std::fs::create_dir_all(&assets).unwrap();
    let image = crate::agentic::image_analysis::attachments::test_image()
        .data_url
        .unwrap();
    let bytes = STANDARD.decode(image.split_once(',').unwrap().1).unwrap();
    let name = format!("{:x}.png", Sha256::digest(&bytes));
    std::fs::write(assets.join(&name), &bytes).unwrap();
    let mut turn = sample();
    let uri = format!("openbitfun://runtime/workspace/attachments/images/{name}");
    turn.user_message.metadata = Some(json!({
        "original_text": format!("Read ![image]({uri}) #file:/private/secret/notes.pdf"),
        "fileAttachments":[{"name":"notes.pdf","path":"/private/secret/notes.pdf"}],
        "images":[{"imagePath":uri},{"image_path":assets.join(&name)},{"image_path":uri.replace("/workspace/","/another/")}]
    }));
    let (mut file, missing) = document::render(
        root.path().join("sessions/s"),
        Some("workspace"),
        "Pictures",
        &[turn],
        &options(),
    )
    .unwrap();
    let mut html = String::new();
    file.read_to_string(&mut html).unwrap();
    assert_eq!(html.matches(&image).count(), 2);
    assert_eq!(missing, 3);
    assert!(html.contains("notes.pdf") && !html.contains("/private/secret/"));
}

#[tokio::test]
async fn large_html_is_read_in_repeatable_ranges() {
    let mut turn = sample();
    turn.user_message.content = "A long line of text. ".repeat(30000);
    let directory = PathBuf::from("sessions/large");
    let ExportResponse::File { id, size, .. } = start(
        directory.clone(),
        None,
        "Large".into(),
        vec![turn],
        options(),
    )
    .await
    .unwrap() else {
        panic!()
    };
    assert!(size > CHUNK);
    for offset in [0, 0, CHUNK] {
        let ExportResponse::Chunk { next, base64, .. } =
            transfer(directory.clone(), ExportOperation::Read { id, offset })
                .await
                .unwrap()
        else {
            panic!()
        };
        assert_eq!(next, (offset + CHUNK).min(size));
        assert_eq!(STANDARD.decode(base64).unwrap().len() as u64, next - offset);
    }
    assert!(transfer(
        directory.clone(),
        ExportOperation::Read { id, offset: size }
    )
    .await
    .is_err());
    transfer(directory, ExportOperation::Release { id })
        .await
        .unwrap();
}

#[test]
fn consecutive_tools_fold_and_failed_figures_are_explicit() {
    let mut turn = sample();
    let round = &mut turn.model_rounds[0];
    let mut second = round.tool_items[0].clone();
    second.tool_name = "Search".into();
    round.tool_items.push(second);
    turn.published_figures.insert(
        "openbitfun://current-session/artifacts/visualizations/v2/no.html".into(),
        None,
    );
    let source = r#"<script>alert(1)</script><canvas></canvas>"#;
    turn.published_figures.insert(
        "openbitfun://current-session/artifacts/visualizations/v2/interactive.html".into(),
        Some(serde_json::from_value(json!({"source":source,"contentBytes":source.len()})).unwrap()),
    );
    let (html, missing) = render(&turn, &options());
    assert_eq!(missing, 2);
    assert!(html.contains("<details><summary>Tool calls</summary>"));
    assert!(html.contains("Static only") && html.contains("Missing"));
    assert!(!html.contains("alert(1)"));
}

#[test]
fn sidebar_links_follow_persisted_turns_and_are_absent_for_a_single_answer() {
    let mut first = sample();
    first.user_message.content = "<About> & links".into();
    let mut last = sample();
    last.turn_index = 7;
    let mut opts = options();
    let turns = [first, last];
    let export = |opts: &Options| {
        let (mut file, _) =
            document::render(PathBuf::new(), None, "Example", &turns, opts).unwrap();
        let mut html = String::new();
        file.read_to_string(&mut html).unwrap();
        html
    };
    let html = export(&opts);
    let (sidebar, body) = html.split_once("<main>").unwrap();
    assert!(sidebar.contains(r#"<aside class="toc">"#));
    assert!(sidebar.contains("&lt;About&gt; &amp; links"));
    assert!(sidebar.contains(r##"href="#turn-7""##));
    assert!(body.contains(r#"id="turn-7""#));
    assert!(!body.contains("<nav"));
    opts.scope = Scope::Final;
    assert!(!export(&opts).contains("<aside"));
    opts.scope = Scope::Full;
    assert!(!render(&turns[0], &opts).0.contains("<nav"));
}
