use crate::common;

use std::{ffi::OsString, fs, path::Path, time::Duration};

use common::{Cli, Server, apply, close_chat, control, next, next_control};
use serde_json::{Value, json};
use tokio::{
    net::TcpStream,
    time::{Instant, sleep, timeout},
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

const PNG: &str = "iVBORw0KGgo=";

fn rig(name: &str, extra: &str) -> String {
    format!("[[rig]]\nname = '{name}'\nagent = 'opencode'\n{extra}")
}

pub(super) async fn start(config: &str, env: Vec<(&'static str, OsString)>) -> (Server, Socket, Value) {
    let server = Server::with_env("opencode", config, env).await;
    let mut socket = device(server.port).await;
    control(&mut socket, json!({ "type": "project.open", "path": "~" })).await;
    let project = next_control(&mut socket, "project.opened").await["projectId"].clone();
    (server, socket, project)
}

async fn device(port: u16) -> Socket {
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{port}/ws")).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
    next_control(&mut socket, "hello").await;
    socket
}

/// Creates a Chat on `rig` and attaches to it, returning it with its items so far.
pub(super) async fn open(socket: &mut Socket, project: &Value, rig: &str) -> (Value, Vec<Value>) {
    control(socket, json!({ "type": "chat.create", "projectId": project, "rig": rig })).await;
    let chat = timeout(Duration::from_secs(20), next_control(socket, "chat.created")).await.expect("the Chat was not created")["chat"].clone();
    assert_eq!(chat["agent"], "opencode");
    control(socket, json!({ "type": "chat.attach", "chatId": chat["id"] })).await;
    let items = loop {
        let attached = next_control(socket, "chat.items").await;
        if attached["chatId"] == chat["id"] { break attached["items"].as_array().unwrap().clone(); }
    };
    (chat, items)
}

/// Sends `text` to the Chat and gathers its statuses and items until it has worked and is done again.
async fn turn(socket: &mut Socket, id: &str, items: &mut Vec<Value>, text: &str, images: Value) {
    control(socket, json!({ "type": "chat.send", "chatId": id, "text": text, "images": images })).await;
    let mut statuses = Vec::new();
    timeout(Duration::from_secs(20), async {
        while !statuses.contains(&json!("working")) || statuses.last() != Some(&json!("done")) {
            let message = next(socket).await;
            if message["chatId"] != id { continue; }
            match message["type"].as_str() {
                Some("chat.status") => statuses.push(message["status"].clone()),
                Some("chat.item" | "chat.append") => apply(items, &message),
                _ => {}
            }
        }
    }).await.unwrap_or_else(|_| panic!("the turn never ended: {statuses:?} {items:?}"));
}

fn lines(path: &Path) -> Vec<Value> {
    fs::read_to_string(path).unwrap_or_default().split_inclusive('\n').filter(|line| line.ends_with('\n'))
        .map(|line| serde_json::from_str(line).unwrap_or_else(|error| panic!("{}: {error}: {line:?}", path.display()))).collect()
}

fn received(server: &Server) -> Vec<Value> {
    lines(&server.root.path().join("opencode/received.jsonl"))
}

fn daemons(server: &Server) -> Vec<Value> {
    lines(&server.root.path().join("opencode/daemons.jsonl"))
}

/// The pools' persisted daemon records.
fn records(server: &Server) -> Vec<Value> {
    let Ok(entries) = fs::read_dir(server.root.path().join("data/opencode")) else { return Vec::new() };
    entries.filter_map(|entry| {
        let path = entry.unwrap().path();
        (path.extension().is_some_and(|extension| extension == "json")).then(|| serde_json::from_slice(&fs::read(path).unwrap()).unwrap())
    }).collect()
}

fn session(server: &Server, chat: &Value) -> String {
    let record: Value = serde_json::from_slice(&fs::read(server.root.path().join(format!("data/chats/{}.json", chat["id"].as_str().unwrap()))).unwrap()).unwrap();
    record["agentSession"].as_str().unwrap().to_owned()
}

/// The requests a Session's daemon received at `path` under the Session.
fn calls(server: &Server, session: &str, path: &str) -> Vec<Value> {
    let path = format!("/api/session/{session}{path}");
    received(server).into_iter().filter(|call| call["path"] == path).collect()
}

async fn options(server: &Server, rig: &str) -> reqwest::Response {
    reqwest::get(format!("http://127.0.0.1:{}/api/rigs/options?agent=opencode&rig={rig}", server.port)).await.unwrap()
}

async fn eventually<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(value) = check() { return value; }
        assert!(Instant::now() < deadline, "{what} never happened");
        sleep(Duration::from_millis(50)).await;
    }
}

async fn info(record: &Value, authorized: bool) -> reqwest::Response {
    let client = reqwest::Client::new();
    let request = client.get(format!("{}/api/info", record["url"].as_str().unwrap()));
    let request = if authorized { request.basic_auth("opencode", record["password"].as_str()) } else { request };
    request.send().await.unwrap()
}

#[tokio::test]
async fn opencode_chats_share_one_daemon_per_rig_environment_until_its_last_chat_closes() {
    let config = format!("{}{}", rig("OpenCode", ""), rig("Keyed", "env = { OPENCODE_TEST_KEY = 'secret' }\n"));
    let (server, mut socket, project) = start(&config, vec![("STAMPEDE_OPENCODE_IDLE_MS", "300".into())]).await;
    let mut chats = Vec::new();
    for rig in ["OpenCode", "OpenCode", "Keyed"] {
        let (chat, mut items) = open(&mut socket, &project, rig).await;
        turn(&mut socket, chat["id"].as_str().unwrap(), &mut items, "Hello", json!([])).await;
        assert_eq!(items, [
            json!({ "kind": "user", "text": "Hello", "images": 0 }),
            json!({ "kind": "text", "text": "Welcome—**glad** you’re here.", "streaming": false, "phase": "final" }),
        ]);
        chats.push(chat);
    }
    assert_eq!(options(&server, "OpenCode").await.status(), 200);
    let launched = daemons(&server);
    assert_eq!(launched.len(), 2, "{launched:?}");
    for daemon in &launched {
        assert_eq!(daemon["arguments"], json!(["--hostname", "127.0.0.1", "--port", "0"]));
        assert_eq!(daemon["password"], true);
        assert_eq!(daemon["environment"]["OPENCODE_DISABLE_FILEWATCHER"], "1");
        assert_eq!(daemon["environment"]["STAMPEDE_SCRATCH"], Value::Null);
    }
    let keys: Vec<&Value> = launched.iter().map(|daemon| &daemon["environment"]["OPENCODE_TEST_KEY"]).collect();
    assert!(keys.contains(&&json!("secret")) && keys.contains(&&Value::Null), "{keys:?}");
    let prompted: Vec<u64> = chats.iter().map(|chat| calls(&server, &session(&server, chat), "/prompt")[0]["pid"].as_u64().unwrap()).collect();
    assert_eq!(prompted[0], prompted[1]);
    assert_ne!(prompted[0], prompted[2]);
    for chat in &chats {
        let variables = &calls(&server, &session(&server, chat), "/environment")[0]["body"]["variables"];
        assert!(variables["STAMPEDE_SCRATCH"].as_str().unwrap().ends_with(chat["id"].as_str().unwrap()), "{variables}");
    }
    let persisted = records(&server);
    assert_eq!(persisted.len(), 2);
    for record in &persisted {
        assert_eq!(record["version"], "2.4.4");
        assert_eq!(record["mcpToken"].as_str().unwrap().len(), 64);
        let path = server.root.path().join(format!("data/opencode/{}.json", record["poolHash"].as_str().unwrap()));
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&path).unwrap().permissions()) & 0o777, 0o600);
        assert!(path.exists());
        assert_eq!(info(record, false).await.status(), 401);
        let answered: Value = serde_json::from_str(&info(record, true).await.text().await.unwrap()).unwrap();
        assert_eq!(answered["pid"], record["pid"]);
        assert!(prompted.contains(&record["pid"].as_u64().unwrap()));
    }

    let daemon = |pid: u64| persisted.iter().find(|record| record["pid"] == pid).unwrap();
    let stopped = |pid: u64| {
        let path = server.root.path().join(format!("data/opencode/{}.json", daemon(pid)["poolHash"].as_str().unwrap()));
        (!path.exists() && stampede::processes::started(pid as u32).is_none()).then_some(())
    };
    for index in [0, 2] {
        close_chat(&mut socket, server.root.path(), chats[index]["id"].as_str().unwrap()).await;
    }
    eventually("the keyed daemon stopping", || stopped(prompted[2])).await;
    assert_eq!(info(daemon(prompted[1]), true).await.status(), 200, "the daemon stopped while a Chat still used it");
    close_chat(&mut socket, server.root.path(), chats[1]["id"].as_str().unwrap()).await;
    eventually("the shared daemon stopping", || stopped(prompted[1])).await;
    assert!(records(&server).is_empty());
    assert_eq!(daemons(&server).len(), 2);
    assert!(received(&server).iter().all(|call| call["method"] != "DELETE"));
}

#[tokio::test]
async fn opencode_refuses_version_1() {
    let (server, mut socket, project) = start(&rig("Old", "env = { STAMPEDE_FAKE_OPENCODE_VERSION = '1.19.6' }\n"), Vec::new()).await;
    let refusal = "Stampede needs OpenCode 2 or later, but this is OpenCode 1.19.6. Upgrade with: ";
    let response = options(&server, "Old").await;
    assert_eq!(response.status(), 502);
    assert!(response.text().await.unwrap().starts_with(refusal));
    let (chat, mut items) = open(&mut socket, &project, "Old").await;
    turn(&mut socket, chat["id"].as_str().unwrap(), &mut items, "Hello", json!([])).await;
    assert!(items.contains(&json!({ "kind": "user", "text": "Hello", "images": 0 })), "{items:?}");
    let last = items.last().unwrap();
    assert!(last["notice"] == "error" && last["text"].as_str().unwrap().starts_with(refusal), "{items:?}");
    assert!(daemons(&server).is_empty());
    close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await;
}

#[tokio::test]
async fn opencode_streams_turns_and_switches_modes_and_models() {
    let config = rig("OpenCode", "model = 'anthropic/claude-sonnet'\neffort = 'high'\nenv = { STAMPEDE_FAKE_FIXTURE = 'tools' }\n");
    let (server, mut socket, project) = start(&config, Vec::new()).await;
    let response = options(&server, "OpenCode").await;
    let (status, body) = (response.status(), response.text().await.unwrap());
    assert_eq!(status, 200, "{body}");
    let listed: Value = serde_json::from_str(&body).unwrap();
    let speeds = json!([{ "value": "standard", "label": "standard" }, { "value": "fast", "label": "fast" }]);
    assert_eq!(listed["models"], json!([
        { "value": "opencode/big-pickle", "label": "Big Pickle", "detail": "OpenCode", "efforts": [], "speeds": [], "ultracode": false },
        { "value": "anthropic/claude-sonnet", "label": "Claude Sonnet (Anthropic)", "efforts": ["low", "high"], "speeds": speeds, "ultracode": false },
        { "value": "openrouter/anthropic/claude-sonnet", "label": "Claude Sonnet (OpenRouter)", "efforts": [], "speeds": [], "ultracode": false },
    ]));
    assert_eq!(listed["modes"].as_array().unwrap().iter().map(|mode| mode["value"].as_str().unwrap()).collect::<Vec<_>>(), ["default", "plan", "full-access"]);
    assert_eq!((&listed["settings"]["model"], &listed["settings"]["effort"]), (&json!("anthropic/claude-sonnet"), &json!("high")));

    let (chat, mut items) = open(&mut socket, &project, "OpenCode").await;
    let id = chat["id"].as_str().unwrap();
    turn(&mut socket, id, &mut items, "Run the probe", json!([{ "mediaType": "image/png", "data": PNG }])).await;
    assert_eq!((&items[0]["text"], &items[0]["images"]), (&json!("Run the probe"), &json!(1)));
    assert_eq!((&items[1]["kind"], &items[1]["text"]), (&json!("thinking"), &json!("Run the probe, then edit the file.")));
    assert_eq!(items[2], json!({ "kind": "text", "text": "Running the probe first.", "streaming": false, "phase": "commentary" }));
    assert_eq!(items[3], json!({ "kind": "command", "command": "echo stampede-probe", "status": "ok", "output": "stampede-probe\n" }));
    assert_eq!((&items[4]["kind"], &items[4]["path"], &items[4]["added"], &items[4]["removed"]), (&json!("edit"), &json!("file.txt"), &json!(1), &json!(1)));
    assert_eq!(items[5], json!({ "kind": "tools", "calls": [{ "kind": "read", "name": "read", "detail": "README.md" }] }));
    assert_eq!(items[6], json!({ "kind": "text", "text": "done", "streaming": false, "phase": "final" }));
    assert_eq!(items.len(), 7, "{items:?}");
    let record: Value = serde_json::from_slice(&fs::read(server.root.path().join(format!("data/chats/{id}.json"))).unwrap()).unwrap();
    assert_eq!(record["title"], "Shell Command Execution Test");
    assert_eq!(record["context"], json!({ "used": 9243, "window": 1000000 }));
    assert_eq!(record["tokens"], json!({ "input": 9123, "output": 123 }));
    assert_eq!(record["todos"], json!([{ "text": "Probe", "status": "done" }, { "text": "Report", "status": "active" }]));

    let session = session(&server, &chat);
    let created = received(&server).into_iter().find(|call| call["method"] == "POST" && call["path"] == "/api/session").unwrap()["body"].clone();
    assert_eq!(created["location"]["directory"], chat["cwd"]);
    assert_eq!((&created["agent"], &created["model"]), (&json!("build"), &json!({ "providerID": "anthropic", "id": "claude-sonnet", "variant": "high" })));
    let readable: Vec<(&str, &str)> = created["permissions"].as_array().unwrap().iter().map(|rule| (rule["action"].as_str().unwrap(), rule["effect"].as_str().unwrap())).collect();
    assert_eq!(readable, [
        ("external_directory", "allow"), ("read", "allow"), ("external_directory", "allow"), ("read", "allow"), ("question", "deny"), ("stampede_chat_run_compute", "deny"), ("stampede_chat_home_projects", "deny"), ("stampede_chat_linked_chats", "deny"), ("stampede_chat_home_memory", "deny"), ("stampede_chat_use_integration", "deny"), ("stampede_chat_epic", "deny"),
    ]);
    assert!(created["permissions"][2]["resource"].as_str().unwrap().contains("media"));
    let prompt = &calls(&server, &session, "/prompt")[0]["body"];
    assert_eq!((&prompt["text"], &prompt["delivery"]), (&json!("Run the probe"), &json!("steer")));
    assert!(prompt["id"].as_str().unwrap().starts_with("msg_"));
    assert_eq!(prompt["files"], json!([{ "uri": format!("data:image/png;base64,{PNG}") }]));

    let run = |command: &str, value: &str| json!({ "type": "chat.run", "chatId": id, "command": command, "value": value });
    let switches = [
        (run("mode", "plan"), "/agent", json!({ "agent": "plan" })),
        (run("mode", "full-access"), "", json!({ "permissions": [
            { "action": "*", "resource": "*", "effect": "allow" },
            { "action": "question", "resource": "*", "effect": "deny" },
            { "action": "stampede_chat_run_compute", "resource": "*", "effect": "deny" },
            { "action": "stampede_chat_home_projects", "resource": "*", "effect": "deny" },
            { "action": "stampede_chat_linked_chats", "resource": "*", "effect": "deny" },
            { "action": "stampede_chat_home_memory", "resource": "*", "effect": "deny" },
            { "action": "stampede_chat_use_integration", "resource": "*", "effect": "deny" },
            { "action": "stampede_chat_epic", "resource": "*", "effect": "deny" },
        ] })),
        (run("speed", "fast"), "/model", json!({ "model": { "providerID": "anthropic", "id": "claude-sonnet-fast", "variant": "high" } })),
        (run("effort", "low"), "/model", json!({ "model": { "providerID": "anthropic", "id": "claude-sonnet-fast", "variant": "low" } })),
        (run("model", "opencode/big-pickle"), "/model", json!({ "model": { "providerID": "opencode", "id": "big-pickle" } })),
    ];
    for (message, path, body) in switches {
        control(&mut socket, message).await;
        eventually(&format!("{path} {body}"), || calls(&server, &session, path).iter().any(|call| call["body"] == body).then_some(())).await;
    }
    assert_eq!(calls(&server, &session, "/agent").last().unwrap()["body"], json!({ "agent": "build" }));
    let settings = timeout(Duration::from_secs(5), async {
        loop {
            let message = next_control(&mut socket, "chat.settings").await;
            if message["settings"]["model"] == "opencode/big-pickle" { break message["settings"].clone(); }
        }
    }).await.expect("the model switch never reached the Chat");
    assert_eq!((&settings["mode"], &settings["effort"], &settings["speed"]), (&json!("full-access"), &Value::Null, &Value::Null));

    control(&mut socket, json!({ "type": "chat.send", "chatId": id, "text": "Hold" })).await;
    let held = items.len();
    let mut interrupted = false;
    timeout(Duration::from_secs(10), async {
        loop {
            let message = next(&mut socket).await;
            if message["chatId"] != id { continue; }
            if matches!(message["type"].as_str(), Some("chat.item" | "chat.append")) { apply(&mut items, &message); }
            if interrupted && items.last().is_some_and(|item| item["notice"] == "interrupted") { break; }
            if !interrupted && items.last().is_some_and(|item| item["command"] == "sleep 60" && item["status"] == "running") {
                control(&mut socket, json!({ "type": "chat.interrupt", "chatId": id })).await;
                interrupted = true;
            }
        }
    }).await.unwrap_or_else(|_| panic!("the held turn never ended: {items:?}"));
    assert_eq!(calls(&server, &session, "/interrupt").len(), 1);
    assert_eq!(items[held..], [
        json!({ "kind": "user", "text": "Hold", "images": 0 }),
        json!({ "kind": "text", "text": "Holding.", "streaming": false, "phase": "final" }),
        json!({ "kind": "command", "command": "sleep 60", "status": "failed", "output": "Interrupted" }),
        json!({ "kind": "notice", "notice": "interrupted", "text": "Interrupted" }),
    ]);
    close_chat(&mut socket, server.root.path(), id).await;
    assert!(received(&server).iter().all(|call| call["method"] != "DELETE"));
}

pub(super) fn calls_of(server: &Server, name: &str) -> Vec<Value> {
    lines(&server.root.path().join("opencode/calls.jsonl")).into_iter().filter(|call| call["name"] == name).collect()
}

fn refusal(call: &Value) -> (&str, bool) {
    (call["result"]["content"][0]["text"].as_str().unwrap(), call["result"]["isError"] == true)
}

/// The rules a Session was created with, as action and effect.
fn rules(server: &Server, pid: Option<&Value>) -> Vec<(String, String)> {
    let created = received(server).into_iter().find(|call| call["method"] == "POST" && call["path"] == "/api/session" && pid.is_none_or(|pid| call["pid"] == *pid)).unwrap();
    created["body"]["permissions"].as_array().unwrap().iter().map(|rule| (rule["action"].as_str().unwrap().to_owned(), rule["effect"].as_str().unwrap().to_owned())).collect()
}

fn instructions(server: &Server, session: &str) -> String {
    let path = format!("/api/experimental/session/{session}/instructions/entries/stampede");
    let entry = received(server).into_iter().find(|call| call["method"] == "PUT" && call["path"] == path).expect("the Session has no Stampede instructions");
    entry["body"]["value"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn opencode_chats_in_one_project_get_their_own_stampede_tool_calls() {
    let (server, mut socket, project) = start(&rig("OpenCode", "env = { STAMPEDE_FAKE_FIXTURE = 'mcp' }\n"), Vec::new()).await;
    let mut chats = Vec::new();
    for _ in 0..2 { chats.push(open(&mut socket, &project, "OpenCode").await); }
    for (chat, _) in &chats { control(&mut socket, json!({ "type": "chat.send", "chatId": chat["id"], "text": "Go" })).await; }
    let ids: Vec<Value> = chats.iter().map(|(chat, _)| chat["id"].clone()).collect();
    let mut items: Vec<Vec<Value>> = chats.iter().map(|(_, items)| items.clone()).collect();
    let (mut asked, mut statuses) = (vec![Vec::new(); 2], vec![Vec::new(); 2]);
    let ended = |statuses: &[Vec<Value>]| statuses.iter().all(|seen| seen.contains(&json!("working")) && seen.last() == Some(&json!("done")));
    timeout(Duration::from_secs(20), async {
        while !ended(&statuses) {
            let message = next(&mut socket).await;
            let Some(index) = ids.iter().position(|id| *id == message["chatId"]) else { continue };
            match message["type"].as_str() {
                Some("chat.request") => {
                    let request = &message["request"];
                    asked[index].push(request["questions"][0]["question"].as_str().unwrap().to_owned());
                    let responses = json!({ "who": { "selected": [], "text": "me", "skipped": false } });
                    control(&mut socket, json!({ "type": "chat.answer", "chatId": ids[index], "requestId": request["id"], "answer": { "responses": responses } })).await;
                }
                Some("chat.status") => statuses[index].push(message["status"].clone()),
                Some("chat.item" | "chat.append") => apply(&mut items[index], &message),
                _ => {}
            }
        }
    }).await.unwrap_or_else(|_| panic!("the turns never ended: {statuses:?} {asked:?}"));
    let questions = calls_of(&server, "ask_questions");
    for (index, (chat, _)) in chats.iter().enumerate() {
        let session = session(&server, chat);
        let subagent = questions.iter().find(|call| call["parent"] == session.as_str()).expect("no Subagent asked")["session"].as_str().unwrap().to_owned();
        assert_eq!(asked[index], [session, subagent]);
        assert_eq!(items[index], [
            json!({ "kind": "user", "text": "Go", "images": 0 }),
            json!({ "kind": "text", "text": "Asking.", "streaming": false, "phase": "final" }),
            json!({ "kind": "html", "title": "Flow", "html": "<svg></svg>" }),
            json!({ "kind": "text", "text": "done", "streaming": false, "phase": "final" }),
        ]);
    }
    assert!(questions.iter().chain(&calls_of(&server, "render_html")).all(|call| call["result"]["isError"] == false), "{questions:?}");

    let record = records(&server).pop().unwrap();
    let token = record["mcpToken"].as_str().unwrap();
    let url = format!("http://127.0.0.1:{}/mcp/opencode", server.port);
    let registered = lines(&server.root.path().join("opencode/mcp.jsonl"));
    assert_eq!(registered.len(), 1, "{registered:?}");
    assert_eq!(registered[0]["config"], json!({
        "type": "remote", "url": url, "headers": { "Authorization": format!("Bearer {token}") }, "oauth": false, "codemode": false, "protocol": "legacy",
        "timeout": { "execution": 86_400_000 },
    }));
    let tools: Vec<&str> = registered[0]["tools"].as_array().unwrap().iter().map(|tool| tool["name"].as_str().unwrap()).collect();
    assert_eq!(tools, ["list_rigs", "delegate_to_rig", "read_subagent", "wait_for_subagent", "ask_questions", "stage_command", "read_terminal", "run_compute", "search_project", "project_automation", "home_projects", "linked_chats", "home_memory", "assistant_integrations", "use_integration", "render_html", "render_media", "pr_review", "epic"]);
    let client = reqwest::Client::new();
    let initialize = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }).to_string();
    for authorization in [None, Some("Bearer wrong".to_owned()), Some(format!("Basic {token}"))] {
        let request = client.post(&url).header("Content-Type", "application/json").body(initialize.clone());
        let request = match &authorization { Some(value) => request.header("Authorization", value), None => request };
        assert_eq!(request.send().await.unwrap().status(), 401, "{authorization:?}");
    }
    let answered = client.post(&url).bearer_auth(token).header("Content-Type", "application/json").body(initialize).send().await.unwrap();
    let answered: Value = serde_json::from_str(&answered.text().await.unwrap()).unwrap();
    assert_eq!((&answered["result"]["serverInfo"]["name"], &answered["result"]["protocolVersion"]), (&json!("stampede_chat"), &json!("2025-11-25")));
    for (chat, _) in &chats { close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await; }
}

#[tokio::test]
async fn opencode_hides_and_refuses_the_stampede_tools_a_chat_may_not_use() {
    let config = rig("Limited", "disabled_tools = ['render_html', 'delegate_to_rig']\nenv = { STAMPEDE_FAKE_FIXTURE = 'refused' }\n");
    let (server, mut socket, project) = start(&config, Vec::new()).await;
    let (chat, mut items) = open(&mut socket, &project, "Limited").await;
    turn(&mut socket, chat["id"].as_str().unwrap(), &mut items, "Go", json!([])).await;
    let denied: Vec<String> = rules(&server, None).into_iter().filter(|(_, effect)| effect == "deny").map(|(action, _)| action).collect();
    assert_eq!(denied, ["question", "stampede_chat_list_rigs", "stampede_chat_delegate_to_rig", "stampede_chat_read_subagent", "stampede_chat_wait_for_subagent", "stampede_chat_run_compute", "stampede_chat_render_html", "stampede_chat_home_projects", "stampede_chat_linked_chats", "stampede_chat_home_memory", "stampede_chat_use_integration", "stampede_chat_epic"]);
    assert_eq!(refusal(&calls_of(&server, "render_html")[0]), ("This tool is turned off for this Rig.", true));
    assert_eq!(refusal(&calls_of(&server, "list_rigs")[0]), ("This tool is turned off for this Rig.", true));
    assert_eq!(refusal(&calls_of(&server, "epic")[0]), ("this Chat has no part in a Run", true));
    let instructions = instructions(&server, &session(&server, &chat));
    assert!(instructions.contains("render_media") && !instructions.contains("render_html"), "{instructions}");
    close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await;
}

#[tokio::test]
async fn an_opencode_ticket_chat_takes_only_its_dutys_epic_actions() {
    let server = Server::with_config("opencode-epic", &rig("Worker", "env = { STAMPEDE_FAKE_FIXTURE = 'epic' }\n")).await;
    let root = stampede::paths::canonicalize(server.root.path()).unwrap();
    let repo = common::init(&root, "repo");
    fs::write(repo.join("README"), "zero\n").unwrap();
    common::git(&repo, &["add", "README"]);
    common::git(&repo, &["commit", "-q", "-m", "Initial commit"]);
    let mut socket = device(server.port).await;
    control(&mut socket, json!({ "type": "project.open", "path": repo })).await;
    let project = next_control(&mut socket, "project.opened").await["projectId"].clone();
    let cli = Cli { data_dir: root.join("data") };
    cli.ok(&repo, &["epic", "add", "work", "--title", "Work", "--brief", "-"], "# Work\n\nThe Brief.\n");
    cli.ok(&repo, &["ticket", "add", "work", "1", "--title", "Moot", "--body", "-"], "Already there.\n");
    cli.ok(&repo, &["epic", "set-setup", "work", ""], "");
    control(&mut socket, json!({ "type": "ticket.start", "projectId": project, "epic": "work", "ticket": 1, "rig": "Worker" })).await;
    timeout(Duration::from_secs(20), next_control(&mut socket, "ticket.started")).await.expect("the Ticket never started");
    let epic = eventually("the epic calls", || Some(calls_of(&server, "epic")).filter(|calls| calls.len() == 3)).await;
    assert_eq!(refusal(&epic[0]), ("Added a Note to work/1.", false));
    assert_eq!(refusal(&epic[1]), ("`reviewed` is not an action of this Chat", true));
    assert_eq!(refusal(&epic[2]), ("Recorded the Verdict: work/1 is skipped.", false));
    let compute = &calls_of(&server, "run_compute")[0];
    assert_eq!(refusal(compute), ("This Agent can't check a submitted command the way it checks its own, so Compute runs only in full access mode. Ask the user to switch modes.", true));
    let ticket = cli.ok(&repo, &["ticket", "work/1"], "");
    assert!(ticket.contains("Status: skipped") && ticket.contains("Chose the shorter path."), "{ticket}");
    assert_eq!(rules(&server, None).into_iter().filter(|(_, effect)| effect == "deny").map(|(action, _)| action).collect::<Vec<_>>(), ["question", "stampede_chat_home_projects", "stampede_chat_linked_chats", "stampede_chat_home_memory", "stampede_chat_assistant_integrations", "stampede_chat_use_integration"]);
    let instructions = instructions(&server, epic[0]["session"].as_str().unwrap());
    assert!(instructions.ends_with(&format!("Your `epic` tool's actions: {}", include_str!("../src/templates/tools/epic_ticket.md").trim_end())), "{instructions}");
}

/// A Chat's statuses, items, requests, meters and capabilities as a Device sees them.
#[derive(Default)]
struct View {
    statuses: Vec<Value>,
    items: Vec<Value>,
    requests: Vec<Value>,
    meters: Vec<(Value, usize)>,
    capabilities: Value,
}

impl View {
    /// Follows the Chat until `until` holds, answering each request it raises with `answer`.
    async fn follow(&mut self, socket: &mut Socket, id: &str, mut answer: impl FnMut(&Value, usize) -> Option<Value>, until: impl Fn(&Self) -> bool) {
        timeout(Duration::from_secs(20), async {
            while !until(self) {
                let message = next(socket).await;
                if message["chatId"] != id { continue; }
                match message["type"].as_str() {
                    Some("chat.request") => {
                        self.requests.push(message["request"].clone());
                        if let Some(answer) = answer(&message["request"], self.requests.len() - 1) {
                            control(socket, json!({ "type": "chat.answer", "chatId": id, "requestId": message["request"]["id"], "answer": answer })).await;
                        }
                    }
                    Some("chat.status") => self.statuses.push(message["status"].clone()),
                    Some("chat.meters") => self.meters.push((message["context"].clone(), self.statuses.len())),
                    Some("chat.item" | "chat.append") => apply(&mut self.items, &message),
                    Some("chat.items") => self.items = message["items"].as_array().unwrap().clone(),
                    Some("chat.capabilities") => self.capabilities = message["capabilities"].clone(),
                    _ => {}
                }
            }
        }).await.unwrap_or_else(|_| panic!("the Chat never got there: {:?} {:?} {:?}", self.statuses, self.requests, self.items));
    }

    fn done(&self) -> bool {
        self.statuses.contains(&json!("working")) && self.statuses.last() == Some(&json!("done"))
    }

    /// Expands the Subagent at `index` so its items show.
    async fn expand(&mut self, socket: &mut Socket, id: &str, index: usize) {
        control(socket, json!({ "type": "chat.expand", "chatId": id, "index": index })).await;
        self.follow(socket, id, |_, _| None, |view| view.items[index].get("elided").is_none() && view.items[index]["items"][0].is_object()).await;
    }
}

/// Each reply a Session's daemon received to a permission prompt or form, by path.
fn replies(server: &Server) -> Vec<(String, Value)> {
    received(server).into_iter().filter(|call| call["path"].as_str().unwrap().ends_with("/reply")).map(|call| (call["path"].as_str().unwrap().to_owned(), call["body"].clone())).collect()
}

#[tokio::test]
async fn opencode_permission_prompts_wait_for_the_user_in_the_chat_and_its_subagents() {
    let (server, mut socket, project) = start(&rig("OpenCode", "env = { STAMPEDE_FAKE_FIXTURE = 'permission' }\n"), Vec::new()).await;
    common::git(&server.root.path().join("home"), &["init", "-q"]);
    let (chat, items) = open(&mut socket, &project, "OpenCode").await;
    let id = chat["id"].as_str().unwrap();
    control(&mut socket, json!({ "type": "chat.send", "chatId": id, "text": "Go" })).await;
    let mut view = View { items, ..View::default() };
    let answer = |_: &Value, index: usize| Some(if index == 1 { json!({ "allow": false, "instead": "Leave .env alone." }) } else { json!({ "allow": true }) });
    view.follow(&mut socket, id, answer, View::done).await;
    assert_eq!(view.statuses.iter().filter(|status| **status == "waiting").count(), 3, "{:?}", view.statuses);

    let requests = view.requests.clone();
    let [command, edit, read] = &requests[..] else { panic!("{requests:?}") };
    assert_eq!((&command["kind"], &command["allowRules"], &command["subagent"]), (&json!("command"), &json!(false), &Value::Null));
    let words: Vec<&str> = command["words"].as_array().unwrap().iter().flat_map(|words| words.as_array().unwrap()).map(|word| word.as_str().unwrap()).collect();
    assert_eq!(words.join(" "), "rm -rf build");
    assert_eq!(edit, &json!({ "kind": "edit", "id": edit["id"], "path": ".env", "diff": "@@ -1 +1 @@\n-A=1\n+A=2\n" }));
    let child = read["subagent"].as_str().expect("the Subagent's prompt names no Subagent");
    assert_eq!(read, &json!({ "kind": "other", "id": read["id"], "title": "OpenCode asks permission for read", "detail": ".env", "subagent": child }));
    let session = session(&server, &chat);
    let reply = |session: &str, request: &Value| format!("/api/session/{session}/permission/{}/reply", request["id"].as_str().unwrap());
    assert_eq!(replies(&server), [
        (reply(&session, command), json!({ "decision": "once" })),
        (reply(&session, edit), json!({ "decision": "reject", "message": "Leave .env alone." })),
        (reply(child, read), json!({ "decision": "once" })),
    ]);

    let index = view.items.iter().position(|item| item["kind"] == "subagent").unwrap();
    view.expand(&mut socket, id, index).await;
    let subagent = &view.items[index];
    assert_eq!((&subagent["id"], &subagent["origin"], &subagent["status"], &subagent["outcome"]), (&json!(child), &json!("harness"), &json!("done"), &json!("completed")));
    assert_eq!(subagent["items"], json!([{ "kind": "tools", "calls": [{ "kind": "read", "name": "read", "detail": ".env" }] }]));
    assert_eq!(subagent["report"], "It sets A.");
    assert_eq!(view.items[..index], [
        json!({ "kind": "user", "text": "Go", "images": 0 }),
        json!({ "kind": "text", "text": "Checking.", "streaming": false, "phase": "commentary" }),
        json!({ "kind": "command", "command": "rm -rf build", "status": "ok", "output": "removed" }),
        json!({ "kind": "tools", "calls": [{ "kind": "other", "name": "edit", "detail": ".env" }] }),
    ]);
    assert_eq!(view.items[index + 1..], [json!({ "kind": "text", "text": "done", "streaming": false, "phase": "final" })]);
    close_chat(&mut socket, server.root.path(), id).await;
}

#[tokio::test]
async fn an_opencode_form_asks_its_fields_as_questions() {
    let (server, mut socket, project) = start(&rig("OpenCode", "env = { STAMPEDE_FAKE_FIXTURE = 'form' }\n"), Vec::new()).await;
    let (chat, items) = open(&mut socket, &project, "OpenCode").await;
    let id = chat["id"].as_str().unwrap();
    control(&mut socket, json!({ "type": "chat.send", "chatId": id, "text": "Go" })).await;
    let mut view = View { items, ..View::default() };
    view.follow(&mut socket, id, |_, _| Some(json!({ "answers": [["Production"], ["3"], ["Yes"]] })), View::done).await;
    assert!(view.statuses.contains(&json!("waiting")), "{:?}", view.statuses);
    let [form] = &view.requests[..] else { panic!("{:?}", view.requests) };
    let options = |labels: &[&str]| json!(labels.iter().map(|label| json!({ "label": label, "description": "" })).collect::<Vec<_>>());
    assert_eq!(form["kind"], "question");
    assert_eq!(form["questions"], json!([
        { "id": "target", "header": "Target", "question": "Target", "options": options(&["Production", "Development"]), "multiSelect": false },
        { "id": "replicas", "header": "Replicas", "question": "Replicas", "options": [], "multiSelect": false },
        { "id": "confirm", "header": "Confirm", "question": "Confirm", "options": options(&["Yes", "No"]), "multiSelect": false },
    ]));
    let path = format!("/api/session/{}/form/{}/reply", session(&server, &chat), form["id"].as_str().unwrap());
    assert_eq!(replies(&server), [(path, json!({ "answer": { "target": "prod", "replicas": 3, "confirm": true } }))]);
    assert_eq!(view.items.last().unwrap(), &json!({ "kind": "text", "text": "Deploying.", "streaming": false, "phase": "final" }));
    close_chat(&mut socket, server.root.path(), id).await;
}

#[tokio::test]
async fn an_opencode_chat_works_until_its_background_subagents_settle() {
    let (server, mut socket, project) = start(&rig("OpenCode", "env = { STAMPEDE_FAKE_FIXTURE = 'subagents' }\n"), Vec::new()).await;
    let (chat, items) = open(&mut socket, &project, "OpenCode").await;
    let id = chat["id"].as_str().unwrap();
    control(&mut socket, json!({ "type": "chat.send", "chatId": id, "text": "Go" })).await;
    let mut view = View { items, ..View::default() };
    let waiting = |view: &View| view.items.iter().any(|item| item["text"] == "Waiting on the survey." && item["streaming"] == false);
    view.follow(&mut socket, id, |_, _| None, waiting).await;
    let session = session(&server, &chat);
    let _ = timeout(Duration::from_millis(500), view.follow(&mut socket, id, |_, _| None, |_| false)).await;
    assert_eq!(view.statuses, ["working"]);
    let index = view.items.iter().position(|item| item["kind"] == "subagent").unwrap();
    assert_eq!(view.items[index]["status"], "working");

    fs::write(server.root.path().join("opencode/release"), "").unwrap();
    view.follow(&mut socket, id, |_, _| None, View::done).await;
    assert_eq!(view.statuses, ["working", "done"]);
    view.expand(&mut socket, id, index).await;
    let subagent = &view.items[index];
    let child = subagent["id"].as_str().unwrap();
    assert_eq!((&subagent["origin"], &subagent["name"], &subagent["task"], &subagent["prompt"]), (&json!("harness"), &json!("explore"), &json!("Survey the code"), &json!("List the files.")));
    assert_eq!((&subagent["status"], &subagent["outcome"], &subagent["report"]), (&json!("done"), &json!("completed"), &json!("Found 3 files.")));
    assert_eq!(subagent["items"], json!([{ "kind": "tools", "calls": [{ "kind": "read", "name": "read", "detail": "README.md" }] }]));
    assert_eq!(view.items.iter().filter(|item| item["kind"] == "text").map(|item| (&item["text"], &item["phase"])).collect::<Vec<_>>(), [
        (&json!("Delegating."), &json!("commentary")), (&json!("Waiting on the survey."), &json!("commentary")), (&json!("The survey found 3 files."), &json!("final")),
    ]);
    assert_ne!(child, session);
    close_chat(&mut socket, server.root.path(), id).await;
}

#[tokio::test]
async fn compacting_an_opencode_chat_notes_it_and_refreshes_the_context_meter_at_once() {
    let (server, mut socket, project) = start(&rig("OpenCode", ""), Vec::new()).await;
    let (chat, mut items) = open(&mut socket, &project, "OpenCode").await;
    let id = chat["id"].as_str().unwrap();
    turn(&mut socket, id, &mut items, "Hello", json!([])).await;
    let record = || serde_json::from_slice::<Value>(&fs::read(server.root.path().join(format!("data/chats/{id}.json"))).unwrap()).unwrap();
    assert_eq!(record()["context"], json!({ "used": 22572, "window": 200000 }));

    control(&mut socket, json!({ "type": "chat.run", "chatId": id, "command": "compact" })).await;
    let mut view = View { items, ..View::default() };
    view.follow(&mut socket, id, |_, _| None, View::done).await;
    assert_eq!(view.items.last().unwrap(), &json!({ "kind": "notice", "notice": "compacted", "text": "Conversation compacted" }));
    let (context, statuses) = view.meters.iter().find(|(context, _)| !context.is_null()).expect("compacting reported no context").clone();
    assert_eq!(context, json!({ "used": 1200, "window": 200000 }));
    assert!(statuses < view.statuses.len(), "the meter refreshed only once the turn ended: {:?}", view.meters);
    assert_eq!(record()["context"], json!({ "used": 1200, "window": 200000 }));
    assert_eq!(calls(&server, &session(&server, &chat), "/compact")[0]["body"], json!({}));
    close_chat(&mut socket, server.root.path(), id).await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_restarted_server_picks_opencode_turns_back_up_from_the_running_daemon() {
    let (mut server, mut socket, project) = start(&rig("OpenCode", "env = { STAMPEDE_FAKE_FIXTURE = 'restart' }\n"), Vec::new()).await;
    let (chat, items) = open(&mut socket, &project, "OpenCode").await;
    let id = chat["id"].as_str().unwrap();
    control(&mut socket, json!({ "type": "chat.send", "chatId": id, "text": "Go" })).await;
    let mut view = View { items, ..View::default() };
    view.follow(&mut socket, id, |_, _| None, |view| view.items.iter().any(|item| item["text"] == "Before.")).await;
    let gates = server.root.path().join("opencode");
    server.stop().await;
    fs::write(gates.join("stopped"), "").unwrap();
    eventually("the daemon asking permission", || gates.join("asked").exists().then_some(())).await;
    let before = server.port;
    let previous = tokio::net::TcpListener::bind(("127.0.0.1", before)).await;
    server.port = 0;
    server.restart().await;
    drop(previous);
    assert_ne!(before, server.port);

    let mut socket = device(server.port).await;
    control(&mut socket, json!({ "type": "chat.attach", "chatId": id })).await;
    let items = loop {
        let attached = next_control(&mut socket, "chat.items").await;
        if attached["chatId"] == id { break attached["items"].as_array().unwrap().clone(); }
    };
    let mut view = View { items, ..View::default() };
    view.follow(&mut socket, id, |_, _| None, |view| !view.requests.is_empty()).await;
    assert_eq!(view.requests[0]["kind"], "command");
    let registered = eventually("Stampede's tools moving to its new port", || {
        Some(lines(&gates.join("mcp.jsonl"))).filter(|registered| registered.len() == 2 && registered[1]["tools"].is_array())
    }).await;
    let url = |port: u16| json!(format!("http://127.0.0.1:{port}/mcp/opencode"));
    assert_eq!((&registered[0]["config"]["url"], &registered[1]["config"]["url"]), (&url(before), &url(server.port)));
    let directory = registered[1]["directory"].as_str().unwrap();
    eventually("the daemon's record naming the new port", || (records(&server)[0]["mcpPorts"][directory] == server.port).then_some(())).await;

    control(&mut socket, json!({ "type": "chat.answer", "chatId": id, "requestId": view.requests[0]["id"], "answer": { "allow": true } })).await;
    view.follow(&mut socket, id, |_, _| None, |view| view.statuses.last() == Some(&json!("done"))).await;
    assert_eq!(view.items, [
        json!({ "kind": "user", "text": "Go", "images": 0 }),
        json!({ "kind": "text", "text": "Before.", "streaming": false, "phase": "commentary" }),
        json!({ "kind": "text", "text": "During.", "streaming": false, "phase": "commentary" }),
        json!({ "kind": "command", "command": "make deploy", "status": "ok", "output": "deployed\n" }),
        json!({ "kind": "html", "title": "Deploy", "html": "<p>ok</p>" }),
        json!({ "kind": "text", "text": "Missed.", "streaming": false, "phase": "commentary" }),
        json!({ "kind": "text", "text": "After.", "streaming": false, "phase": "final" }),
    ]);
    let session = session(&server, &chat);
    let replayed = received(&server).into_iter().find(|call| call["path"] == format!("/api/experimental/session/{session}/log")).expect("the dropped event stream was never repaired");
    assert_eq!(replayed["query"]["follow"], "false");
    assert!(calls(&server, &session, "/interrupt").is_empty());
    assert!(lines(&gates.join("calls.jsonl")).iter().all(|call| call["result"]["isError"] == false));
    close_chat(&mut socket, server.root.path(), id).await;
}

/// What the Chats' daemon answers at `path`.
async fn stored(server: &Server, path: &str) -> Value {
    let record = records(server).pop().unwrap();
    let request = reqwest::Client::new().get(format!("{}{path}", record["url"].as_str().unwrap())).basic_auth("opencode", record["password"].as_str());
    serde_json::from_str(&request.send().await.unwrap().text().await.unwrap()).unwrap()
}

#[tokio::test]
async fn forking_an_opencode_chat_copies_its_session_before_the_message_with_the_forks_own_tools() {
    let config = format!("{}{}[[rig]]\nname = 'Claude'\nagent = 'claude-code'\n", rig("OpenCode", ""), rig("Other", "model = 'opencode/big-pickle'\n"));
    let (server, mut socket, project) = start(&config, Vec::new()).await;
    let (chat, items) = open(&mut socket, &project, "OpenCode").await;
    let id = chat["id"].as_str().unwrap();
    let mut view = View { items, ..View::default() };
    turn(&mut socket, id, &mut view.items, "One", json!([])).await;
    control(&mut socket, json!({ "type": "chat.shell", "chatId": id, "command": "echo hi" })).await;
    view.follow(&mut socket, id, |_, _| None, |view| view.items.len() > 2).await;
    assert_eq!((&view.items[2]["status"], view.items[2]["startedAt"].is_u64()), (&json!("running"), true), "{:?}", view.items);
    view.follow(&mut socket, id, |_, _| None, |view| view.items[2]["status"] == "ok").await;
    turn(&mut socket, id, &mut view.items, "Two", json!([])).await;
    let reply = json!({ "kind": "text", "text": "Welcome—**glad** you’re here.", "streaming": false, "phase": "final" });
    let shell = json!({ "kind": "shell", "command": "echo hi", "status": "ok", "output": "hi\n" });
    assert_eq!(view.items[..3], [json!({ "kind": "user", "text": "One", "images": 0 }), reply.clone(), shell.clone()]);
    let source = session(&server, &chat);
    assert_eq!(calls(&server, &source, "/shell")[0]["body"], json!({ "command": "echo hi" }));

    control(&mut socket, json!({ "type": "chat.fork", "chatId": id, "index": 3 })).await;
    let fork = timeout(Duration::from_secs(20), next_control(&mut socket, "chat.created")).await.expect("the fork never opened")["chat"].clone();
    let fork_id = fork["id"].as_str().unwrap();
    assert_eq!((&fork["forkedFrom"], &fork["draft"]), (&json!(id), &json!("Two")));
    let second = calls(&server, &source, "/prompt")[1]["body"]["id"].clone();
    assert_eq!(calls(&server, &source, "/fork")[0]["body"], json!({ "before": second }));
    let forked = session(&server, &fork);
    let info = &stored(&server, &format!("/api/session/{forked}")).await["data"];
    assert_eq!((&info["parentID"], &info["fork"]["boundary"]), (&json!(source), &json!({ "type": "before", "messageID": second })));
    assert!(calls(&server, &forked, "").iter().any(|call| call["method"] == "PATCH" && call["body"]["permissions"].is_array()));
    assert_eq!(stored(&server, &format!("/api/session/{source}/message")).await["data"].as_array().unwrap().len(), 5);

    control(&mut socket, json!({ "type": "chat.attach", "chatId": fork_id })).await;
    let mut branch = View::default();
    branch.follow(&mut socket, fork_id, |_, _| None, |view| view.items.len() == 3).await;
    assert_eq!(branch.items, [json!({ "kind": "user", "text": "One", "images": 0 }), reply.clone(), shell]);
    turn(&mut socket, fork_id, &mut branch.items, "Three", json!([])).await;
    assert_eq!(branch.items[3..], [json!({ "kind": "user", "text": "Three", "images": 0 }), reply]);
    control(&mut socket, json!({ "type": "chat.attach", "chatId": id })).await;
    view.follow(&mut socket, id, |_, _| None, |view| !view.capabilities.is_null()).await;
    assert_eq!(view.items.len(), 5, "{:?}", view.items);
    assert!(view.items.iter().all(|item| item["kind"] != "subagent"), "{:?}", view.items);

    control(&mut socket, json!({ "type": "chat.send", "chatId": id, "text": "Hold" })).await;
    view.follow(&mut socket, id, |_, _| None, |view| view.items.last().is_some_and(|item| item["command"] == "sleep 60" && item["status"] == "running")).await;
    control(&mut socket, json!({ "type": "chat.fork", "chatId": id, "rig": "Claude" })).await;
    assert_eq!(next_control(&mut socket, "chat.fork.error").await["chatId"], json!(id));
    control(&mut socket, json!({ "type": "chat.fork", "chatId": id, "rig": "Other", "draft": "Go on" })).await;
    let latest = timeout(Duration::from_secs(20), next_control(&mut socket, "chat.created")).await.expect("the fork never opened")["chat"].clone();
    assert_eq!((&latest["forkedFrom"], &latest["rig"], &latest["draft"]), (&json!(id), &json!("Other"), &json!("Go on")));
    let held = calls(&server, &source, "/prompt")[2]["body"]["id"].clone();
    assert_eq!(calls(&server, &source, "/fork")[1]["body"], json!({ "before": held }));
    let copied = session(&server, &latest);
    assert_eq!(stored(&server, &format!("/api/session/{copied}/message")).await["data"].as_array().unwrap().len(), 5);
    control(&mut socket, json!({ "type": "chat.interrupt", "chatId": id })).await;
    view.follow(&mut socket, id, |_, _| None, |view| view.items.last().is_some_and(|item| item["notice"] == "interrupted")).await;
    close_chat(&mut socket, server.root.path(), latest["id"].as_str().unwrap()).await;
    close_chat(&mut socket, server.root.path(), fork_id).await;
    close_chat(&mut socket, server.root.path(), id).await;
}

#[tokio::test]
async fn rewinding_an_opencode_chat_reverts_only_its_session_before_the_message() {
    let (server, mut socket, project) = start(&rig("OpenCode", ""), Vec::new()).await;
    let (chat, items) = open(&mut socket, &project, "OpenCode").await;
    let id = chat["id"].as_str().unwrap();
    let mut view = View { items, ..View::default() };
    for text in ["One", "Two"] { turn(&mut socket, id, &mut view.items, text, json!([])).await; }
    control(&mut socket, json!({ "type": "chat.run", "chatId": id, "command": "rewind", "value": 2 })).await;
    view.follow(&mut socket, id, |_, _| None, |view| view.items.last().is_some_and(|item| item["notice"] == "rewound") && !view.capabilities.is_null()).await;
    let session = session(&server, &chat);
    let second = calls(&server, &session, "/prompt")[1]["body"]["id"].clone();
    assert_eq!(calls(&server, &session, "/revert/stage")[0]["body"], json!({ "messageID": second, "files": false }));
    assert_eq!(calls(&server, &session, "/revert/commit").len(), 1);
    assert_eq!(view.capabilities["rewinds"], true);
    let reply = json!({ "kind": "text", "text": "Welcome—**glad** you’re here.", "streaming": false, "phase": "final" });
    assert_eq!(view.items[..2], [json!({ "kind": "user", "text": "One", "images": 0 }), reply.clone()]);
    assert_eq!((view.items.len(), &view.items[2]["kind"]), (3, &json!("notice")));

    turn(&mut socket, id, &mut view.items, "Again", json!([])).await;
    assert_eq!(view.items[3..], [json!({ "kind": "user", "text": "Again", "images": 0 }), reply]);
    let kept: Vec<Value> = stored(&server, &format!("/api/session/{session}/message")).await["data"].as_array().unwrap().iter().map(|message| message["type"].clone()).collect();
    assert_eq!(kept, ["user", "assistant", "user", "assistant"]);
    close_chat(&mut socket, server.root.path(), id).await;
}

/// The key of the first Session `sessions.search` finds for `query`.
async fn search(socket: &mut Socket, project: &Value, query: &str) -> Value {
    control(socket, json!({ "type": "sessions.search", "searchId": query, "projectId": project, "query": query })).await;
    timeout(Duration::from_secs(15), async {
        loop {
            let found = next_control(socket, "sessions.found").await;
            if found["searchId"] == query && !found["results"].as_array().unwrap().is_empty() { break found["results"][0]["key"].clone(); }
        }
    }).await.unwrap_or_else(|_| panic!("Session search never found {query:?}"))
}

/// Opens a listed Session as a Dormant Chat, returning its items.
async fn dormant(socket: &mut Socket, project: &Value, key: &Value) -> Vec<Value> {
    control(socket, json!({ "type": "chat.open", "projectId": project, "key": key })).await;
    let chat = timeout(Duration::from_secs(20), next_control(socket, "chat.created")).await.expect("the Session never opened")["chat"].clone();
    assert_eq!(chat["dormant"], true);
    control(socket, json!({ "type": "chat.attach", "chatId": chat["id"] })).await;
    loop {
        let attached = next_control(socket, "chat.items").await;
        if attached["chatId"] == chat["id"] { break attached["items"].as_array().unwrap().clone(); }
    }
}

#[tokio::test]
async fn opencode_sessions_from_chats_and_the_tui_are_listed_searched_and_opened_dormant() {
    let config = rig("OpenCode", "env = { STAMPEDE_FAKE_OPENCODE_PAGE = '2' }\n");
    let mut directory = String::new();
    let server = Server::with_prepared_root("opencode", Vec::new(), |root| {
        fs::write(root.join("config.toml"), &config).unwrap();
        let home = stampede::paths::canonicalize(root.join("home")).unwrap();
        directory = home.to_string_lossy().into_owned();
        let session = |id: &str, title: &str, updated: u64| json!({
            "id": id, "projectID": "project", "agent": "build", "cost": 0, "tokens": { "input": 0, "output": 0, "reasoning": 0, "cache": { "read": 0, "write": 0 } },
            "time": { "created": updated, "updated": updated }, "location": { "directory": directory }, "title": title,
        });
        let mut fork = session("ses_fork", "Tuning the narwhal parser (fork #1)", 1_795_000_300_000);
        (fork["parentID"], fork["fork"]) = (json!("ses_tui"), json!({ "sessionID": "ses_tui", "boundary": { "type": "before", "messageID": "msg_reply" } }));
        let mut subagent = session("ses_subagent", "Survey the narwhal parser", 1_795_000_200_000);
        subagent["parentID"] = json!("ses_tui");
        let question = json!({ "id": "msg_question", "type": "user", "text": "Why is the narwhal parser slow?", "files": [], "time": { "created": 1_795_000_000_000_u64 } });
        let reply = json!({ "id": "msg_reply", "type": "assistant", "agent": "build", "finish": "stop", "time": { "created": 1_795_000_001_000_u64, "completed": 1_795_000_009_000_u64 }, "content": [
            { "type": "tool", "id": "call_read", "name": "read", "state": { "status": "completed", "input": { "path": home.join("parser.rs") }, "content": [{ "type": "text", "text": "fn parse() {}" }] } },
            { "type": "text", "text": "It backtracks on every token." },
        ] });
        fs::create_dir(root.join("opencode")).unwrap();
        let store = json!({
            "sessions": [session("ses_tui", "Tuning the narwhal parser", 1_795_000_100_000), fork, subagent],
            "messages": { "ses_tui": [question, reply], "ses_fork": [question], "ses_subagent": [{ "id": "msg_survey", "type": "user", "text": "List the parser files.", "files": [], "time": { "created": 1_795_000_200_000_u64 } }] },
        });
        fs::write(root.join("opencode/store.json"), store.to_string()).unwrap();
    }).await;
    let mut socket = device(server.port).await;
    control(&mut socket, json!({ "type": "project.open", "path": "~" })).await;
    let project = next_control(&mut socket, "project.opened").await["projectId"].clone();
    let (chat, mut live) = open(&mut socket, &project, "OpenCode").await;
    let id = chat["id"].as_str().unwrap();
    turn(&mut socket, id, &mut live, "Hello", json!([])).await;
    let own = session(&server, &chat);
    close_chat(&mut socket, server.root.path(), id).await;

    control(&mut socket, json!({ "type": "sessions.list", "projectId": project })).await;
    let listed = timeout(Duration::from_secs(15), async {
        loop {
            let sessions = next_control(&mut socket, "sessions.listed").await["sessions"].clone();
            let listed: Vec<Value> = sessions.as_array().unwrap().iter().filter(|row| row["key"]["agent"] == "opencode").cloned().collect();
            if listed.len() >= 3 { break listed; }
        }
    }).await.expect("the OpenCode Sessions were never listed");
    assert_eq!(listed.iter().map(|row| (row["key"]["sessionId"].as_str().unwrap(), row["title"].as_str().unwrap())).collect::<Vec<_>>(), [
        (own.as_str(), "Greeting the reader"), ("ses_fork", "Tuning the narwhal parser (fork #1)"), ("ses_tui", "Tuning the narwhal parser"),
    ]);
    let listings: Vec<Value> = received(&server).into_iter().filter(|call| call["method"] == "GET" && call["path"] == "/api/session" && call["query"]["parentID"].is_null()).collect();
    assert!(listings.iter().any(|call| call["query"]["directory"] == directory.as_str()), "{listings:?}");
    assert!(listings.iter().any(|call| call["query"]["cursor"].is_string()), "the listing never turned a page: {listings:?}");

    assert_eq!(search(&mut socket, &project, "backtracks").await, listed[2]["key"]);
    assert_eq!(search(&mut socket, &project, "glad").await, listed[0]["key"]);
    assert_eq!(dormant(&mut socket, &project, &listed[0]["key"]).await, live);
    assert_eq!(dormant(&mut socket, &project, &listed[2]["key"]).await, [
        json!({ "kind": "user", "text": "Why is the narwhal parser slow?", "images": 0 }),
        json!({ "kind": "tools", "calls": [{ "kind": "read", "name": "read", "detail": "parser.rs" }] }),
        json!({ "kind": "text", "text": "It backtracks on every token.", "streaming": false, "phase": "final" }),
    ]);
    assert_eq!(received(&server).iter().filter(|call| call["method"] == "POST" && call["path"] == "/api/session").count(), 1, "the Catalogue started a Session");
}

/// The OpenCode Readings, without their read times, from the first `usage.changed` that has any.
async fn opencode_readings(socket: &mut Socket) -> Value {
    loop {
        let message = next_control(socket, "usage.changed").await;
        let mut readings: Vec<Value> = message["readings"].as_array().unwrap().iter().filter(|reading| reading["agent"] == "opencode").cloned().collect();
        if !readings.is_empty() {
            readings.iter_mut().for_each(|reading| { reading.as_object_mut().unwrap().remove("readAt"); });
            return json!(readings);
        }
    }
}

#[tokio::test]
async fn opencode_usage_shows_go_and_console_windows_only_when_signed_in() {
    let (server, mut socket, project) = start(&rig("OpenCode", ""), Vec::new()).await;
    let (chat, _) = open(&mut socket, &project, "OpenCode").await;
    eventually("the daemon starting", || (!records(&server).is_empty()).then_some(())).await;
    let asked = || received(&server).iter().filter(|call| call["path"] == "/api/experimental/usage/limits").count();
    drop(socket);
    // Usage is read again only when a Device connects after none were.
    let mut watcher = timeout(Duration::from_secs(20), async {
        loop {
            sleep(Duration::from_millis(200)).await;
            let watcher = device(server.port).await;
            if timeout(Duration::from_secs(2), async { while asked() == 0 { sleep(Duration::from_millis(50)).await } }).await.is_ok() { break watcher; }
        }
    }).await.expect("usage was never read from the daemon");
    sleep(Duration::from_millis(500)).await;
    let mut late = device(server.port).await;
    let snapshot = timeout(Duration::from_secs(5), next_control(&mut late, "usage.changed")).await.expect("no usage on hello");
    assert!(snapshot["readings"].as_array().unwrap().iter().all(|reading| reading["agent"] != "opencode"), "{snapshot}");
    drop(late);

    let resets = (1_796_450_000_000_u64, 1_796_900_000_000_u64, 1_798_000_000_000_u64);
    let meter = |percent: f64, resets_at: u64| json!({ "percent": percent, "limited": false, "resetsAt": resets_at });
    fs::write(server.root.path().join("opencode/limits.json"), json!({
        "workspace": { "id": "wrk_acme", "name": "Acme", "usageURL": "https://opencode.ai/workspace/wrk_acme/activity/overview" },
        "go": { "rolling": meter(42.5, resets.0), "weekly": meter(10.0, resets.1), "monthly": meter(3.0, resets.2) },
        "budgets": [
            { "id": "bud_all", "limit": 50, "spent": 12.5, "scope": "combined", "per": "set", "coverage": "all", "models": [], "vendors": [], "picked": false, "shared": true, "resetsAt": resets.2 },
            { "id": "bud_model", "limit": 20, "spent": 0, "scope": "each", "per": "model", "coverage": "models", "vendors": [], "picked": true, "shared": false, "resetsAt": resets.2,
              "models": [{ "providerID": "anthropic", "modelID": "claude-sonnet", "name": "Claude Sonnet", "spent": 5 }] },
        ],
    }).to_string()).unwrap();
    drop(watcher);
    let readings = timeout(Duration::from_secs(20), async {
        loop {
            sleep(Duration::from_millis(200)).await;
            let mut watcher = device(server.port).await;
            if let Ok(readings) = timeout(Duration::from_secs(2), opencode_readings(&mut watcher)).await { break (readings, watcher); }
        }
    }).await.expect("the OpenCode windows never arrived");
    let budget = |name: &str, short: &str| json!({ "agent": "opencode", "window": "monthly", "group": { "name": name, "short": short }, "used": 0.25, "resetsAt": resets.2 });
    assert_eq!(readings.0, json!([
        { "agent": "opencode", "window": "five-hour", "used": 0.425, "resetsAt": resets.0 },
        { "agent": "opencode", "window": "weekly", "used": 0.1, "resetsAt": resets.1 },
        { "agent": "opencode", "window": "monthly", "used": 0.03, "resetsAt": resets.2 },
        budget("Everyone in Acme · All models", "All models"),
        budget("Only you · Claude Sonnet", "Claude Sonnet"),
    ]));
    watcher = readings.1;
    close_chat(&mut watcher, server.root.path(), chat["id"].as_str().unwrap()).await;
}
