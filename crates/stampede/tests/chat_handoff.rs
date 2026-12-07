use crate::common;

use std::{fs, time::Duration};

use common::{Server, close_chat, control, next, next_control};
use serde_json::{Value, json};
use tokio::{net::TcpStream, time::{sleep, timeout}};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

const SUMMARY: &str = "Continue implementing authentication.\n\nKeep local-first behavior. Login is unfinished; next inspect src/auth.ts. Verification: no tests run.";

#[tokio::test]
async fn claude_hands_off_to_codex_without_sending_the_draft() {
    handoff("claude-code", "codex", "Authentication only").await;
}

#[tokio::test]
async fn codex_hands_off_to_claude_without_sending_the_draft() {
    handoff("codex", "claude-code", "Authentication only").await;
}

#[tokio::test]
async fn a_chat_can_hand_off_to_the_same_rig_without_a_focus() {
    handoff("claude-code", "claude-code", "").await;
}

async fn handoff(agent: &str, target: &str, focus: &str) {
    let midturn = agent == target;
    let fixture = midturn.then(|| midturn_fixture(false));
    let (server, mut socket, source) = match &fixture {
        Some(fixture) => launch_fixture(agent, target, fixture.path().to_str().unwrap()).await,
        None => launch(agent, target).await,
    };
    control(&mut socket, json!({ "type": "chat.handoff", "chatId": source["id"], "rig": "source", "focus": focus })).await;
    assert!(next_control(&mut socket, "chat.handoff.error").await["error"].as_str().unwrap().contains("Send a message"));
    if midturn { start_discussion(&mut socket, &source).await; }
    else { discuss(&mut socket, &source).await; }
    let before = items(&mut socket, &source).await;

    let rig = if agent == target { "source" } else { "target" };
    control(&mut socket, json!({ "type": "chat.handoff", "chatId": source["id"], "rig": rig, "focus": focus })).await;
    gate(&server, &mut socket).await;
    control(&mut socket, json!({ "type": "chat.handoff", "chatId": source["id"], "rig": rig })).await;
    assert!(next_control(&mut socket, "chat.handoff.error").await["error"].as_str().unwrap().contains("already in progress"));
    fs::remove_file(server.root.path().join("home/handoff")).unwrap();
    let created = created(&mut socket).await;
    assert_eq!(items(&mut socket, &source).await, before);
    assert_eq!(record(&server, &source)["status"], if midturn { "working" } else { "done" });
    assert!(record(&server, &source)["sideQuestions"].as_array().is_none_or(Vec::is_empty));
    let chat = &created["chat"];
    assert_ne!(chat["id"], source["id"]);
    assert_eq!(chat["rig"], rig);
    assert_eq!(chat["agent"], target);
    assert_eq!(chat["handoffFrom"], source["id"]);
    assert_eq!(chat["cwd"], source["cwd"]);
    assert_eq!(chat["projectId"], source["projectId"]);
    assert_eq!(chat["draft"], SUMMARY);
    assert_eq!(chat["status"], "done");
    assert_eq!(record(&server, chat)["draft"], SUMMARY);
    assert_eq!(record(&server, chat)["handoffFrom"], source["id"]);
    control(&mut socket, json!({ "type": "chat.attach", "chatId": chat["id"] })).await;
    assert_eq!(next_control(&mut socket, "chat.items").await["items"], json!([]));

    let log = if agent == "codex" { "home/.codex/fake-daemon/received.jsonl" } else { "home/source-received.jsonl" };
    let received = fs::read_to_string(server.root.path().join(log)).unwrap();
    let received: Vec<Value> = received.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let prompt = if agent == "claude-code" {
        assert_eq!(received.iter().filter(|message| message["type"] == "user").count(), 1);
        let side = received.iter().find(|message| message["request"]["subtype"] == "side_question").unwrap();
        assert_eq!(side["request"]["history"], json!([]));
        side["request"]["question"].as_str().unwrap()
    } else {
        let fork = received.iter().find(|message| message["method"] == "thread/fork").unwrap();
        assert_eq!(fork["params"]["ephemeral"], true);
        assert_eq!(fork["params"]["threadId"], record(&server, &source)["agentSession"]);
        let side = received.iter().find(|message| message["method"] == "turn/start" && message["params"]["threadId"] == "ephemeral-handoff").unwrap();
        assert_eq!(received.iter().filter(|message| message["method"] == "turn/start" && message["params"]["threadId"] == fork["params"]["threadId"]).count(), 1);
        side["params"]["input"][0]["text"].as_str().unwrap()
    };
    assert!(prompt.contains("Write a self-contained handoff"));
    if focus.is_empty() { assert!(!prompt.contains("Focus:")); }
    else { assert!(prompt.ends_with(&format!("Focus: {focus}"))); }
    if midturn { fs::remove_file(server.root.path().join("home/main")).unwrap(); }
    let target_id = chat["id"].as_str().unwrap();
    control(&mut socket, json!({ "type": "chat.close", "chatId": target_id })).await;
    close_chat(&mut socket, server.root.path(), source["id"].as_str().unwrap()).await;
}

#[tokio::test]
async fn cancelling_a_handoff_leaves_the_source_turn_running() {
    let fixture = midturn_fixture(true);
    let (server, mut socket, source) = launch_fixture("claude-code", "codex", fixture.path().to_str().unwrap()).await;
    start_discussion(&mut socket, &source).await;
    let before = items(&mut socket, &source).await;
    control(&mut socket, json!({ "type": "chat.sideQuestion", "chatId": source["id"], "question": "What was discussed?" })).await;
    timeout(Duration::from_secs(10), async {
        while !server.root.path().join("home/card").exists() { sleep(Duration::from_millis(20)).await; }
    }).await.unwrap();
    fs::remove_file(server.root.path().join("home/card")).unwrap();
    control(&mut socket, json!({ "type": "chat.handoff", "chatId": source["id"], "rig": "target" })).await;
    gate(&server, &mut socket).await;
    control(&mut socket, json!({ "type": "chat.handoff.cancel", "chatId": source["id"] })).await;
    fs::remove_file(server.root.path().join("home/handoff")).unwrap();
    let thread = timeout(Duration::from_secs(10), async {
        loop {
            let message = next(&mut socket).await;
            assert_ne!(message["type"], "chat.handoff.error", "a cancelled Handoff reports nothing");
            if message["type"] == "chat.sideQuestions" && message["thread"][0]["state"].as_str().is_some_and(|state| state != "asking") { break message["thread"].clone(); }
        }
    }).await.unwrap();
    assert_eq!(thread, json!([{ "question": "What was discussed?", "state": "answered", "answer": "Authentication.", "copy": false }]));
    timeout(Duration::from_secs(10), async {
        while !server.root.path().join("home/main").exists() { sleep(Duration::from_millis(20)).await; }
    }).await.unwrap();
    assert_eq!(record(&server, &source)["status"], "working");
    assert_eq!(items(&mut socket, &source).await, before);
    let received = fs::read_to_string(server.root.path().join("home/source-received.jsonl")).unwrap();
    let received: Vec<Value> = received.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let side = received.iter().find(|message| message["request"]["question"].as_str().is_some_and(|question| question.starts_with("Write a self-contained handoff"))).unwrap();
    assert!(received.iter().any(|message| message["type"] == "control_cancel_request" && message["request_id"] == side["request_id"]));
    assert!(!received.iter().any(|message| message["request"]["subtype"] == "interrupt"));
    control(&mut socket, json!({ "type": "hello", "deviceId": "test" })).await;
    assert_eq!(next_control(&mut socket, "hello").await["chats"].as_array().unwrap().len(), 1);
    fs::remove_file(server.root.path().join("home/main")).unwrap();
    close_chat(&mut socket, server.root.path(), source["id"].as_str().unwrap()).await;
}

#[tokio::test]
async fn a_dormant_antigravity_chat_hands_off_from_a_snapshot() {
    let (server, mut socket, live) = launch_fixture("antigravity", "claude-code", "simple-turn").await;
    discuss(&mut socket, &live).await;
    let before = items(&mut socket, &live).await;
    let saved = record(&server, &live);
    let key = json!({ "agent": "antigravity", "store": saved["sessionStore"], "sessionId": saved["agentSession"] });
    close_chat(&mut socket, server.root.path(), live["id"].as_str().unwrap()).await;
    control(&mut socket, json!({ "type": "chat.open", "projectId": live["projectId"], "key": key })).await;
    let source = next_control(&mut socket, "chat.created").await["chat"].clone();
    assert_eq!(source["dormant"], true);
    assert_eq!(items(&mut socket, &source).await, before);
    let log = server.root.path().join("agy/received.jsonl");
    let before_calls = fs::read_to_string(&log).unwrap();
    control(&mut socket, json!({ "type": "chat.handoff", "chatId": source["id"], "rig": "target" })).await;
    let target = created(&mut socket).await["chat"].clone();
    assert_eq!(target["draft"], "Drafted by Antigravity");
    assert_eq!(target["handoffFrom"], source["id"]);
    assert_eq!(record(&server, &source)["dormant"], true);
    assert_eq!(items(&mut socket, &source).await, before);
    let calls = fs::read_to_string(log).unwrap();
    let prompts = |log: &str| log.lines().filter(|line| {
        let message: Value = serde_json::from_str(line).unwrap();
        matches!(message["method"].as_str(), Some("session/prompt" | "session/new" | "session/resume"))
    }).count();
    assert_eq!(prompts(&calls), prompts(&before_calls));
    control(&mut socket, json!({ "type": "chat.close", "chatId": target["id"] })).await;
    close_chat(&mut socket, server.root.path(), source["id"].as_str().unwrap()).await;
}

fn midturn_fixture(cancel: bool) -> tempfile::NamedTempFile {
    let mut entries = fixture_entries();
    let result = entries.remove(entries.iter().position(|entry| entry["stdout"]["type"] == "result").unwrap());
    if cancel {
        let handoff = entries.iter().position(|entry| entry["stdin"]["request"]["subtype"] == "side_question").unwrap();
        entries.splice(handoff..handoff, [
            json!({ "stdin": { "type": "control_request", "request_id": "card", "request": { "subtype": "side_question" } } }),
            json!({ "gate": "card" }),
        ]);
        entries.pop();
        entries.push(json!({ "stdin": { "type": "control_cancel_request", "request_id": "cancel" } }));
        entries.push(json!({ "stdout": { "type": "control_response", "response": { "subtype": "success", "request_id": "card", "response": { "response": "Authentication.", "synthetic": false } } } }));
    }
    entries.push(json!({ "gate": "main" }));
    entries.push(result);
    let file = tempfile::NamedTempFile::new().unwrap();
    fs::write(file.path(), entries.iter().map(|entry| format!("{entry}\n")).collect::<String>()).unwrap();
    file
}

fn fixture_entries() -> Vec<Value> {
    let recorded = format!("{}/tests/fixtures/chats/claude-code/handoff-side.synthetic.jsonl", env!("CARGO_MANIFEST_DIR"));
    fs::read_to_string(recorded).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

#[tokio::test]
async fn an_unknown_target_rig_leaves_the_source_chat_untouched() {
    let (server, mut socket, source) = launch("codex", "claude-code").await;
    discuss(&mut socket, &source).await;
    control(&mut socket, json!({ "type": "chat.handoff", "chatId": source["id"], "rig": "missing" })).await;
    assert!(next_control(&mut socket, "chat.handoff.error").await["error"].as_str().unwrap().contains("no longer configured"));
    assert_eq!(record(&server, &source)["status"], "done");
    close_chat(&mut socket, server.root.path(), source["id"].as_str().unwrap()).await;
}

#[tokio::test]
async fn a_usage_limit_discards_the_partial_handoff() {
    let directory = tempfile::tempdir().unwrap();
    let mut entries = fixture_entries();
    let answer = entries.last_mut().unwrap();
    answer["stdout"]["response"] = json!({ "subtype": "error", "request_id": "handoff", "error": "rate_limit" });
    let fixture = directory.path().join("limited.jsonl");
    fs::write(&fixture, entries.iter().map(|entry| format!("{entry}\n")).collect::<String>()).unwrap();
    let (server, mut socket, source) = launch_fixture("claude-code", "codex", fixture.to_str().unwrap()).await;
    discuss(&mut socket, &source).await;
    control(&mut socket, json!({ "type": "chat.handoff", "chatId": source["id"], "rig": "target" })).await;
    gate(&server, &mut socket).await;
    fs::remove_file(server.root.path().join("home/handoff")).unwrap();
    assert!(next_control(&mut socket, "chat.handoff.error").await["error"].as_str().unwrap().contains("rate_limit"));
    control(&mut socket, json!({ "type": "hello", "deviceId": "test" })).await;
    assert_eq!(next_control(&mut socket, "hello").await["chats"].as_array().unwrap().len(), 1);
    close_chat(&mut socket, server.root.path(), source["id"].as_str().unwrap()).await;
}

async fn launch(agent: &str, target: &str) -> (Server, Socket, Value) {
    let fixture = format!("{}/tests/fixtures/chats/{agent}/handoff-side.synthetic.jsonl", env!("CARGO_MANIFEST_DIR"));
    launch_fixture(agent, target, &fixture).await
}

async fn launch_fixture(agent: &str, target: &str, fixture: &str) -> (Server, Socket, Value) {
    let config = format!(r#"
[[rig]]
name = "source"
agent = "{agent}"
env = {{ STAMPEDE_FAKE_FIXTURE = '{fixture}', STAMPEDE_FAKE_GATES = ".", STAMPEDE_FAKE_RECEIVED = "source-received.jsonl" }}

[[rig]]
name = "target"
agent = "{target}"
env = {{ STAMPEDE_FAKE_FIXTURE = "simple-turn" }}
"#);
    let server = Server::with_config("chat-handoff", &config).await;
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "test" })).await;
    next_control(&mut socket, "hello").await;
    control(&mut socket, json!({ "type": "project.open", "path": "~" })).await;
    let project = next_control(&mut socket, "project.opened").await["projectId"].clone();
    control(&mut socket, json!({ "type": "chat.create", "projectId": project, "rig": "source" })).await;
    let source = next_control(&mut socket, "chat.created").await["chat"].clone();
    control(&mut socket, json!({ "type": "chat.attach", "chatId": source["id"] })).await;
    next_control(&mut socket, "chat.items").await;
    (server, socket, source)
}

async fn discuss(socket: &mut Socket, chat: &Value) {
    control(socket, json!({ "type": "chat.send", "chatId": chat["id"], "text": "Discuss authentication." })).await;
    loop {
        let message = timeout(Duration::from_secs(10), next_control(socket, "chat.status")).await.unwrap();
        if message["chatId"] == chat["id"] && message["status"] == "done" { break; }
    }
}

async fn start_discussion(socket: &mut Socket, source: &Value) {
    control(socket, json!({ "type": "chat.send", "chatId": source["id"], "text": "Discuss authentication." })).await;
    timeout(Duration::from_secs(10), async {
        loop {
            let message = next_control(socket, "chat.item").await;
            if message["chatId"] == source["id"] && message["item"]["text"] == "Authentication discussed." && message["item"]["streaming"] == false { break; }
        }
    }).await.unwrap();
}

async fn items(socket: &mut Socket, chat: &Value) -> Value {
    control(socket, json!({ "type": "chat.attach", "chatId": chat["id"] })).await;
    next_control(socket, "chat.items").await["items"].clone()
}

async fn created(socket: &mut Socket) -> Value {
    timeout(Duration::from_secs(15), async {
        loop {
            let message = next(socket).await;
            assert_ne!(message["type"], "chat.handoff.error", "{message}");
            if message["type"] == "chat.created" { break message; }
        }
    }).await.unwrap()
}

async fn gate(server: &Server, socket: &mut Socket) {
    timeout(Duration::from_secs(10), async {
        while !server.root.path().join("home/handoff").exists() {
            tokio::select! {
                _ = sleep(Duration::from_millis(20)) => {},
                message = next(socket) => assert_ne!(message["type"], "chat.handoff.error", "{message}"),
            }
        }
    }).await.unwrap();
}

fn record(server: &Server, chat: &Value) -> Value {
    serde_json::from_slice(&fs::read(server.root.path().join(format!("data/chats/{}.json", chat["id"].as_str().unwrap()))).unwrap()).unwrap()
}
