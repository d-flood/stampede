use crate::common;

use std::{fs, time::Duration};

use common::{Server, chat_turn, close_chat, control, next_control};
use serde_json::{Value, json};
use tokio::{
    net::TcpStream,
    time::{sleep, timeout},
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

const CONFIG: &str = r#"
[[rig]]
name = "claude"
agent = "claude-code"
command = "claude"
env = { STAMPEDE_FAKE_FIXTURE = "rig-fields" }
model = "sonnet"
effort = "low"
mode = "plan"

[[rig]]
name = "codex"
agent = "codex"
command = "codex"
env = { STAMPEDE_FAKE_FIXTURE = "rig-fields" }
model = "gpt-6-luna"
effort = "low"
mode = "read-only"
"#;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[tokio::test]
async fn a_claude_rig_without_a_mode_launches_in_auto_mode() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = directory.path().join("auto.synthetic.jsonl");
    let recorded = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/chats/claude-code/rig-fields.recorded.jsonl");
    fs::write(&fixture, fs::read_to_string(recorded).unwrap().replace("\"plan\"", "\"auto\"")).unwrap();
    let config = CONFIG.replace("mode = \"plan\"\n", "").replace("\"rig-fields\"", &format!("{:?}", fixture));
    let (server, mut socket, project_id) = open_with_config(&config).await;
    let chat = create(&mut socket, &project_id, "claude").await;
    assert_eq!(chat["settings"], json!({ "model": "sonnet", "effort": "low", "mode": "auto" }));

    let chat_id = chat["id"].as_str().unwrap();
    let (_, items) = chat_turn(&mut socket, chat_id, &chat["status"], "Reply with the single word: ready").await;
    assert_eq!(items.last().unwrap()["text"], "ready");
    let record: Value = serde_json::from_slice(&fs::read(server.root.path().join(format!("data/chats/{chat_id}.json"))).unwrap()).unwrap();
    assert_eq!(record["settings"]["mode"], "auto");
    close_chat(&mut socket, server.root.path(), chat_id).await;
}

#[tokio::test]
async fn a_codex_chat_starts_its_thread_with_its_rig_settings() {
    let config = CONFIG.replace("mode = \"read-only\"\n", "disabled_tools = ['render_media']\nspeed = \"priority\"\nmode = \"read-only\"\n");
    let (server, mut socket, project_id) = open_with_config(&config).await;
    let home = server.root.path().join("home/.codex");
    fs::create_dir_all(&home).unwrap();
    fs::write(home.join("config.toml"), "developer_instructions = 'Keep this instruction.'").unwrap();
    let chat = create(&mut socket, &project_id, "codex").await;
    assert_eq!(chat["settings"], json!({ "model": "gpt-6-luna", "effort": "low", "speed": "priority", "mode": "read-only" }));
    wait_ready(&mut socket, &chat["id"]).await;

    close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await;
    let log = fs::read_to_string(server.root.path().join("home/.codex/fake-daemon/received.jsonl")).unwrap();
    let received: Vec<Value> = log.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let mut methods: Vec<_> = received.iter().map(|message| message["method"].as_str().unwrap()).collect();
    assert_eq!(methods.len(), 7);
    methods[4..6].sort_unstable();
    assert_eq!(methods, ["initialize", "initialized", "config/read", "thread/start", "model/list", "skills/list", "thread/unsubscribe"]);
    let instructions = received[3]["params"]["developerInstructions"].as_str().unwrap();
    assert!(instructions.starts_with("Keep this instruction.\n\n"));
    assert!(instructions.contains(".stampede/artifacts/<name>/index.html") && instructions.contains("render_html"));
    assert!(instructions.contains("ChatGPT visualize") && !instructions.contains("stampede.store"));
    assert!(!instructions.contains("render_media"));
    assert!(instructions.contains("Do not create an Artifact just to") && instructions.contains("reusable production files"));
    assert_eq!(
        common::without_storage(&received[3]["params"]),
        json!({
            "developerInstructions": instructions,
            "cwd": stampede::paths::canonicalize(server.root.path().join("home")).unwrap(),
            "model": "gpt-6-luna",
            "serviceTier": "priority",
            "config": {
                "model_reasoning_effort": "low",
                "tools.update_plan": { "enabled": true },
                "tools.experimental_request_user_input": { "enabled": false },
                "mcp_servers.stampede_chat": {
                    "command": env!("CARGO_BIN_EXE_stampede"),
                    "args": ["chat-tools", "--data-dir", server.root.path().join("data"), "--chat-id", chat["id"]],
                    "tool_timeout_sec": 86400,
                },
            },
            "approvalPolicy": "on-request",
            "approvalsReviewer": "user",
            "sandbox": "read-only",
        })
    );
}

#[tokio::test]
async fn a_claude_chat_starts_with_its_rig_settings() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = directory.path().join("speed.synthetic.jsonl");
    let recorded = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/chats/claude-code/rig-fields.recorded.jsonl")).unwrap();
    let recorded = recorded
        .replace(r#""--permission-mode", "plan"]"#, r#""--permission-mode", "plan", "--settings", "{\"fastMode\":true,\"ultracode\":true}"]"#)
        .replace(r#""fast_mode_state": "off", "fast_mode_disabled_reason": "sdk_opt_in_required""#, r#""fast_mode_state": "on""#)
        .replace(r#""ultracode": false, "ultracodeRequested": false"#, r#""ultracode": true, "ultracodeRequested": true"#);
    fs::write(&fixture, recorded).unwrap();
    let config = CONFIG
        .replacen("mode = \"plan\"\n", "speed = \"fast\"\nultracode = \"on\"\nmode = \"plan\"\n", 1)
        .replace("\"rig-fields\"", &format!("{:?}", fixture));
    let (server, mut socket, project_id) = open_with_config(&config).await;
    let chat = create(&mut socket, &project_id, "claude").await;
    let settings = json!({ "model": "sonnet", "effort": "low", "speed": "fast", "ultracode": "on", "mode": "plan" });
    assert_eq!(chat["settings"], settings);

    let chat_id = chat["id"].as_str().unwrap();
    let prompt = "Reply with the single word: ready";
    let (statuses, items) = chat_turn(&mut socket, chat_id, &chat["status"], prompt).await;
    assert_eq!(statuses, ["done", "working", "done"]);
    assert_eq!(
        items,
        [
            json!({ "kind": "user", "text": prompt, "images": 0 }),
            json!({ "kind": "text", "text": "ready", "streaming": false, "phase": "final" }),
        ]
    );
    let record: Value = serde_json::from_slice(&fs::read(server.root.path().join(format!("data/chats/{chat_id}.json"))).unwrap()).unwrap();
    assert_eq!(record["settings"], settings);
    close_chat(&mut socket, server.root.path(), chat_id).await;
}

#[tokio::test]
async fn a_codex_chat_stops_while_its_daemon_has_yet_to_list_skills() {
    let config = CONFIG.replace("agent = \"codex\"\ncommand = \"codex\"\nenv = { ", "agent = \"codex\"\ncommand = \"codex\"\nenv = { STAMPEDE_FAKE_SILENT = \"skills/list\", ");
    let (server, mut socket, project_id) = open_with_config(&config).await;
    let chat = create(&mut socket, &project_id, "codex").await;
    control(&mut socket, json!({ "type": "chat.send", "chatId": chat["id"], "text": "Hello" })).await;
    wait_ready(&mut socket, &chat["id"]).await;
    control(&mut socket, json!({ "type": "chat.shell", "chatId": chat["id"], "command": "true" })).await;
    control(&mut socket, json!({ "type": "chat.interrupt", "chatId": chat["id"] })).await;
    timeout(Duration::from_secs(3), async { while next_control(&mut socket, "chat.status").await["status"] != "done" {} }).await.expect("the Chat never stopped");
    close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await;
    let log = fs::read_to_string(server.root.path().join("home/.codex/fake-daemon/received.jsonl")).unwrap();
    assert!(!log.contains("turn/start") && !log.contains("thread/shellCommand"), "{log}");
}

#[tokio::test]
async fn a_command_tries_a_codex_chat_that_could_not_start_again() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = directory.path().join("startup.synthetic.jsonl");
    let startup = include_str!("fixtures/chats/codex/rig-fields.recorded.jsonl").lines().take(4).collect::<Vec<_>>().join("\n");
    let fail = |reason: &str| {
        let error = json!({ "stdout": { "id": 1, "error": { "code": -32000, "message": reason } } });
        fs::write(&fixture, format!("{startup}\n{error}\n")).unwrap();
    };
    fail("initial startup failed");
    let config = CONFIG.replace("\"rig-fields\"", &format!("{:?}", fixture));
    let (server, mut socket, project_id) = open_with_config(&config).await;
    control(&mut socket, json!({ "type": "chat.create", "projectId": project_id, "rig": "codex" })).await;
    let chat = next_control(&mut socket, "chat.created").await["chat"].clone();
    for (index, reason) in ["initial startup failed", "retry failed"].iter().enumerate() {
        if index == 1 {
            fail(reason);
            control(&mut socket, json!({ "type": "chat.shell", "chatId": chat["id"], "command": "codex login status" })).await;
        }
        timeout(Duration::from_secs(20), async {
            loop {
                control(&mut socket, json!({ "type": "chat.attach", "chatId": chat["id"] })).await;
                let snapshot = next_control(&mut socket, "chat.items").await;
                if let Some(item) = snapshot["items"].get(index) {
                    assert_eq!(item["notice"], "error", "{item}");
                    assert!(item["text"].as_str().unwrap().contains(reason), "{item}");
                    break;
                }
                sleep(Duration::from_millis(50)).await;
            }
        }).await.unwrap_or_else(|_| panic!("the Chat never reported {reason}"));
    }
    close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await;
}

async fn open_with_config(config: &str) -> (Server, Socket, Value) {

    let server = Server::with_env("rig-fields", config, Vec::new()).await;
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
    next_control(&mut socket, "hello").await;
    control(&mut socket, json!({ "type": "project.open", "path": "~" })).await;
    let project_id = next_control(&mut socket, "project.opened").await["projectId"].clone();
    (server, socket, project_id)
}

async fn create(socket: &mut Socket, project_id: &Value, rig: &str) -> Value {
    control(socket, json!({ "type": "chat.create", "projectId": project_id, "rig": rig })).await;
    let created = timeout(Duration::from_secs(10), next_control(socket, "chat.created"));
    let chat = created.await.unwrap_or_else(|_| panic!("{rig}: the chat was never created"))["chat"].clone();
    control(socket, json!({ "type": "chat.attach", "chatId": chat["id"] })).await;
    assert_eq!(next_control(socket, "chat.items").await["items"], json!([]));
    chat
}

async fn wait_ready(socket: &mut Socket, chat_id: &Value) {
    timeout(Duration::from_secs(10), async {
        loop {
            let message = next_control(socket, "chat.capabilities").await;
            if message["chatId"] == *chat_id && !message["capabilities"]["models"].as_array().unwrap().is_empty() {
                break;
            }
        }
    })
    .await
    .expect("the Codex chat never reported its models");
}
