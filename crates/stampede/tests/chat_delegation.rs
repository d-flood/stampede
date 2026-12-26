use crate::common;

use std::{env, fs, path::Path, process::Stdio, time::Duration};

use common::{Server, close_chat, control, expand, next, next_control};
use serde_json::{Value, json};
use tokio::{io::AsyncWriteExt, net::TcpStream, process::Command, time::{sleep, timeout}};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
const TASK: &str = "Review reviewed.txt without editing. Report incorrect values and the needed fix.";
const FINDING: &str = "reviewed.txt contains an incorrect value. Replace it with corrected value.";

#[tokio::test]
async fn claude_delegates_a_review_to_codex_then_fixes_the_finding() {
    review("claude-code", "codex", FINDING).await;
}

#[tokio::test]
async fn codex_delegates_a_review_to_claude_then_fixes_the_finding() {
    review("codex", "claude-code", FINDING).await;
}

#[tokio::test]
async fn a_subagent_outlives_the_calling_turn_and_wakes_main_with_its_report() {
    let (server, mut socket, source, _fixtures) = launch("claude-code", "codex", Some("relay")).await;
    control(&mut socket, json!({ "type": "chat.send", "chatId": source["id"], "text": "Review this with the other rig." })).await;
    gate(&server, "review").await;
    let id = timeout(Duration::from_secs(10), async {
        let mut child = None;
        let mut finished = false;
        loop {
            let message = next(&mut socket).await;
            let item = &message["item"];
            if item["text"] == "Authentication discussed." { finished = true; }
            if item["kind"] == "subagent" { child = Some(item["id"].clone()); }
            if finished && let Some(id) = &child { break id.clone(); }
        }
    }).await.unwrap();
    let query = json!({ "subagent": id });
    timeout(Duration::from_secs(10), async {
        loop {
            let progress = call(&server, &source, "read_subagent", query.clone()).await;
            assert_eq!(progress["structuredContent"]["status"], "working", "{progress}");
            if progress["structuredContent"]["messages"][0] == "Preparing context." { break; }
            sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();
    fs::remove_file(server.root.path().join("home/review")).unwrap();
    timeout(Duration::from_secs(10), async {
        loop {
            let message = next(&mut socket).await;
            if message["type"] == "chat.status" && message["chatId"] == source["id"] && message["status"] == "done" { break; }
        }
    }).await.unwrap();
    let received = fs::read_to_string(server.root.path().join("home/source-received.jsonl")).unwrap();
    assert_eq!(received.matches(FINDING).count(), 1, "{received}");
    let result = call(&server, &source, "read_subagent", query).await;
    assert_eq!(result["structuredContent"]["report"], FINDING);
    control(&mut socket, json!({ "type": "chat.attach", "chatId": source["id"] })).await;
    let attached = next_control(&mut socket, "chat.items").await;
    let items = attached["items"].as_array().unwrap();
    assert_eq!(items.iter().filter(|item| item["kind"] == "user").count(), 1, "{attached}");
    assert!(items.iter().any(|item| item["notice"] == "delegation"), "{attached}");
    assert_eq!(items.last().unwrap()["text"], "Review complete; fixed the issue.");
    close_chat(&mut socket, server.root.path(), source["id"].as_str().unwrap()).await;
}

#[tokio::test]
async fn oversized_delegation_reports_stay_complete_after_restart() {
    let finding = format!("{FINDING}\n{}", "界".repeat(5000));
    review("claude-code", "codex", &finding).await;
    review("codex", "claude-code", &finding).await;
}

async fn review(agent: &str, target: &str, finding: &str) {
    let (mut server, mut socket, source, fixtures) = launch(agent, target, Some("delegate")).await;
    if finding != FINDING {
        fixture(&fixtures.path().join("target.jsonl"), target, None, true, finding);
    }
    fs::write(server.root.path().join("home/reviewed.txt"), "incorrect value\n").unwrap();
    control(&mut socket, json!({ "type": "chat.send", "chatId": source["id"], "text": "Review this with the other rig and fix any issues found." })).await;
    gate(&server, "review").await;
    let live = timeout(Duration::from_secs(10), async {
        loop {
            let message = next(&mut socket).await;
            if message["type"] == "chat.item" && message["item"]["kind"] == "subagent" { break message["item"].clone(); }
        }
    }).await.unwrap();
    assert_eq!(live["name"], "target");
    assert_eq!(live["origin"], "stampede");
    assert_eq!(live["agent"], target);
    assert_eq!(live["status"], "working");
    assert_eq!(live["prompt"], TASK);
    assert_eq!(fs::read_to_string(server.root.path().join("home/reviewed.txt")).unwrap(), "incorrect value\n");
    control(&mut socket, json!({ "type": "hello", "deviceId": "test" })).await;
    assert_eq!(next_control(&mut socket, "hello").await["chats"].as_array().unwrap().len(), 1);
    let record = server.root.path().join(format!("data/chats/{}.json", live["id"].as_str().unwrap()));
    let child = timeout(Duration::from_secs(10), async {
        loop {
            let child: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
            if child["agentSession"].is_string() { break child; }
            sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("delegated Chat has no Session");
    assert_eq!(child["agent"], target);
    assert_eq!(child["cwd"], source["cwd"]);
    assert_eq!(child["owner"], source["owner"]);
    assert_eq!(child["parent"], source["id"]);
    if target == "claude-code" {
        let home = server.root.path().join("home");
        let slug: String = home.to_str().unwrap().chars().map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' }).collect();
        let directory = home.join(".claude/projects").join(slug);
        fs::create_dir_all(&directory).unwrap();
        let session = child["agentSession"].as_str().unwrap();
        let child_file = directory.join(format!("{session}.jsonl"));
        if !child_file.exists() {
            fs::write(&child_file, format!("{}\n", json!({ "cwd": home, "customTitle": "Child conversation" }))).unwrap();
        }
        let visible = "past-visible";
        fs::write(directory.join(format!("{visible}.jsonl")), format!("{}\n", json!({ "cwd": home, "customTitle": "Past conversation" }))).unwrap();
        control(&mut socket, json!({ "type": "sessions.list", "projectId": source["owner"]["project"] })).await;
        let rows = timeout(Duration::from_secs(15), async {
            loop {
                let listed = next_control(&mut socket, "sessions.listed").await;
                if listed["sessions"].as_array().unwrap().iter().any(|row| row["key"]["sessionId"] == visible) { break listed; }
            }
        }).await.unwrap();
        assert!(rows["sessions"].as_array().unwrap().iter().all(|row| row["key"]["sessionId"] != session), "{rows}");
        let index = rusqlite::Connection::open(server.root.path().join("data/sessions/index.sqlite")).unwrap();
        let count: i64 = index.query_row("SELECT count(*) FROM sessions WHERE session_id = ?", [session], |row| row.get(0)).unwrap();
        assert_eq!(count, 1, "child Session must actually have been indexed");
    }

    let catalog = catalog(&server, &child).await;
    let names: Vec<_> = catalog["tools"].as_array().unwrap().iter().map(|tool| tool["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["ask_questions", "stage_command", "read_terminal", "search_project", "render_html", "render_media", "pr_review"]);
    for name in ["list_rigs", "delegate_to_rig", "read_subagent", "wait_for_subagent"] {
        assert_eq!(call(&server, &child, name, json!({ "rig": "source", "task": TASK })).await["isError"], true);
    }
    if target == "codex" {
        let received = fs::read_to_string(server.root.path().join("home/.codex/fake-daemon/received.jsonl")).unwrap();
        let started = received.lines().map(|line| serde_json::from_str::<Value>(line).unwrap()).find(|message| message["method"] == "thread/start").unwrap();
        assert_eq!(started["params"]["model"], "gpt-6-luna");
        assert_eq!(started["params"]["config"]["model_reasoning_effort"], "low");
        assert_eq!(started["params"]["sandbox"], "read-only");
    }
    fs::remove_file(server.root.path().join("home/review")).unwrap();
    let mut received = Vec::new();
    let finished = timeout(Duration::from_secs(15), async {
        loop {
            let message = next(&mut socket).await;
            received.push(message.clone());
            if message["type"] == "chat.status" && message["chatId"] == source["id"] && message["status"] == "done" { break; }
        }
    }).await;
    assert!(finished.is_ok(), "messages: {received:?}; result: {:?}", fs::read_to_string(server.root.path().join("home/delegation-result.json")));
    let result: Value = serde_json::from_slice(&fs::read(server.root.path().join("home/delegation-result.json")).unwrap()).unwrap();
    assert_eq!(result["isError"], false);
    let reply = &result["structuredContent"];
    for field in ["task", "model", "started_at", "totals"] { assert!(reply.get(field).is_none(), "{reply}"); }
    if finding.len() > 8 * 1024 {
        assert_eq!(reply["truncated"], true);
        let excerpt = reply["report"].as_str().unwrap();
        assert!(excerpt.len() <= 8 * 1024);
        assert!(finding.starts_with(excerpt));
        assert_eq!(fs::read_to_string(reply["report_path"].as_str().unwrap()).unwrap(), finding);
    } else { assert_eq!(reply["report"], finding); }
    assert_eq!(fs::read_to_string(server.root.path().join("home/reviewed.txt")).unwrap(), "corrected value\n");
    control(&mut socket, json!({ "type": "chat.attach", "chatId": source["id"] })).await;
    let attached = next_control(&mut socket, "chat.items").await;
    let delegated: Vec<_> = attached["items"].as_array().unwrap().iter().filter(|item| item["kind"] == "subagent").collect();
    assert_eq!(delegated.len(), 1);
    assert_eq!(delegated[0]["status"], "done");
    assert_eq!(delegated[0]["origin"], "stampede");
    assert_eq!(delegated[0]["agent"], target);
    assert_eq!(delegated[0]["outcome"], "completed");
    assert_eq!(delegated[0]["report"], finding);
    assert_eq!(delegated[0]["elided"], true);
    let index = attached["items"].as_array().unwrap().iter().position(|item| item["kind"] == "subagent").unwrap();
    let expanded = expand(&mut socket, source["id"].as_str().unwrap(), index).await;
    assert!(expanded["items"].as_array().unwrap().iter().any(|item| item["kind"] == "text" && item["text"] == finding));
    let id = live["id"].as_str().unwrap();
    timeout(Duration::from_secs(10), async {
        while server.root.path().join(format!("data/chats/{id}.json")).exists() { sleep(Duration::from_millis(20)).await; }
    }).await.unwrap();
    if agent == "codex" {
        let path = fixtures.path().join("source.jsonl");
        let mut entries: Vec<Value> = fs::read_to_string(&path).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        let mut resumed = entries.iter().find(|entry| entry["stdout"]["result"]["thread"].is_object()).unwrap()["stdout"].clone();
        let mut items: Vec<_> = entries.iter().filter(|entry| entry["stdout"]["method"] == "item/completed").map(|entry| entry["stdout"]["params"]["item"].clone()).collect();
        items.insert(items.len() - 1, json!({ "type": "mcpToolCall", "id": "rig-review", "server": "stampede_chat", "tool": "delegate_to_rig",
            "arguments": { "rig": "target", "task": TASK }, "status": "completed",
            "result": { "structuredContent": { "id": id, "rig": "target", "status": "working" } } }));
        resumed["id"] = json!(91);
        resumed["result"]["thread"]["turns"] = json!([{ "id": "handoff-turn-0", "status": "completed", "items": items }]);
        entries.extend([
            json!({ "stdin": { "method": "thread/resume", "id": 91 } }), json!({ "stdout": resumed }),
            json!({ "stdin": { "method": "thread/unsubscribe", "id": 92 } }), json!({ "stdout": { "id": 92, "result": {} } }),
        ]);
        fs::write(path, entries.iter().map(|entry| format!("{entry}\n")).collect::<String>()).unwrap();
    }
    let config = server.root.path().join("config.toml");
    fs::write(&config, fs::read_to_string(&config).unwrap().replace(r#"name = "target""#, r#"name = "renamed""#)).unwrap();
    server.restart().await;
    let (mut restored, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut restored, json!({ "type": "hello", "deviceId": "test" })).await;
    next_control(&mut restored, "hello").await;
    control(&mut restored, json!({ "type": "chat.attach", "chatId": source["id"] })).await;
    let replayed = timeout(Duration::from_secs(10), next_control(&mut restored, "chat.items")).await.unwrap();
    let delegated = replayed["items"].as_array().unwrap().iter().find(|item| item["kind"] == "subagent").unwrap();
    assert_eq!(delegated["prompt"], TASK);
    assert_eq!(delegated["report"], finding);
    assert_eq!(delegated["outcome"], "completed");
    assert!(delegated["model"].is_string());
    assert_eq!((&delegated["name"], &delegated["agent"]), (&json!("target"), &json!(target)));
    socket = restored;
    close_chat(&mut socket, server.root.path(), source["id"].as_str().unwrap()).await;
}

async fn catalog(server: &Server, chat: &Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_stampede"))
        .arg("chat-tools").arg("--data-dir").arg(server.root.path().join("data"))
        .arg("--chat-id").arg(chat["id"].as_str().unwrap())
        .stdin(Stdio::piped()).stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"{\"id\":1,\"method\":\"tools/list\"}\n").await.unwrap();
    let output = timeout(Duration::from_secs(10), child.wait_with_output()).await.unwrap().unwrap();
    assert!(output.status.success());
    serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].clone()
}

#[tokio::test]
async fn starter_rigs_are_editable_discoverable_and_delegatable_and_survive_restart() {
    let mut server = Server::with_env("starter-rigs", "", vec![("STAMPEDE_FAKE_FIXTURE", "simple-turn".into())]).await;
    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{}/api/rigs", server.port);
    let rigs: Value = serde_json::from_slice(&client.get(&url).send().await.unwrap().bytes().await.unwrap()).unwrap();
    assert_eq!(rigs[0]["name"], "Claude Code");
    assert_eq!(rigs[1]["name"], "Codex");
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "test" })).await;
    next_control(&mut socket, "hello").await;
    control(&mut socket, json!({ "type": "project.open", "path": "~" })).await;
    let project = next_control(&mut socket, "project.opened").await["projectId"].clone();
    control(&mut socket, json!({ "type": "chat.create", "projectId": project, "rig": "Claude Code" })).await;
    let source = next_control(&mut socket, "chat.created").await["chat"].clone();
    let response = client.put(&url).header("Content-Type", "application/json")
        .body(json!({ "original": "Codex", "name": "Reviewer", "agent": "codex", "mode": "approve-for-me" }).to_string())
        .send().await.unwrap();
    assert_eq!(response.status(), 200, "{}", response.text().await.unwrap());
    let listed = call(&server, &source, "list_rigs", json!({})).await;
    let listed: Value = serde_json::from_str(listed["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(listed[1]["name"], "Reviewer");
    let result = call(&server, &source, "delegate_to_rig", json!({
        "rig": "Reviewer", "task": "Greet the reader in one short sentence with one word in **bold**. Use no names and no tools.",
    })).await;
    assert_eq!(result["isError"], false);
    let result = wait(&server, &source, &result).await;
    assert_eq!(result["structuredContent"]["outcome"], "completed");
    assert_eq!(result["structuredContent"]["rig"], "Reviewer");
    close_chat(&mut socket, server.root.path(), source["id"].as_str().unwrap()).await;
    let saved = fs::read_to_string(server.root.path().join("config.toml")).unwrap();
    server.restart().await;
    assert_eq!(fs::read_to_string(server.root.path().join("config.toml")).unwrap(), saved);
    let rigs: Value = serde_json::from_slice(&client.get(&url).send().await.unwrap().bytes().await.unwrap()).unwrap();
    assert_eq!(rigs.as_array().unwrap().len(), 2);
    assert_eq!(rigs[1]["name"], "Reviewer");
}

#[tokio::test]
async fn saved_rig_names_are_discoverable_and_can_be_used_for_delegation_after_renaming() {
    let (server, mut socket, source, _fixtures) = launch("claude-code", "codex", None).await;
    let client = reqwest::Client::new();
    for (original, name, agent, model, effort, mode) in [
        (Some("source"), "Writer", "claude-code", "opus", "high", "auto"),
        (Some("target"), "Careful Reviewer", "codex", "gpt-6-luna", "low", "read-only"),
        (None, "Quick Reviewer", "codex", "gpt-6-luna", "low", "read-only"),
        (None, "Gemini", "antigravity", "gemini-3.8-flash", "low", "full-access"),
    ] {
        let response = client.put(format!("http://127.0.0.1:{}/api/rigs", server.port))
            .header("Content-Type", "application/json")
            .body(json!({ "original": original, "name": name, "agent": agent, "model": model, "effort": effort, "mode": mode }).to_string())
            .send().await.unwrap();
        assert_eq!(response.status(), 200, "{}", response.text().await.unwrap());
    }
    let record: Value = serde_json::from_slice(&fs::read(server.root.path().join(format!("data/chats/{}.json", source["id"].as_str().unwrap()))).unwrap()).unwrap();
    assert_eq!(record["rig"], "Writer");
    let rigs = call(&server, &source, "list_rigs", json!({})).await;
    let rigs: Value = serde_json::from_str(rigs["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(rigs[0]["name"], "Writer");
    assert_eq!(rigs[1]["name"], "Careful Reviewer");
    assert_eq!(rigs[2]["name"], "Quick Reviewer");
    let launch = call(&server, &source, "delegate_to_rig", json!({ "rig": "Careful Reviewer", "task": TASK })).await;
    gate(&server, "review").await;
    fs::remove_file(server.root.path().join("home/review")).unwrap();
    let result = wait(&server, &source, &launch).await;
    assert_eq!(result["isError"], false);
    assert_eq!(result["structuredContent"]["outcome"], "completed");
    assert_eq!(result["structuredContent"]["report"], FINDING);
    let gemini = call(&server, &source, "delegate_to_rig", json!({ "rig": "Gemini", "task": TASK })).await;
    let gemini = wait(&server, &source, &gemini).await;
    assert_eq!(gemini["structuredContent"]["outcome"], "completed", "{gemini}");
    assert_eq!(gemini["structuredContent"]["report"], "Welcome—**glad** you’re here.");
    close_chat(&mut socket, server.root.path(), source["id"].as_str().unwrap()).await;
}

#[tokio::test]
async fn delegation_discovers_rigs_and_rejects_invalid_tasks_without_starting_children() {
    let (server, mut socket, source, _fixtures) = launch("claude-code", "codex", None).await;
    let client = reqwest::Client::new();
    for (name, agent, disabled) in [("Antigravity", "antigravity", json!([])), ("Limited", "claude-code", json!(["render_html", "delegate_to_rig"]))] {
        let response = client.put(format!("http://127.0.0.1:{}/api/rigs", server.port)).header("Content-Type", "application/json")
            .body(json!({ "name": name, "agent": agent, "mode": "default", "disabled_tools": disabled }).to_string()).send().await.unwrap();
        assert_eq!(response.status(), 200, "{}", response.text().await.unwrap());
    }
    let rigs = call(&server, &source, "list_rigs", json!({})).await;
    let rigs: Value = serde_json::from_str(rigs["content"][0]["text"].as_str().unwrap()).unwrap();
    let names: Vec<_> = rigs.as_array().unwrap().iter().map(|rig| rig["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["source", "target", "Antigravity", "Limited"]);
    assert_eq!(rigs[1]["agent"], "codex");
    assert!(rigs.as_array().unwrap().iter().all(|rig| rig.get("env").is_none()));
    let (malformed, unknown) = ("Provide a nonempty task", "0123456789abcdef");
    for (arguments, reason) in [
        (json!({ "rig": "missing", "task": TASK }), "no longer configured"),
        (json!({ "rig": "target", "task": " " }), malformed),
        (json!({ "rig": "target", "task": TASK, "extra": true }), malformed),
        (json!({ "rig": "target", "task": "x".repeat(65537) }), malformed),
        (json!({ "rig": "target", "task": TASK, "model": "gpt-6-luna", "effort": "ultra" }), "gpt-6-luna supports effort low, medium, high, xhigh, max."),
        (json!({ "rig": "target", "task": TASK, "model": "sol" }), "\"sol\" matches gpt-6.1-sol, gpt-6-sol, gpt-5.6-sol. Name one."),
        (json!({ "subagent": unknown, "task": TASK, "rig": "target" }), malformed),
        (json!({ "subagent": unknown, "task": TASK, "effort": "high" }), malformed),
        (json!({ "subagent": unknown, "task": TASK }), "No subagent of this chat has that id"),
    ] {
        let result = call(&server, &source, "delegate_to_rig", arguments).await;
        let refused = if result["isError"] == true { result } else { wait(&server, &source, &result).await };
        assert_eq!(refused["isError"], true);
        let message = refused["structuredContent"]["report"].as_str().unwrap_or_else(|| refused["content"][0]["text"].as_str().unwrap());
        assert!(message.contains(reason), "{refused}");
    }
    timeout(Duration::from_secs(10), async {
        while fs::read_dir(server.root.path().join("data/chats")).unwrap().filter(|entry| entry.as_ref().unwrap().path().extension().is_some_and(|extension| extension == "json")).count() != 1 {
            sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();
    control(&mut socket, json!({ "type": "chat.create", "projectId": source["owner"]["project"], "rig": "Limited" })).await;
    let limited = next_control(&mut socket, "chat.created").await["chat"].clone();
    let catalog = catalog(&server, &limited).await;
    let names: Vec<_> = catalog["tools"].as_array().unwrap().iter().map(|tool| tool["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["ask_questions", "stage_command", "read_terminal", "search_project", "project_automation", "linked_chats", "assistant_integrations", "render_media", "pr_review"]);
    let refused = call(&server, &limited, "render_html", json!({ "title": "Flow", "html": "<svg></svg>" })).await;
    assert_eq!((&refused["isError"], &refused["content"][0]["text"]), (&json!(true), &json!("This tool is turned off for this Rig.")));
    control(&mut socket, json!({ "type": "chat.close", "chatId": limited["id"] })).await;
    close_chat(&mut socket, server.root.path(), source["id"].as_str().unwrap()).await;
}

#[tokio::test]
async fn a_returned_subagent_continues_its_session_with_the_overrides_it_ran_with() {
    const FOLLOW_UP: &str = "Now check the corrected value.";
    const SECOND: &str = "The corrected value is right.";
    let (server, mut socket, source, fixtures) = launch("claude-code", "codex", None).await;
    let path = fixtures.path().join("target.jsonl");
    fixture(&path, "codex", None, false, FINDING);
    let mut entries: Vec<Value> = fs::read_to_string(&path).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let mut resumed = entries.iter().find(|entry| entry["stdout"]["result"]["thread"].is_object()).unwrap()["stdout"].clone();
    let thread = resumed["result"]["thread"]["id"].clone();
    let items: Vec<_> = entries.iter().filter(|entry| entry["stdout"]["method"] == "item/completed").map(|entry| entry["stdout"]["params"]["item"].clone()).collect();
    resumed["id"] = json!(91);
    resumed["result"]["thread"]["turns"] = json!([{ "id": "handoff-turn-0", "status": "completed", "items": items }]);
    let turn = json!({ "id": "follow-up-turn", "status": "inProgress", "items": [] });
    let item = |method: &str, item: Value| json!({ "stdout": { "method": method, "params": { "threadId": thread, "turnId": "follow-up-turn", "item": item } } });
    entries.extend([
        json!({ "stdin": { "method": "thread/resume", "id": 91 } }), json!({ "stdout": resumed }),
        json!({ "stdin": { "method": "turn/start", "id": 92 } }), json!({ "stdout": { "id": 92, "result": { "turn": turn } } }),
        json!({ "stdout": { "method": "turn/started", "params": { "threadId": thread, "turn": turn } } }),
        item("item/started", json!({ "type": "userMessage", "id": "user-1", "content": [{ "type": "text", "text": FOLLOW_UP }] })),
        item("item/completed", json!({ "type": "agentMessage", "id": "answer-1", "phase": "final_answer", "text": SECOND })),
        json!({ "stdout": { "method": "turn/completed", "params": { "threadId": thread, "turn": { "id": "follow-up-turn", "status": "completed", "items": [] } } } }),
        json!({ "stdin": { "method": "thread/unsubscribe", "id": 93 } }), json!({ "stdout": { "id": 93, "result": {} } }),
    ]);
    fs::write(&path, entries.iter().map(|entry| format!("{entry}\n")).collect::<String>()).unwrap();

    let first = call(&server, &source, "delegate_to_rig", json!({ "rig": "target", "task": TASK, "model": "terra", "effort": "xhigh" })).await;
    let first = wait(&server, &source, &first).await;
    assert_eq!((&first["isError"], &first["structuredContent"]["report"]), (&json!(false), &json!(FINDING)), "{first}");
    let conversation = first["structuredContent"]["id"].as_str().unwrap();
    let record = server.root.path().join(format!("data/chats/{conversation}.json"));
    let closed = || timeout(Duration::from_secs(10), async { while record.exists() { sleep(Duration::from_millis(20)).await; } });
    closed().await.expect("the delegated Chat stayed open after its first call");

    control(&mut socket, json!({ "type": "chat.create", "projectId": source["owner"]["project"], "rig": "source" })).await;
    let stranger = next_control(&mut socket, "chat.created").await["chat"].clone();
    for name in ["read_subagent", "wait_for_subagent"] {
        assert_eq!(call(&server, &stranger, name, json!({ "subagent": conversation })).await["isError"], true);
    }
    let refused = call(&server, &stranger, "delegate_to_rig", json!({ "subagent": conversation, "task": FOLLOW_UP })).await;
    assert_eq!(refused["isError"], true);
    assert!(refused["content"][0]["text"].as_str().unwrap().contains("No subagent of this chat has that id"), "{refused}");

    let second = call(&server, &source, "delegate_to_rig", json!({ "subagent": conversation, "task": FOLLOW_UP })).await;
    let second = wait(&server, &source, &second).await;
    let reply = &second["structuredContent"];
    assert_eq!((&second["isError"], &reply["report"], &reply["rig"]), (&json!(false), &json!(SECOND), &json!("target")), "{second}");
    let follow_up = reply["id"].as_str().unwrap();
    assert_ne!(follow_up, conversation);
    closed().await.expect("the delegated Chat stayed open after its follow-up");

    let received = fs::read_to_string(server.root.path().join("home/.codex/fake-daemon/received.jsonl")).unwrap();
    let received: Vec<Value> = received.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let sent = |method: &str| received.iter().filter(|message| message["method"] == method && message.get("catalogue").is_none()).collect::<Vec<_>>();
    assert_eq!(sent("thread/start").len(), 1);
    assert_eq!(sent("thread/resume").iter().map(|message| &message["params"]["threadId"]).collect::<Vec<_>>(), [&thread]);
    let turns = sent("turn/start");
    assert_eq!(turns.len(), 2);
    for turn in turns {
        assert_eq!((&turn["params"]["model"], &turn["params"]["effort"]), (&json!("gpt-5.6-terra"), &json!("xhigh")), "{turn}");
    }

    control(&mut socket, json!({ "type": "chat.attach", "chatId": source["id"] })).await;
    let attached = next_control(&mut socket, "chat.items").await;
    let rows: Vec<_> = attached["items"].as_array().unwrap().iter().enumerate().filter(|(_, item)| item["kind"] == "subagent").collect();
    assert_eq!(rows.len(), 2, "{attached}");
    for ((_, row), (id, prompt, report)) in rows.iter().zip([(conversation, TASK, FINDING), (follow_up, FOLLOW_UP, SECOND)]) {
        assert_eq!((&row["id"], &row["conversation"], &row["prompt"], &row["report"]), (&json!(id), &json!(conversation), &json!(prompt), &json!(report)), "{row}");
        assert_eq!((&row["model"], &row["effort"]), (&json!("gpt-5.6-terra"), &json!("xhigh")), "{row}");
    }
    let continued = expand(&mut socket, source["id"].as_str().unwrap(), rows[1].0).await;
    let shown = continued["items"].as_array().unwrap();
    assert!(!shown.is_empty() && shown.iter().all(|item| item["kind"] != "user" && item["text"] != FINDING), "{continued}");
    control(&mut socket, json!({ "type": "chat.close", "chatId": stranger["id"] })).await;
    close_chat(&mut socket, server.root.path(), source["id"].as_str().unwrap()).await;
}

#[tokio::test]
async fn a_delegated_approval_is_answered_from_the_calling_chat() {
    let (server, mut socket, source, fixtures) = launch("codex", "claude-code", None).await;
    let path = fixtures.path().join("target.jsonl");
    let mut entries: Vec<Value> = fs::read_to_string(&path).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let at = entries.iter().position(|entry| entry.get("gate").is_some()).unwrap();
    entries.splice(at + 1..at + 1, [
        json!({ "stdout": { "type": "control_request", "request_id": "review-approval", "request": {
            "subtype": "can_use_tool", "tool_name": "Bash", "input": { "command": "cat reviewed.txt" }, "tool_use_id": "read-reviewed",
        } } }),
        json!({ "stdin": { "type": "control_response", "response": { "request_id": "review-approval" } } }),
    ]);
    fs::write(&path, entries.iter().map(|entry| format!("{entry}\n")).collect::<String>()).unwrap();
    let launch = call(&server, &source, "delegate_to_rig", json!({ "rig": "target", "task": TASK })).await;
    gate(&server, "review").await;
    fs::remove_file(server.root.path().join("home/review")).unwrap();
    let asked = timeout(Duration::from_secs(10), next_control(&mut socket, "chat.request")).await.unwrap();
    assert_eq!(asked["chatId"], source["id"]);
    assert_eq!(asked["request"]["kind"], "command");
    let child = asked["request"]["subagent"].as_str().unwrap();
    assert_eq!(child, launch["structuredContent"]["id"]);
    let progress = call(&server, &source, "read_subagent", json!({ "subagent": child })).await;
    assert_eq!(progress["structuredContent"]["status"], "waiting", "{progress}");
    assert!(asked["request"]["id"].as_str().unwrap().starts_with(&format!("{child}/")));
    control(&mut socket, json!({ "type": "chat.answer", "chatId": source["id"], "requestId": asked["request"]["id"], "answer": { "allow": true } })).await;
    let result = wait(&server, &source, &launch).await;
    assert_eq!(result["isError"], false);
    let received = fs::read_to_string(server.root.path().join("home/target-received.jsonl")).unwrap();
    let answer = received.lines().map(|line| serde_json::from_str::<Value>(line).unwrap()).find(|message| message["type"] == "control_response" && message["response"]["request_id"] == "review-approval").unwrap();
    assert_eq!(answer["response"]["response"]["behavior"], "allow");
    let resolved = timeout(Duration::from_secs(10), next_control(&mut socket, "chat.resolved")).await.unwrap();
    assert_eq!(resolved["requestId"], asked["request"]["id"]);
    control(&mut socket, json!({ "type": "chat.attach", "chatId": source["id"] })).await;
    next_control(&mut socket, "chat.items").await;
    loop {
        let message = next(&mut socket).await;
        assert_ne!(message["type"], "chat.request", "{message}");
        if message["type"] == "chat.capabilities" { break; }
    }
    close_chat(&mut socket, server.root.path(), source["id"].as_str().unwrap()).await;
}

#[tokio::test]
async fn a_failed_review_returns_an_error_and_keeps_its_partial_report() {
    let (server, mut socket, source, fixtures) = launch("codex", "claude-code", None).await;
    let path = fixtures.path().join("target.jsonl");
    let mut entries: Vec<Value> = fs::read_to_string(&path).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let result = entries.iter_mut().find(|entry| entry["stdout"]["type"] == "result").unwrap();
    result["stdout"]["subtype"] = json!("error_max_turns");
    result["stdout"]["is_error"] = json!(true);
    result["stdout"]["errors"] = json!(["Review turn limit reached."]);
    fs::write(&path, entries.iter().map(|entry| format!("{entry}\n")).collect::<String>()).unwrap();
    let launch = call(&server, &source, "delegate_to_rig", json!({ "rig": "target", "task": TASK })).await;
    gate(&server, "review").await;
    fs::remove_file(server.root.path().join("home/review")).unwrap();
    let result = wait(&server, &source, &launch).await;
    assert_eq!(result["isError"], true);
    assert_eq!(result["structuredContent"]["outcome"], "failed");
    assert!(result["structuredContent"]["report"].as_str().unwrap().contains(FINDING));
    close_chat(&mut socket, server.root.path(), source["id"].as_str().unwrap()).await;
}

#[tokio::test]
async fn stopping_the_caller_stops_a_delegated_review() {
    let (server, mut socket, source, _fixtures) = launch("claude-code", "codex", None).await;
    let launch = call(&server, &source, "delegate_to_rig", json!({ "rig": "target", "task": TASK })).await;
    gate(&server, "review").await;
    control(&mut socket, json!({ "type": "chat.close", "chatId": source["id"] })).await;
    let report = server.root.path().join(format!("data/delegations/{}.json", launch["structuredContent"]["id"].as_str().unwrap()));
    timeout(Duration::from_secs(15), async { while !report.exists() { sleep(Duration::from_millis(20)).await; } }).await.unwrap();
    let result: Value = serde_json::from_slice(&fs::read(report).unwrap()).unwrap();
    assert_eq!(result["outcome"], "stopped");
    fs::remove_file(server.root.path().join("home/review")).unwrap();
}

#[tokio::test]
async fn opencode_delegates_to_opencode_whose_child_cannot_delegate_again() {
    let config = "[[rig]]\nname = 'source'\nagent = 'opencode'\nenv = { STAMPEDE_FAKE_FIXTURE = 'delegate' }\n\
        [[rig]]\nname = 'target'\nagent = 'opencode'\nenv = { STAMPEDE_FAKE_FIXTURE = 'delegated' }\n";
    let server = Server::with_config("chat-delegation-opencode", config).await;
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "test" })).await;
    next_control(&mut socket, "hello").await;
    control(&mut socket, json!({ "type": "project.open", "path": "~" })).await;
    let project = next_control(&mut socket, "project.opened").await["projectId"].clone();
    control(&mut socket, json!({ "type": "chat.create", "projectId": project, "rig": "source" })).await;
    let source = next_control(&mut socket, "chat.created").await["chat"].clone();
    control(&mut socket, json!({ "type": "chat.attach", "chatId": source["id"] })).await;
    let mut items = next_control(&mut socket, "chat.items").await["items"].as_array().unwrap().clone();
    control(&mut socket, json!({ "type": "chat.send", "chatId": source["id"], "text": "Review this with the other rig." })).await;
    let mut statuses = Vec::new();
    timeout(Duration::from_secs(20), async {
        while !statuses.contains(&json!("working")) || statuses.last() != Some(&json!("done")) {
            let message = next(&mut socket).await;
            if message["chatId"] != source["id"] { continue; }
            match message["type"].as_str() {
                Some("chat.status") => statuses.push(message["status"].clone()),
                Some("chat.item" | "chat.append") => common::apply(&mut items, &message),
                _ => {}
            }
        }
    }).await.unwrap_or_else(|_| panic!("the delegating turn never ended: {statuses:?} {items:?}"));
    let result: Value = serde_json::from_slice(&fs::read(server.root.path().join("home/delegation-result.json")).unwrap()).unwrap();
    assert_eq!((&result["isError"], &result["structuredContent"]["outcome"], &result["structuredContent"]["report"]), (&json!(false), &json!("completed"), &json!(FINDING)));
    let delegated = items.iter().find(|item| item["kind"] == "subagent").unwrap_or_else(|| panic!("no Subagent in {items:?}"));
    assert_eq!((&delegated["origin"], &delegated["agent"], &delegated["name"]), (&json!("stampede"), &json!("opencode"), &json!("target")));
    assert_eq!((&delegated["status"], &delegated["outcome"], &delegated["report"]), (&json!("done"), &json!("completed"), &json!(FINDING)));
    assert_eq!(items.last().unwrap(), &json!({ "kind": "text", "text": "Review complete; fixed the issue.", "streaming": false, "phase": "final" }));

    let lines = |name: &str| -> Vec<Value> {
        fs::read_to_string(server.root.path().join("opencode").join(name)).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect()
    };
    let calls = lines("calls.jsonl");
    let delegated_session = &calls.iter().find(|call| call["name"] == "list_rigs").expect("the delegated Chat never called list_rigs")["session"];
    let refused: Vec<_> = calls.iter().filter(|call| call["session"] == *delegated_session).collect();
    assert_eq!(refused.iter().map(|call| call["name"].as_str().unwrap()).collect::<Vec<_>>(), ["list_rigs", "delegate_to_rig"]);
    for call in &refused {
        assert_eq!(call["result"]["isError"], true);
        assert_eq!(call["result"]["content"][0]["text"], "Delegation tools are unavailable in delegated chats. Return your result to the calling agent.");
    }
    let child = lines("received.jsonl").into_iter().find(|call| call["method"] == "POST" && call["path"] == "/api/session" && call["pid"] == refused[0]["pid"]).unwrap();
    let denied: Vec<_> = child["body"]["permissions"].as_array().unwrap().iter().filter(|rule| rule["effect"] == "deny").map(|rule| rule["action"].as_str().unwrap()).collect();
    assert_eq!(denied, ["question", "stampede_chat_list_rigs", "stampede_chat_delegate_to_rig", "stampede_chat_read_subagent", "stampede_chat_wait_for_subagent", "stampede_chat_run_compute", "stampede_chat_project_automation", "stampede_chat_home_projects", "stampede_chat_linked_chats", "stampede_chat_home_memory", "stampede_chat_assistant_integrations", "stampede_chat_use_integration", "stampede_chat_epic"]);
    close_chat(&mut socket, server.root.path(), source["id"].as_str().unwrap()).await;
}

async fn launch(agent: &str, target: &str, delegation: Option<&str>) -> (Server, Socket, Value, tempfile::TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("source.jsonl");
    let child = directory.path().join("target.jsonl");
    fixture(&source, agent, delegation, false, "Review complete; fixed the issue.");
    fixture(&child, target, None, true, FINDING);
    let (model, mode) = if target == "codex" { ("gpt-6-luna", "read-only") } else { ("sonnet", "default") };
    if target == "claude-code" {
        let mut entries = fs::read_to_string(&child).unwrap();
        entries.push_str(&format!("{}\n", json!({ "args": ["--model", model, "--effort", "low", "--permission-mode", mode] })));
        fs::write(&child, entries).unwrap();
    }
    let config = format!(r#"
[[rig]]
name = "source"
agent = "{agent}"
env = {{ STAMPEDE_FAKE_FIXTURE = '{}', STAMPEDE_FAKE_RECEIVED = "source-received.jsonl" }}
[[rig]]
name = "target"
agent = "{target}"
model = "{model}"
effort = "low"
mode = "{mode}"
env = {{ STAMPEDE_FAKE_FIXTURE = '{}', STAMPEDE_FAKE_GATES = ".", STAMPEDE_FAKE_RECEIVED = "target-received.jsonl" }}
"#, source.display(), child.display());
    let server = Server::with_config("chat-delegation", &config).await;
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "test" })).await;
    next_control(&mut socket, "hello").await;
    control(&mut socket, json!({ "type": "project.open", "path": "~" })).await;
    let project = next_control(&mut socket, "project.opened").await["projectId"].clone();
    control(&mut socket, json!({ "type": "chat.create", "projectId": project, "rig": "source" })).await;
    let source = next_control(&mut socket, "chat.created").await["chat"].clone();
    control(&mut socket, json!({ "type": "chat.attach", "chatId": source["id"] })).await;
    next_control(&mut socket, "chat.items").await;
    (server, socket, source, directory)
}

fn fixture(path: &Path, agent: &str, delegation: Option<&str>, gated: bool, answer: &str) {
    let recorded = format!("{}/tests/fixtures/chats/{agent}/handoff.synthetic.jsonl", env!("CARGO_MANIFEST_DIR"));
    let entries: Vec<Value> = fs::read_to_string(recorded).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let arguments = json!({ "rig": "target", "task": TASK });
    let mut output;
    if agent == "claude-code" {
        output = entries[..4].to_vec();
        if gated { output.push(json!({ "gate": "review" })); }
        if let Some(action) = delegation {
            output.push(json!({ "stdout": { "type": "assistant", "message": { "id": "delegate-message", "content": [{ "type": "tool_use", "id": "rig-review", "name": "mcp__stampede_chat__delegate_to_rig", "input": arguments }] } } }));
            output.push(json!({ (action): arguments }));
            if action == "relay" {
                output.extend_from_slice(&entries[4..11]);
                output.push(json!({ "stdin": { "type": "user" } }));
            }
        }
        for event in [
            json!({ "type": "message_start", "message": { "id": "final", "content": [] } }),
            json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": "" } }),
            json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": answer } }),
            json!({ "type": "content_block_stop", "index": 0 }),
            json!({ "type": "message_stop" }),
        ] { output.push(json!({ "stdout": { "type": "stream_event", "event": event } })); }
        output.push(json!({ "stdout": { "type": "assistant", "message": { "id": "final", "content": [{ "type": "text", "text": answer }] } } }));
        output.push(json!({ "stdout": { "type": "result", "subtype": "success" } }));
    } else {
        output = entries[..12].to_vec();
        let thread = entries[8]["stdout"]["params"]["threadId"].clone();
        let turn = entries[8]["stdout"]["params"]["turn"]["id"].clone();
        if gated { output.push(json!({ "gate": "review" })); }
        if let Some(action) = delegation {
            output.push(json!({ "stdout": { "method": "item/started", "params": { "threadId": thread, "turnId": turn, "item": {
                "type": "mcpToolCall", "id": "rig-review", "server": "stampede_chat", "tool": "delegate_to_rig", "arguments": arguments, "status": "inProgress",
            } } } }));
            output.push(json!({ (action): arguments, "thread": thread, "turn": turn }));
        }
        output.push(json!({ "stdout": { "method": "item/completed", "params": { "threadId": thread, "turnId": turn, "item": { "type": "agentMessage", "id": "final", "phase": "final_answer", "text": answer } } } }));
        output.push(json!({ "stdout": { "method": "turn/completed", "params": { "threadId": thread, "turn": { "id": turn, "status": "completed", "items": [] } } } }));
        output.push(json!({ "stdin": { "method": "thread/unsubscribe", "id": 90 } }));
        output.push(json!({ "stdout": { "id": 90, "result": {} } }));
    }
    fs::write(path, output.iter().map(|entry| format!("{entry}\n")).collect::<String>()).unwrap();
}

async fn wait(server: &Server, source: &Value, launch: &Value) -> Value {
    assert_eq!(launch["structuredContent"]["status"], "working", "{launch}");
    call(server, source, "wait_for_subagent", json!({ "subagent": launch["structuredContent"]["id"] })).await
}

async fn gate(server: &Server, name: &str) {
    timeout(Duration::from_secs(10), async {
        while !server.root.path().join("home").join(name).exists() { sleep(Duration::from_millis(20)).await; }
    }).await.unwrap();
}

async fn call(server: &Server, source: &Value, name: &str, arguments: Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_stampede"))
        .arg("chat-tools").arg("--data-dir").arg(server.root.path().join("data"))
        .arg("--chat-id").arg(source["id"].as_str().unwrap())
        .stdin(Stdio::piped()).stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
    child.stdin.take().unwrap().write_all(format!("{}\n", json!({ "id": 1, "method": "tools/call", "params": { "name": name, "arguments": arguments } })).as_bytes()).await.unwrap();
    let output = timeout(Duration::from_secs(10), child.wait_with_output()).await.unwrap().unwrap();
    assert!(output.status.success());
    serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].clone()
}
