use std::{io::Write, path::Path, process::{Command, Stdio}};

use serde_json::{Value, json};

fn instructions(data_dir: &Path, chat_id: &str) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_stampede"))
        .arg("chat-tools").arg("--data-dir").arg(data_dir).args(["--chat-id", chat_id])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    writeln!(child.stdin.take().unwrap(), "{}", json!({ "id": 1, "method": "initialize" })).unwrap();
    let output = child.wait_with_output().unwrap();
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    response["result"]["instructions"].as_str().unwrap().to_owned()
}

#[test]
fn chat_html_tool_speaks_mcp_and_validates_snippets() {
    let root = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_stampede"))
        .arg("chat-tools").arg("--data-dir").arg(root.path())
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let requests = [
        json!({ "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-11-25" } }),
        json!({ "method": "notifications/initialized" }),
        json!({ "id": 2, "method": "tools/list" }),
        json!({ "id": 3, "method": "tools/call", "params": { "name": "render_html", "arguments": { "title": "Flow", "html": "<svg></svg>" } } }),
        json!({ "id": 4, "method": "tools/call", "params": { "name": "render_html", "arguments": { "title": "Flow", "html": " " } } }),
        json!({ "id": 5, "method": "tools/call", "params": { "name": "render_html", "arguments": { "title": "Flow", "html": "x".repeat(256 * 1024 + 1) } } }),
        json!({ "id": 6, "method": "ping" }),
    ];
    for request in requests {
        writeln!(input, "{request}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let responses: Vec<Value> = String::from_utf8(output.stdout).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(responses.len(), 6);
    assert_eq!(responses[0]["result"]["capabilities"], json!({ "tools": {} }));
    let instructions = responses[0]["result"]["instructions"].as_str().unwrap();
    let discovery = instructions.lines().next().unwrap();
    assert!(discovery.contains("render_html") && discovery.contains("ask_questions"), "{discovery}");
    assert!(instructions.contains("render_media"));
    let names: Vec<_> = responses[1]["result"]["tools"].as_array().unwrap().iter().map(|tool| tool["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["list_rigs", "delegate_to_rig", "read_subagent", "wait_for_subagent", "ask_questions", "stage_command", "read_terminal", "run_compute", "search_project", "project_automation", "home_projects", "linked_chats", "home_memory", "assistant_integrations", "use_integration", "render_html", "render_media", "pr_review"]);
    assert_eq!(responses[2]["result"]["isError"], false);
    assert_eq!(responses[3]["result"]["isError"], true);
    assert_eq!(responses[4]["result"]["isError"], true);
    assert_eq!(responses[5], json!({ "jsonrpc": "2.0", "id": 6, "result": {} }));
}

#[test]
fn chats_receive_document_instructions_in_plain_folders_and_artifact_instructions_in_projects() {
    use std::fs;

    let root = tempfile::tempdir().unwrap();
    let repo = crate::common::init(root.path(), "repo");
    let nested = repo.join("documents");
    fs::create_dir(&nested).unwrap();
    fs::create_dir(root.path().join("chats")).unwrap();
    for (agent, cwd, owner, plain, disabled) in [
        ("codex", root.path(), json!({ "project": "docs" }), true, vec![]),
        ("antigravity", nested.as_path(), json!({ "project": "docs" }), false, vec!["render_html"]),
        ("claude-code", nested.as_path(), json!("drawer"), false, vec!["ask_questions"]),
        ("claude-code", nested.as_path(), json!({ "project": "docs" }), false, vec![]),
    ] {
        let chat = json!({
            "id": "0123abcd", "owner": owner, "rig": "agent", "agent": agent,
            "created": 1, "status": "done", "viewedSinceDone": false, "cwd": cwd, "disabledTools": disabled
        });
        fs::write(root.path().join("chats/0123abcd.json"), chat.to_string()).unwrap();
        let text = instructions(root.path(), "0123abcd");
        assert_eq!(text.contains("look for a lock file beside it whose name starts with ~$"), plain, "{text}");
        let artifacts = owner != "drawer";
        let discovery = text.lines().next().unwrap();
        assert!(discovery.len() <= 220, "{discovery}");
        assert_eq!(discovery.contains("ChatGPT"), agent == "codex");
        assert_eq!(text.contains("ALL_TOOLS"), agent == "codex");
        assert_eq!(text.contains("Claude's native Artifact tool"), agent == "claude-code");
        assert!(!text.contains("mcp__stampede_chat__epic"));
        assert_eq!(discovery.contains(".stampede/artifacts/<name>/index.html"), artifacts, "{discovery}");
        for tool in ["render_html", "ask_questions"] {
            assert_eq!(discovery.contains(tool), !disabled.contains(&tool), "{discovery}");
        }
        assert_eq!([text.contains(".stampede/artifacts/"), text.contains("stampede.store")], [artifacts; 2], "{text}");
        assert!(text.contains(&format!("--data-dir {}", root.path().display())), "{text}");
    }
}

#[tokio::test]
async fn script_errors_accompany_the_next_prompt_once_across_devices_and_restarts() {
    use crate::common::{Server, control, next_control, next, close_chat};
    use std::{fs, time::Duration};
    use tokio::time::timeout;
    use tokio_tungstenite::connect_async;

    let scratch = tempfile::tempdir().unwrap();
    let received = scratch.path().join("received.jsonl");
    let config = r#"
[[rig]]
name = "agent"
agent = "claude-code"
env = { STAMPEDE_FAKE_FIXTURE = "render-errors" }
"#;
    let mut server = Server::with_env("chat-html-", config, vec![("STAMPEDE_FAKE_RECEIVED", received.clone().into())]).await;
    let connect = |port| async move { connect_async(format!("ws://127.0.0.1:{port}/ws")).await.unwrap().0 };
    let mut socket = connect(server.port).await;
    control(&mut socket, json!({ "type": "hello", "deviceId": "first" })).await;
    next_control(&mut socket, "hello").await;
    control(&mut socket, json!({ "type": "project.open", "path": "~" })).await;
    let project = next_control(&mut socket, "project.opened").await["projectId"].clone();
    control(&mut socket, json!({ "type": "chat.create", "projectId": project, "rig": "agent" })).await;
    let chat = next_control(&mut socket, "chat.created").await["chat"]["id"].as_str().unwrap().to_owned();
    control(&mut socket, json!({ "type": "chat.attach", "chatId": chat })).await;
    next_control(&mut socket, "chat.items").await;

    let prompts = || -> Vec<String> {
        fs::read_to_string(&received).unwrap().lines().filter_map(|line| {
            let value: Value = serde_json::from_str(line).unwrap();
            (value["type"] == "user").then(|| value["message"]["content"].as_str().unwrap().to_owned())
        }).collect()
    };
    control(&mut socket, json!({ "type": "chat.send", "chatId": chat, "text": "Render a card." })).await;
    let card = timeout(Duration::from_secs(10), async {
        loop {
            let message = next_control(&mut socket, "chat.item").await;
            if message["item"]["kind"] == "html" { break message; }
        }
    }).await.unwrap();
    assert_eq!(card["item"]["title"], "Flow");
    done(&mut socket, &chat).await;

    let report = json!({ "type": "chat.render.error", "chatId": chat, "index": card["index"], "message": "ReferenceError: missing\n  at script" });
    control(&mut socket, report.clone()).await;
    control(&mut socket, json!({ "type": "chat.render.error", "chatId": chat, "index": 999, "message": "invalid card" })).await;
    let page = server.root.path().join("home/.stampede/artifacts/plot/index.html");
    fs::create_dir_all(page.parent().unwrap()).unwrap();
    fs::write(&page, "<script>throw Error('broken')</script>").unwrap();
    let artifact_report = json!({ "type": "chat.render.error", "chatId": chat, "artifact": ".stampede/artifacts/plot", "message": "Error: broken" });
    control(&mut socket, artifact_report.clone()).await;
    control(&mut socket, json!({ "type": "ping" })).await;
    next_control(&mut socket, "pong").await;
    assert_eq!(prompts(), ["Render a card."]);

    server.restart().await;
    let mut socket = connect(server.port).await;
    control(&mut socket, json!({ "type": "hello", "deviceId": "second" })).await;
    next_control(&mut socket, "hello").await;
    control(&mut socket, json!({ "type": "chat.attach", "chatId": chat })).await;
    let restored = next_control(&mut socket, "chat.items").await;
    assert_eq!(restored["items"][card["index"].as_u64().unwrap() as usize], card["item"]);
    control(&mut socket, report.clone()).await;
    control(&mut socket, artifact_report.clone()).await;
    control(&mut socket, json!({ "type": "chat.send", "chatId": chat, "text": "/grill Fix this." })).await;
    let item = timeout(Duration::from_secs(10), async {
        loop {
            let message = next(&mut socket).await;
            if message["type"] == "chat.item" && message["item"]["kind"] == "user" { break message["item"].clone(); }
        }
    }).await.unwrap();
    assert_eq!(item["template"], "render-errors");
    assert_eq!(item["text"], "/render-errors /grill Fix this.");
    done(&mut socket, &chat).await;
    let sent = prompts();
    assert_eq!(sent.len(), 2);
    assert!(sent[1].contains("Fix this."));
    assert_eq!(sent[1].matches("ReferenceError: missing at script").count(), 1);
    assert_eq!(sent[1].matches("Error: broken").count(), 1);
    assert!(sent[1].contains(r#"["Flow","ReferenceError"#));
    assert!(sent[1].contains(r#"[".stampede/artifacts/plot","Error: broken"]"#));
    assert!(!sent[1].contains("invalid card"));

    control(&mut socket, report.clone()).await;
    control(&mut socket, artifact_report.clone()).await;
    control(&mut socket, json!({ "type": "chat.send", "chatId": chat, "text": "Again." })).await;
    done(&mut socket, &chat).await;
    assert_eq!(prompts().last().unwrap(), "Again.");

    server.restart().await;
    let mut socket = connect(server.port).await;
    control(&mut socket, json!({ "type": "hello", "deviceId": "first" })).await;
    next_control(&mut socket, "hello").await;
    control(&mut socket, json!({ "type": "chat.attach", "chatId": chat })).await;
    let restored = next_control(&mut socket, "chat.items").await;
    assert_eq!(restored["items"][card["index"].as_u64().unwrap() as usize], card["item"]);
    control(&mut socket, report).await;
    control(&mut socket, artifact_report.clone()).await;
    control(&mut socket, json!({ "type": "chat.send", "chatId": chat, "text": "After restart." })).await;
    done(&mut socket, &chat).await;
    assert_eq!(prompts().last().unwrap(), "After restart.");
    assert_eq!(prompts().len(), 4);

    control(&mut socket, json!({ "type": "chat.send", "chatId": chat, "text": "/clear" })).await;
    done(&mut socket, &chat).await;
    control(&mut socket, json!({ "type": "chat.send", "chatId": chat, "text": "Render again." })).await;
    let next_card = timeout(Duration::from_secs(10), async {
        loop {
            let message = next_control(&mut socket, "chat.item").await;
            if message["item"]["kind"] == "html" { break message; }
        }
    }).await.unwrap();
    assert_eq!(next_card["index"], card["index"]);
    assert_eq!(next_card["item"]["title"], "Flow again");
    done(&mut socket, &chat).await;
    control(&mut socket, json!({ "type": "chat.render.error", "chatId": chat, "index": next_card["index"], "message": "ReferenceError: missingAgain" })).await;
    control(&mut socket, artifact_report.clone()).await;
    control(&mut socket, json!({ "type": "ping" })).await;
    next_control(&mut socket, "pong").await;
    fs::write(&page, "<script>throw Error('still broken')</script>").unwrap();
    fs::File::options().write(true).open(&page).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1000)).unwrap();
    control(&mut socket, json!({ "type": "chat.render.error", "chatId": chat, "artifact": ".stampede/artifacts/plot", "message": "Error: still broken" })).await;
    let online = server.root.path().join("home/.stampede/artifacts/online/index.html");
    fs::create_dir_all(online.parent().unwrap()).unwrap();
    fs::write(&online, "<script>throw Error('fetched text')</script>").unwrap();
    let origin = format!("http://127.0.0.1:{}", server.port);
    let allowed = reqwest::Client::new().put(format!("{origin}/api/artifacts/internet")).header("origin", &origin).header("content-type", "application/json")
        .body(json!({ "projectId": project, "path": ".stampede/artifacts/online", "allowed": true }).to_string()).send().await.unwrap();
    assert_eq!(allowed.status(), 204);
    control(&mut socket, json!({ "type": "chat.render.error", "chatId": chat, "artifact": ".stampede/artifacts/online", "message": "Error: fetched text" })).await;
    control(&mut socket, json!({ "type": "chat.send", "chatId": chat, "text": "Fix again." })).await;
    done(&mut socket, &chat).await;
    let last = prompts().pop().unwrap();
    assert!(last.contains(r#"["Flow again","ReferenceError: missingAgain"]"#));
    assert!(last.contains(r#"[".stampede/artifacts/plot","Error: still broken"]"#) && !last.contains(r#""Error: broken""#), "{last}");
    assert!(!last.contains("fetched text"), "{last}");
    close_chat(&mut socket, server.root.path(), &chat).await;
}

async fn done(socket: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>, chat: &str) {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let message = crate::common::next_control(socket, "chat.status").await;
            if message["chatId"] == chat && message["status"] == "done" { break; }
        }
    }).await.unwrap();
}
