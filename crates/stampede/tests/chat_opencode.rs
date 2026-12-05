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

async fn start(config: &str, env: Vec<(&'static str, OsString)>) -> (Server, Socket, Value) {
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
async fn open(socket: &mut Socket, project: &Value, rig: &str) -> (Value, Vec<Value>) {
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
    fs::read_to_string(path).unwrap_or_default().lines().map(|line| serde_json::from_str(line).unwrap()).collect()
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
async fn opencode_chats_share_one_daemon_per_rig_environment() {
    let config = format!("{}{}", rig("OpenCode", ""), rig("Keyed", "env = { OPENCODE_TEST_KEY = 'secret' }\n"));
    let (server, mut socket, project) = start(&config, Vec::new()).await;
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
    let daemons = daemons(&server);
    assert_eq!(daemons.len(), 2, "{daemons:?}");
    for daemon in &daemons {
        assert_eq!(daemon["arguments"], json!(["--hostname", "127.0.0.1", "--port", "0"]));
        assert_eq!(daemon["password"], true);
        assert_eq!(daemon["environment"]["OPENCODE_DISABLE_FILEWATCHER"], "1");
        assert_eq!(daemon["environment"]["STAMPEDE_SCRATCH"], Value::Null);
    }
    let keys: Vec<&Value> = daemons.iter().map(|daemon| &daemon["environment"]["OPENCODE_TEST_KEY"]).collect();
    assert!(keys.contains(&&json!("secret")) && keys.contains(&&Value::Null), "{keys:?}");
    let prompted: Vec<u64> = chats.iter().map(|chat| calls(&server, &session(&server, chat), "/prompt")[0]["pid"].as_u64().unwrap()).collect();
    assert_eq!(prompted[0], prompted[1]);
    assert_ne!(prompted[0], prompted[2]);
    for chat in &chats {
        let variables = &calls(&server, &session(&server, chat), "/environment")[0]["body"]["variables"];
        assert!(variables["STAMPEDE_SCRATCH"].as_str().unwrap().ends_with(chat["id"].as_str().unwrap()), "{variables}");
    }
    let records = records(&server);
    assert_eq!(records.len(), 2);
    for record in &records {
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
    for chat in &chats { close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await; }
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
async fn opencode_daemon_stops_once_its_chats_close_and_it_idles() {
    let (server, mut socket, project) = start(&rig("OpenCode", ""), vec![("STAMPEDE_OPENCODE_IDLE_MS", "300".into())]).await;
    let mut chats = Vec::new();
    for _ in 0..2 {
        let (chat, mut items) = open(&mut socket, &project, "OpenCode").await;
        turn(&mut socket, chat["id"].as_str().unwrap(), &mut items, "Hello", json!([])).await;
        chats.push(chat);
    }
    let record = records(&server).pop().expect("no daemon record");
    close_chat(&mut socket, server.root.path(), chats[0]["id"].as_str().unwrap()).await;
    sleep(Duration::from_secs(1)).await;
    assert_eq!(info(&record, true).await.status(), 200, "the daemon stopped while a Chat still used it");
    close_chat(&mut socket, server.root.path(), chats[1]["id"].as_str().unwrap()).await;
    let pid = record["pid"].as_u64().unwrap() as u32;
    eventually("the idle daemon stopping", || (records(&server).is_empty() && stampede::processes::started(pid).is_none()).then_some(())).await;
    assert_eq!(daemons(&server).len(), 1);
}

#[tokio::test]
async fn opencode_streams_turns_and_switches_modes_and_models() {
    let config = rig("OpenCode", "model = 'anthropic/claude-sonnet'\neffort = 'high'\nenv = { STAMPEDE_FAKE_FIXTURE = 'tools' }\n");
    let (server, mut socket, project) = start(&config, Vec::new()).await;
    let listed: Value = serde_json::from_str(&options(&server, "OpenCode").await.text().await.unwrap()).unwrap();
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
        ("external_directory", "allow"), ("read", "allow"), ("external_directory", "allow"), ("read", "allow"), ("question", "deny"), ("stampede_chat_epic", "deny"),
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

fn calls_of(server: &Server, name: &str) -> Vec<Value> {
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
    assert_eq!(tools, ["list_rigs", "delegate_to_rig", "ask_questions", "stage_command", "read_terminal", "render_html", "render_media", "pr_review", "epic"]);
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
    assert_eq!(denied, ["question", "stampede_chat_list_rigs", "stampede_chat_delegate_to_rig", "stampede_chat_render_html", "stampede_chat_epic"]);
    assert_eq!(refusal(&calls_of(&server, "render_html")[0]), ("This tool is turned off for this Rig.", true));
    assert_eq!(refusal(&calls_of(&server, "list_rigs")[0]), ("This tool is turned off for this Rig.", true));
    assert_eq!(refusal(&calls_of(&server, "epic")[0]), ("this Chat has no part in a Run", true));
    let instructions = instructions(&server, &session(&server, &chat));
    assert!(instructions.contains("render_media") && !instructions.contains("render_html"), "{instructions}");
    assert!(instructions.contains(chat["id"].as_str().unwrap()), "{instructions}");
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
    let ticket = cli.ok(&repo, &["ticket", "work/1"], "");
    assert!(ticket.contains("Status: skipped") && ticket.contains("Chose the shorter path."), "{ticket}");
    assert_eq!(rules(&server, None).into_iter().filter(|(_, effect)| effect == "deny").map(|(action, _)| action).collect::<Vec<_>>(), ["question"]);
    let instructions = instructions(&server, epic[0]["session"].as_str().unwrap());
    assert!(instructions.ends_with(&format!("Your `epic` tool's actions: {}", include_str!("../src/templates/tools/epic_ticket.md").trim_end())), "{instructions}");
}
