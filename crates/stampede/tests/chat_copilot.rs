use crate::common;

use std::{fs, time::Duration};

use common::{Server, apply, chat_turn, close_chat, control, next, next_control};
use serde_json::{Value, json};
use tokio::{net::TcpStream, time::{sleep, timeout}};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn device(port: u16) -> Socket {
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{port}/ws")).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "usage-watcher" })).await;
    next_control(&mut socket, "hello").await;
    socket
}

async fn billing_usage(socket: &mut Socket) -> Value {
    timeout(Duration::from_secs(10), async {
        loop {
            let message = next_control(socket, "usage.changed").await;
            if let Some(reading) = message["readings"].as_array().unwrap().iter().find(|reading| reading["agent"] == "copilot" && reading["window"] == "monthly") {
                return reading.clone();
            }
        }
    }).await.expect("Copilot billing usage never arrived")
}

async fn session_cost(socket: &mut Socket, chat_id: &Value, amount: Option<f64>) -> Value {
    timeout(Duration::from_secs(10), async {
        loop {
            let message = next_control(socket, "usage.changed").await;
            if message["readings"].as_array().unwrap().iter().any(|reading| reading["chatId"] == *chat_id && reading["window"] == "session" && reading["consumption"]["amount"].as_f64() == amount) {
                return message;
            }
        }
    }).await.expect("Copilot session cost never arrived")
}

#[tokio::test]
async fn copilot_distinguishes_unavailable_and_partial_session_costs() {
    for fixture in ["cost-unavailable", "usage-partial"] {
        let (server, mut socket, chat) = launch(fixture, "default").await;
        chat_turn(&mut socket, chat["id"].as_str().unwrap(), &chat["status"], "Use tools").await;
        let mut watcher = device(server.port).await;
        let report = session_cost(&mut watcher, &chat["id"], if fixture == "cost-unavailable" { Some(1.0) } else { Some(2.5) }).await;
        let reading = report["readings"].as_array().unwrap().iter().find(|reading| reading["chatId"] == chat["id"]).unwrap();
        if fixture == "usage-partial" { assert_eq!(reading["partial"], true); }
        else { assert_eq!(reading["consumption"]["unit"], "requests"); }
    }
}

#[tokio::test]
async fn copilot_restores_individual_session_costs_without_monthly_usage() {
    let (mut server, mut socket, first) = launch("usage-missing", "default").await;
    control(&mut socket, json!({ "type": "chat.create", "projectId": first["owner"]["project"], "rig": "Copilot" })).await;
    let second = next_control(&mut socket, "chat.created").await["chat"].clone();
    control(&mut socket, json!({ "type": "chat.attach", "chatId": second["id"] })).await;
    next_control(&mut socket, "chat.items").await;
    let mut watcher = device(server.port).await;
    session_cost(&mut watcher, &second["id"], Some(0.0)).await;
    for chat in [&first, &second] {
        chat_turn(&mut socket, chat["id"].as_str().unwrap(), &chat["status"], "Use tools").await;
        let report = session_cost(&mut watcher, &chat["id"], Some(2.5)).await;
        let cost = report["readings"].as_array().unwrap().iter().find(|reading| reading["chatId"] == chat["id"]).unwrap();
        assert_eq!(cost["consumption"]["unit"], "credits");
        assert!(cost.get("used").is_none());
    }
    let mut late = device(server.port).await;
    let report = session_cost(&mut late, &second["id"], Some(2.5)).await;
    let costs: Vec<_> = report["readings"].as_array().unwrap().iter().filter(|reading| reading["window"] == "session").collect();
    assert_eq!(costs.len(), 2);
    assert_eq!(costs.iter().map(|reading| reading["consumption"]["amount"].as_f64().unwrap()).sum::<f64>(), 5.0);
    control(&mut socket, json!({ "type": "chat.close", "chatId": first["id"] })).await;
    timeout(Duration::from_secs(10), async {
        loop {
            let message = next_control(&mut socket, "chats.changed").await;
            if message["chats"].as_array().unwrap().iter().all(|chat| chat["id"] != first["id"]) { break; }
        }
    }).await.unwrap();
    let report = session_cost(&mut device(server.port).await, &first["id"], Some(2.5)).await;
    assert!(report["readings"].as_array().unwrap().iter().any(|reading| reading["chatId"] == second["id"] && reading["consumption"]["amount"] == 2.5));
    server.restart().await;
    session_cost(&mut device(server.port).await, &second["id"], Some(2.5)).await;
}

#[tokio::test]
async fn copilot_reads_closed_session_costs_without_opening_a_chat_or_counting_snapshots_twice() {
    let config = "[[rig]]\nname = 'Copilot'\nagent = 'copilot'\nenv = { STAMPEDE_FAKE_FIXTURE = 'historical-cost' }\n";

    let server = Server::with_env("copilot-history", config, Vec::new()).await;
    let mut watcher = device(server.port).await;
    let report = timeout(Duration::from_secs(10), async {
        loop {
            let message = next_control(&mut watcher, "usage.changed").await;
            if message["readings"].as_array().unwrap().iter().any(|reading| reading["consumption"]["amount"] == 3.4324) { break message; }
        }
    }).await.expect("closed session cost never arrived");
    let sessions: Vec<_> = report["readings"].as_array().unwrap().iter().filter(|reading| reading["window"] == "session").collect();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["sessionId"], "closed-copilot-session");
    assert_eq!(sessions[0]["consumption"]["unit"], "credits");
    assert!(!received(&server).iter().any(|message| message["method"] == "session.resume" || message["method"] == "session.send"));
}

#[tokio::test]
async fn copilot_polls_billing_period_consumption_without_a_model_call() {
    for fixture in ["simple-turn", "usage-zero", "usage-requests", "usage-unavailable", "usage-missing"] {
        let config = format!("[[rig]]\nname = 'Copilot'\nagent = 'copilot'\nenv = {{ STAMPEDE_FAKE_FIXTURE = '{fixture}' }}\n");

        let server = Server::with_env("copilot-usage", &config, Vec::new()).await;
        let mut socket = device(server.port).await;
        let reading = billing_usage(&mut socket).await;
        assert_eq!(reading["window"], "monthly");
        assert!(reading.get("used").is_none());
        if fixture == "usage-unavailable" || fixture == "usage-missing" {
            assert!(reading.get("consumption").is_none());
        } else {
            assert_eq!(reading["consumption"], json!({ "amount": if fixture == "usage-zero" { 0.0 } else { 1234.5 }, "unit": if fixture == "usage-requests" { "requests" } else { "credits" } }));
        }
        if fixture != "usage-missing" {
            assert_eq!(reading["startsAt"], 1790812800000_u64);
            assert_eq!(reading["resetsAt"], 1793491200000_u64);
        }
        let calls = received(&server);
        assert!(calls.iter().any(|call| call["method"] == "session.quota.refresh"));
        assert!(!calls.iter().any(|call| call["method"] == "session.send"));
    }
}

#[tokio::test]
async fn copilot_reports_tool_results_context_and_billing_to_devices() {
    let (server, mut socket, chat) = launch("tools", "default").await;
    let mut watcher = device(server.port).await;
    assert_eq!(billing_usage(&mut watcher).await["consumption"]["amount"], 1234.5);
    let (_, transcript) = chat_turn(&mut socket, chat["id"].as_str().unwrap(), &chat["status"], "Use tools").await;
    let mut expected = json!({ "kind": "command", "command": "git status", "status": "ok", "output": "clean" });
    if cfg!(windows) { expected["powershell"] = json!(true); }
    assert_eq!(transcript[1], expected);
    assert_eq!(transcript[2]["kind"], "edit");
    assert_eq!(transcript[2]["path"], "file.txt");
    assert_eq!(transcript[2]["added"], 1);
    assert_eq!(transcript[2]["removed"], 1);
    let record: Value = serde_json::from_slice(&fs::read(server.root.path().join(format!("data/chats/{}.json", chat["id"].as_str().unwrap()))).unwrap()).unwrap();
    assert_eq!(record["tokens"], json!({ "input": 120, "output": 25 }));
    assert_eq!(record["context"], json!({ "used": 145, "window": 200000 }));

    let updated = timeout(Duration::from_secs(10), async {
        loop {
            let reading = billing_usage(&mut watcher).await;
            if reading["consumption"]["amount"] == 1250.75 { break reading; }
        }
    }).await.unwrap();
    assert_eq!(updated["consumption"], json!({ "amount": 1250.75, "unit": "credits" }));
    assert_eq!(updated["window"], "monthly");
    assert_eq!(updated["resetsAt"], 1793491200000_u64);
    let mut retained = billing_usage(&mut device(server.port).await).await;
    assert!(retained["readAt"].as_u64().unwrap() >= updated["readAt"].as_u64().unwrap());
    retained["readAt"] = updated["readAt"].clone();
    assert_eq!(retained, updated);
    close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await;
}

async fn launch(fixture: &str, mode: &str) -> (Server, Socket, Value) {
    let mut config = format!("[[rig]]\nname = 'Copilot'\nagent = 'copilot'\nmode = '{mode}'\nenv = {{ STAMPEDE_FAKE_FIXTURE = '{fixture}' }}\n");
    if fixture == "fusion" { config.push_str("model = 'fusion'\neffort = 'high'\n"); }

    let server = Server::with_env("copilot", &config, Vec::new()).await;
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
    next_control(&mut socket, "hello").await;
    control(&mut socket, json!({ "type": "project.open", "path": "~" })).await;
    let project = next_control(&mut socket, "project.opened").await["projectId"].clone();
    control(&mut socket, json!({ "type": "chat.create", "projectId": project, "rig": "Copilot" })).await;
    let chat = timeout(Duration::from_secs(20), next_control(&mut socket, "chat.created")).await.expect("Copilot chat was not created")["chat"].clone();
    assert_eq!(chat["agent"], "copilot");
    control(&mut socket, json!({ "type": "chat.attach", "chatId": chat["id"] })).await;
    next_control(&mut socket, "chat.items").await;
    (server, socket, chat)
}

fn received(server: &Server) -> Vec<Value> {
    fs::read_to_string(server.root.path().join("copilot/received.jsonl")).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

async fn done(socket: &mut Socket) {
    timeout(Duration::from_secs(10), async {
        loop {
            let message = next(socket).await;
            if message["type"] == "chat.status" && message["status"] == "done" { break; }
        }
    }).await.unwrap();
}

async fn items(socket: &mut Socket, chat: &Value) -> Value {
    control(socket, json!({ "type": "chat.attach", "chatId": chat["id"] })).await;
    let mut attached = next_control(socket, "chat.items").await;
    let mut requests = Vec::new();
    loop {
        let message = next(socket).await;
        match message["type"].as_str() {
            Some("chat.request") => requests.push(message["request"].clone()),
            Some("chat.capabilities") => break,
            _ => {},
        }
    }
    attached["requests"] = json!(requests);
    attached
}

#[tokio::test]
async fn copilot_streams_using_existing_cli_auth_and_closes_its_process() {
    let (server, mut socket, chat) = launch("simple-turn", "default").await;
    let id = chat["id"].as_str().unwrap();
    let (statuses, transcript) = chat_turn(&mut socket, id, &chat["status"], "Hello").await;
    assert_eq!(statuses, ["done", "working", "done"]);
    assert_eq!(transcript, [
        json!({ "kind": "user", "text": "Hello", "images": 0 }),
        json!({ "kind": "text", "text": "Welcome—**glad** you’re here.", "streaming": false, "phase": "final" }),
    ]);
    assert_eq!(items(&mut socket, &chat).await["items"], json!(transcript));
    close_chat(&mut socket, server.root.path(), id).await;
    let received = received(&server);
    let create = received.iter().find(|message| message["method"] == "session.create" && message["params"]["events"]["streaming"] == true).unwrap();
    assert_eq!(create["params"]["events"]["streaming"], true);
    assert_eq!(create["params"]["permissions"]["request"], true);
    assert_eq!(create["params"]["workingDirectory"], stampede::paths::canonicalize(server.root.path().join("home")).unwrap().display().to_string());
    assert!(create["params"]["mcp"]["servers"].is_object());
    assert!(create["params"]["systemMessage"]["content"].as_str().unwrap().contains(".stampede/artifacts/"));
    assert_eq!(create["params"]["tools"]["excludedTools"], json!(["ask_user"]));
    assert!(received.iter().any(|message| message["method"] == "session.detach"));
}

#[tokio::test]
async fn copilot_permissions_wait_for_allow_or_deny() {
    for allow in [true, false] {
        let (server, mut socket, chat) = launch("approval", "default").await;
        control(&mut socket, json!({ "type": "chat.send", "chatId": chat["id"], "text": "Check git" })).await;
        let request = next_control(&mut socket, "chat.request").await["request"].clone();
        assert_eq!(request["kind"], "command");
        assert_eq!(request["allowRules"], false);
        assert_eq!(request["words"], if cfg!(windows) { json!([["git status"]]) } else { json!([["git", "status"]]) });
        control(&mut socket, json!({ "type": "chat.answer", "chatId": chat["id"], "requestId": request["id"], "answer": { "allow": allow } })).await;
        done(&mut socket).await;
        let transcript = items(&mut socket, &chat).await;
        assert_eq!(transcript["requests"], json!([]));
        assert_eq!(transcript["items"][1]["status"], if allow { "ok" } else { "failed" });
        assert_eq!(transcript["items"][2]["text"], if allow { "Approved." } else { "Denied." });
        close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await;
    }
}

#[tokio::test]
async fn copilot_full_access_applies_the_selected_permission_policy() {
    let (server, mut socket, chat) = launch("approval", "full-access").await;
    let (_, transcript) = chat_turn(&mut socket, chat["id"].as_str().unwrap(), &chat["status"], "Check git").await;
    assert_eq!(transcript[1]["status"], "ok");
    assert_eq!(transcript[2]["text"], "Approved.");
    close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await;
}

#[tokio::test]
async fn copilot_stops_unfinished_shells_when_restoring_history() {
    let (mut server, mut socket, chat) = launch("approval", "default").await;
    control(&mut socket, json!({ "type": "chat.send", "chatId": chat["id"], "text": "Check git" })).await;
    next_control(&mut socket, "chat.request").await;
    timeout(Duration::from_secs(10), async {
        while items(&mut socket, &chat).await["items"][1]["status"] != "running" {
            sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("the unfinished shell never appeared");
    server.restart().await;
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
    next_control(&mut socket, "hello").await;
    let restored = items(&mut socket, &chat).await;
    assert_eq!(restored["items"][1]["command"], "git status");
    assert_eq!(restored["items"][1]["status"], "failed");
    close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await;
}

#[tokio::test]
async fn copilot_restores_history_after_a_server_restart() {
    let (mut server, mut socket, chat) = launch("simple-turn", "default").await;
    let (_, transcript) = chat_turn(&mut socket, chat["id"].as_str().unwrap(), &chat["status"], "Hello").await;
    server.restart().await;
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
    next_control(&mut socket, "hello").await;
    assert_eq!(items(&mut socket, &chat).await["items"], json!(transcript));
    control(&mut socket, json!({ "type": "chat.send", "chatId": chat["id"], "text": "Again" })).await;
    done(&mut socket).await;
    assert_eq!(items(&mut socket, &chat).await["items"].as_array().unwrap().len(), 4);
    assert!(received(&server).iter().any(|message| message["method"] == "session.resume"));
    close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await;
}

#[tokio::test]
async fn copilot_interrupts_streaming_and_pending_permissions() {
    for fixture in ["interrupt", "approval"] {
        let (server, mut socket, chat) = launch(fixture, "default").await;
        control(&mut socket, json!({ "type": "chat.send", "chatId": chat["id"], "text": "Work" })).await;
        if fixture == "approval" { next_control(&mut socket, "chat.request").await; }
        else {
            let mut items = Vec::new();
            timeout(Duration::from_secs(10), async {
                while !items.iter().any(|item: &Value| item["text"] == "Still working") {
                    let message = next(&mut socket).await;
                    if matches!(message["type"].as_str(), Some("chat.item" | "chat.append")) { apply(&mut items, &message); }
                }
            }).await.unwrap();
        }
        control(&mut socket, json!({ "type": "chat.interrupt", "chatId": chat["id"] })).await;
        timeout(Duration::from_secs(10), async {
            let mut interrupted = false;
            loop {
                let message = next(&mut socket).await;
                if message["chatId"] != chat["id"] { continue; }
                interrupted |= message["type"] == "chat.item" && message["item"]["notice"] == "interrupted";
                if message["type"] == "chat.status" && message["status"] == "done" {
                    assert!(interrupted, "{fixture}: done arrived before the interruption notice");
                    break;
                }
            }
        }).await.unwrap();
        let transcript = items(&mut socket, &chat).await;
        assert_eq!(transcript["requests"], json!([]));
        let notices = transcript["items"].as_array().unwrap().iter().filter(|item| item["notice"] == "interrupted");
        assert_eq!(notices.count(), 1, "{fixture}: {}", transcript["items"]);
        close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await;
    }
}

#[tokio::test]
async fn copilot_shows_a_message_after_the_ones_a_stop_dropped() {
    let (server, mut socket, chat) = launch("interrupt", "default").await;
    for text in ["First", "Second"] {
        control(&mut socket, json!({ "type": "chat.send", "chatId": chat["id"], "text": text })).await;
    }
    let sends = || received(&server).iter().filter(|message| message["method"] == "session.send").count();
    timeout(Duration::from_secs(10), async { while !server.root.path().join("copilot/received.jsonl").exists() || sends() < 2 { sleep(Duration::from_millis(20)).await; } }).await.unwrap();
    control(&mut socket, json!({ "type": "chat.interrupt", "chatId": chat["id"] })).await;
    done(&mut socket).await;
    control(&mut socket, json!({ "type": "chat.send", "chatId": chat["id"], "text": "Third" })).await;
    timeout(Duration::from_secs(10), async { while next_control(&mut socket, "chat.item").await["item"]["text"] != "Third" {} }).await.unwrap();
    let transcript = items(&mut socket, &chat).await;
    let at = |matches: &dyn Fn(&Value) -> bool| transcript["items"].as_array().unwrap().iter().position(matches).expect("missing transcript item");
    assert!(at(&|item| item["text"] == "Third") > at(&|item| item["notice"] == "interrupted"), "{transcript}");
    close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await;
}

#[tokio::test]
async fn copilot_sends_images_and_reports_missing_login() {
    let (mut server, mut socket, chat) = launch("simple-turn", "default").await;
    let image = json!({ "mediaType": "image/png", "data": "aW1hZ2U=" });
    control(&mut socket, json!({ "type": "chat.send", "chatId": chat["id"], "text": "Describe", "images": [image] })).await;
    done(&mut socket).await;
    let sent = received(&server).into_iter().find(|message| message["method"] == "session.send").unwrap();
    assert_eq!(sent["params"]["attachments"][0]["type"], "blob");
    assert_eq!(sent["params"]["attachments"][0]["mimeType"], "image/png");
    let transcript = items(&mut socket, &chat).await;
    assert_eq!(transcript["items"][0]["images"], 1);
    let url = transcript["items"][0]["imageUrls"][0].as_str().unwrap();
    let response = reqwest::get(format!("http://127.0.0.1:{}{url}", server.port)).await.unwrap();
    assert_eq!(response.headers()["content-type"], "image/png");
    assert_eq!(response.bytes().await.unwrap().as_ref(), b"image");
    close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await;
    let config_path = server.root.path().join("config.toml");
    let config = fs::read_to_string(&config_path).unwrap().replace("simple-turn", "unauthenticated");
    fs::write(config_path, config).unwrap();
    server.restart().await;
    let response = reqwest::Client::new().get(format!("http://127.0.0.1:{}/api/rigs/options?agent=copilot&rig=Copilot", server.port)).send().await.unwrap();
    assert_eq!(response.status(), 502);
    assert!(response.text().await.unwrap().contains("copilot login"));
}

#[tokio::test]
async fn copilot_questions_return_the_user_selection() {
    let (server, mut socket, chat) = launch("question", "default").await;
    control(&mut socket, json!({ "type": "chat.send", "chatId": chat["id"], "text": "Choose a format" })).await;
    let request = timeout(Duration::from_secs(10), next_control(&mut socket, "chat.request")).await.unwrap()["request"].clone();
    assert_eq!(request["questions"][0]["question"], "Which format?");
    control(&mut socket, json!({ "type": "chat.answer", "chatId": chat["id"], "requestId": request["id"], "answer": { "answers": [["CSV"]] } })).await;
    done(&mut socket).await;
    assert_eq!(items(&mut socket, &chat).await["items"][1]["text"], "Selected format.");
    let answer = received(&server).into_iter().find(|message| message["id"] == 900001).unwrap();
    assert_eq!(answer["result"], json!({ "answer": "CSV", "wasFreeform": false }));
    close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await;
}

#[tokio::test]
async fn copilot_lists_models_and_saved_sessions() {
    let (mut server, mut socket, chat) = launch("sessions", "default").await;
    let response = reqwest::Client::new().get(format!("http://127.0.0.1:{}/api/rigs/options?agent=copilot&rig=Copilot", server.port)).send().await.unwrap();
    assert!(response.status().is_success(), "{}", response.text().await.unwrap());
    let response: Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
    assert_eq!(response["models"][0]["value"], "claude-sonnet-4.6");
    assert_eq!(response["models"][0]["efforts"], json!(["low", "medium", "high"]));
    assert_eq!(response["settings"]["model"], "claude-sonnet-4.6");
    control(&mut socket, json!({ "type": "sessions.list", "projectId": chat["owner"]["project"] })).await;
    let sessions = timeout(Duration::from_secs(15), async {
        loop {
            let listed = next_control(&mut socket, "sessions.listed").await["sessions"].clone();
            if listed.as_array().unwrap().iter().any(|row| row["key"]["agent"] == "copilot") { break listed; }
        }
    }).await.unwrap();
    let saved = sessions.as_array().unwrap().iter().find(|session| session["key"]["agent"] == "copilot").unwrap();
    assert_eq!(saved["key"]["sessionId"], "saved-copilot-session");
    assert_eq!(saved["title"], "A saved Copilot conversation");
    assert_eq!(saved["updatedAt"], 1792411200000_u64);
    assert_eq!(saved["key"]["store"], json!(stampede::paths::canonicalize(server.root.path().join("home")).unwrap().join(".copilot")));
    control(&mut socket, json!({ "type": "sessions.search", "searchId": "copilot-reply", "projectId": chat["owner"]["project"], "query": "narwhal" })).await;
    let found = timeout(Duration::from_secs(15), async {
        loop {
            let message = next_control(&mut socket, "sessions.found").await;
            if message["searchId"] == "copilot-reply" && !message["results"].as_array().unwrap().is_empty() { break message; }
        }
    }).await.unwrap();
    assert_eq!(found["results"][0]["key"], saved["key"]);
    let calls = received(&server);
    assert!(calls.iter().any(|call| call["method"] == "sessions.list" && call["params"]["filter"].is_null()));
    assert!(!calls.iter().any(|call| call["method"] == "session.resume" || call["method"] == "session.send"));
    close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await;
    let home = server.root.path().join("home");
    let histories = home.join(".claude/projects").join(home.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect::<String>());
    fs::create_dir_all(&histories).unwrap();
    fs::write(histories.join("healthy.jsonl"), json!({ "type": "user", "uuid": "prompt", "cwd": home, "message": { "role": "user", "content": "A Claude narwhal" } }).to_string() + "\n").unwrap();
    fs::write(server.root.path().join("config.toml"), "[[rig]]\nname = 'Copilot'\nagent = 'copilot'\nenv = { COPILOT_CLI_PATH = '/nonexistent/copilot' }\n").unwrap();
    server.restart().await;
    let mut socket = device(server.port).await;
    control(&mut socket, json!({ "type": "sessions.search", "searchId": "stale-copilot", "projectId": chat["owner"]["project"], "query": "narwhal" })).await;
    let found = timeout(Duration::from_secs(15), async {
        loop {
            let message = next_control(&mut socket, "sessions.found").await;
            if message["searchId"] == "stale-copilot" && message["coverage"]["stale"] == json!(["copilot"]) && message["results"].as_array().unwrap().len() == 2 { break message; }
        }
    }).await.unwrap();
    assert!(found["results"].as_array().unwrap().iter().any(|row| row["key"] == saved["key"]));
    assert!(found["results"].as_array().unwrap().iter().any(|row| row["key"]["agent"] == "claude-code"));
}

#[tokio::test]
async fn copilot_settings_compaction_and_rewind_use_sdk_operations() {
    let (server, mut socket, chat) = launch("simple-turn", "default").await;
    let id = chat["id"].as_str().unwrap();
    timeout(Duration::from_secs(10), async {
        loop {
            let message = next_control(&mut socket, "chat.capabilities").await;
            if message["chatId"] == chat["id"] && !message["capabilities"]["models"].as_array().unwrap().is_empty() { break; }
        }
    }).await.expect("Copilot capabilities never arrived");
    chat_turn(&mut socket, id, &chat["status"], "Hello").await;
    control(&mut socket, json!({ "type": "chat.run", "chatId": id, "command": "effort", "value": "high" })).await;
    timeout(Duration::from_secs(10), async {
        loop {
            let message = next(&mut socket).await;
            if message["type"] == "chat.settings" && message["settings"]["effort"] == "high" { break; }
        }
    }).await.unwrap();
    control(&mut socket, json!({ "type": "chat.run", "chatId": id, "command": "compact" })).await;
    timeout(Duration::from_secs(10), async { while next(&mut socket).await["item"]["notice"] != "compacted" {} }).await.unwrap();
    let meters = timeout(Duration::from_secs(10), next_control(&mut socket, "chat.meters")).await.unwrap();
    assert_eq!(meters["context"], json!({ "used": 60, "window": 200000 }));
    control(&mut socket, json!({ "type": "chat.run", "chatId": id, "command": "rewind", "value": 0 })).await;
    timeout(Duration::from_secs(10), async {
        loop {
            let message = next(&mut socket).await;
            if message["chatId"] != id { continue; }
            if message["item"]["notice"] == "rewound" || message["items"][0]["notice"] == "rewound" { break; }
        }
    }).await.expect("Copilot did not announce the rewind");
    let rewound = items(&mut socket, &chat).await["items"].clone();
    assert_eq!(rewound.as_array().unwrap().len(), 1, "{rewound}");
    assert_eq!(rewound[0]["notice"], "rewound");
    control(&mut socket, json!({ "type": "chat.send", "chatId": id, "text": "Again" })).await;
    timeout(Duration::from_secs(10), async {
        let mut working = false;
        loop {
            let message = next(&mut socket).await;
            if message["type"] != "chat.status" { continue; }
            if message["status"] == "working" { working = true; } else if working && message["status"] == "done" { break; }
        }
    }).await.expect("the attach snapshot's status is not the end of the new turn");
    close_chat(&mut socket, server.root.path(), id).await;
}

#[tokio::test]
async fn copilot_uses_the_fresh_session_catalog_in_rigs_and_chat_models() {
    let (server, mut socket, chat) = launch("simple-turn", "default").await;
    let capabilities = timeout(Duration::from_secs(10), async {
        loop {
            let message = next_control(&mut socket, "chat.capabilities").await;
            if message["chatId"] == chat["id"] && !message["capabilities"]["models"].as_array().unwrap().is_empty() {
                break message["capabilities"].clone();
            }
        }
    }).await.expect("Copilot capabilities never arrived");
    let response = reqwest::Client::new().get(format!("http://127.0.0.1:{}/api/rigs/options?agent=copilot&rig=Copilot", server.port)).send().await.unwrap();
    let response: Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
    let models: Vec<&Value> = response["models"].as_array().unwrap().iter().map(|model| &model["value"]).collect();
    assert_eq!(models, [&json!("claude-sonnet-4.6"), &json!("gemini-3.8-flash")]);
    assert_eq!(response["models"][1]["efforts"], json!(["low", "high"]));
    assert_eq!(capabilities["models"], json!([
        { "value": "claude-sonnet-4.6", "label": "Claude Sonnet 4.6" },
        { "value": "gemini-3.8-flash", "label": "Gemini 3.8 Flash" }
    ]));
    close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await;
}

#[tokio::test]
async fn copilot_fusion_discovers_routes_and_preserves_the_selected_tier() {
    let (mut server, mut socket, chat) = launch("fusion", "default").await;
    let id = chat["id"].as_str().unwrap();
    let capabilities = timeout(Duration::from_secs(10), async {
        loop {
            let message = next_control(&mut socket, "chat.capabilities").await;
            if message["capabilities"]["ready"] == true { break message["capabilities"].clone(); }
        }
    }).await.unwrap();
    assert_eq!(capabilities["efforts"], json!(["standard", "high", "max"]));
    let options = reqwest::Client::new().get(format!("http://127.0.0.1:{}/api/rigs/options?agent=copilot&rig=Copilot", server.port)).send().await.unwrap();
    let options: Value = serde_json::from_str(&options.text().await.unwrap()).unwrap();
    let fusion = options["models"].as_array().unwrap().iter().find(|model| model["value"] == "fusion").unwrap();
    assert_eq!(fusion["efforts"], json!(["standard", "high", "max"]));
    assert_eq!(options["settings"]["model"], "fusion");
    assert_eq!(options["settings"]["effort"], "high");
    assert!(received(&server).iter().any(|call| call["method"] == "session.create" && call["params"]["model"] == "auto" && call["params"]["github"]["capi"]["autoTier"] == "high-alternative" && call["params"]["inference"]["reasoningEffort"].is_null()));
    control(&mut socket, json!({ "type": "chat.run", "chatId": id, "command": "effort", "value": "standard" })).await;
    timeout(Duration::from_secs(10), async {
        loop {
            let message = next_control(&mut socket, "chat.settings").await;
            if message["settings"]["effort"] == "standard" {
                assert_eq!(message["settings"]["model"], "fusion");
                assert_eq!(message["settings"]["pending"], json!(["effort"]));
                break;
            }
        }
    }).await.unwrap();
    control(&mut socket, json!({ "type": "chat.send", "chatId": id, "text": "Hello" })).await;
    timeout(Duration::from_secs(10), async {
        loop {
            let message = next_control(&mut socket, "chat.settings").await;
            if message["settings"]["effort"] == "standard" && message["settings"]["pending"].is_null() {
                assert_eq!(message["settings"]["model"], "fusion");
                break;
            }
        }
    }).await.unwrap();
    done(&mut socket).await;
    assert!(received(&server).iter().any(|call| call["method"] == "session.model.switchTo" && call["params"]["modelId"] == "auto" && call["params"]["autoTier"] == "balance" && call["params"]["reasoningEffort"].is_null()));
    control(&mut socket, json!({ "type": "chat.run", "chatId": id, "command": "effort", "value": "max" })).await;
    timeout(Duration::from_secs(10), async {
        while next_control(&mut socket, "chat.settings").await["settings"]["effort"] != "max" {}
    }).await.unwrap();
    control(&mut socket, json!({ "type": "chat.send", "chatId": id, "text": "Try Max" })).await;
    timeout(Duration::from_secs(10), async {
        loop {
            let message = next_control(&mut socket, "chat.settings").await;
            if message["settings"]["effort"] == "standard" && message["settings"]["pending"].is_null() { break; }
        }
    }).await.unwrap();
    done(&mut socket).await;
    server.restart().await;
    let mut socket = device(server.port).await;
    let restored = items(&mut socket, &chat).await;
    assert!(!restored["items"].as_array().unwrap().is_empty());
    assert!(received(&server).iter().any(|call| call["method"] == "session.resume" && call["params"]["model"] == "auto" && call["params"]["github"]["capi"]["autoTier"] == "balance"));
    close_chat(&mut socket, server.root.path(), id).await;
}
