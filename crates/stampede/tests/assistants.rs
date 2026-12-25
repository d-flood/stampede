use crate::common;

use std::{fs, path::Path, time::Duration};

use common::{Server, control, leftovers, next, next_control};
use serde_json::{Value, json};
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

const CLAUDE: &str = r#"
[[rig]]
name = "claude"
agent = "claude-code"
command = "claude"
env = { STAMPEDE_FAKE_FIXTURE = "simple-turn" }
"#;

const CODEX: &str = r#"
[[rig]]
name = "codex"
agent = "codex"
command = "codex"
"#;

const SIBLING: &str = r#"
[[rig]]
name = "other codex"
agent = "codex"
command = "codex"
"#;

const QUIZ: &str = r#"
[[rig]]
name = "quiz"
agent = "claude-code"
command = "claude"
env = { STAMPEDE_FAKE_FIXTURE = "artifact" }
"#;

const SESSION: &str = "5678b8c0-71a1-4040-8ccc-e6bcaf84f90e";
const GREET: &str = "Greet the reader in one short sentence with one word in **bold**. Use no names and no tools.";
const PLAN: &str = "Plan my week.";

#[tokio::test]
async fn two_devices_share_one_home_whose_threads_keep_their_own_chats() {
    let config = format!("{CLAUDE}{QUIZ}");
    let mut server = Server::with_config("assistants", &config).await;
    let (mut laptop, hello) = connect(server.port, "laptop").await;
    let (mut phone, _) = connect(server.port, "phone").await;
    assert_eq!(hello["assistants"], json!([]));

    let enable = json!({ "type": "assistant.enable", "rig": "claude" });
    tokio::join!(control(&mut laptop, enable.clone()), control(&mut phone, enable));
    let home = changed(&mut laptop, |_| true).await;
    assert_eq!(changed(&mut phone, |_| true).await, home);
    assert_eq!((&home["scope"], &home["defaultRig"], home["threads"].as_array().unwrap().len()), (&json!("home"), &json!("claude"), 1));

    let general = home["threads"][0]["id"].clone();
    let open = json!({ "type": "thread.open", "threadId": general });
    tokio::join!(control(&mut laptop, open.clone()), control(&mut phone, open));
    let general_chat = bound(&mut laptop, &general).await;
    assert_eq!(bound(&mut phone, &general).await, general_chat);

    control(&mut phone, json!({ "type": "thread.create", "assistantId": home["id"], "title": " Taxes " })).await;
    let taxes = next_control(&mut phone, "thread.created").await["threadId"].clone();
    control(&mut phone, json!({ "type": "thread.open", "threadId": taxes })).await;
    let taxes_chat = bound(&mut phone, &taxes).await;
    let (_, hello) = connect(server.port, "tablet").await;
    assert_eq!(hello["assistants"].as_array().unwrap().len(), 1);
    let chats = hello["chats"].as_array().unwrap();
    assert_eq!(chats.len(), 2, "{chats:?}");
    assert!(chats.iter().all(|chat| chat["dormant"] == true && chat["owner"] == json!({ "assistant": home["id"] })), "{chats:?}");
    assert!(!leftovers(server.root.path()).iter().any(|process| process.contains(&general_chat)));

    turn(&mut laptop, &general_chat, PLAN).await;

    for revision in [&home["revision"], &home["revision"]] {
        control(&mut phone, json!({ "type": "assistant.rig", "assistantId": home["id"], "rig": "quiz", "revision": revision })).await;
    }
    assert_eq!(next_control(&mut phone, "assistant.error").await["error"], "Another Device already changed this Rig.");
    turn(&mut phone, &taxes_chat, GREET).await;

    server.restart().await;
    let (mut laptop, hello) = connect(server.port, "laptop").await;
    let threads: Vec<_> = hello["assistants"][0]["threads"].as_array().unwrap().iter().map(|thread| (&thread["title"], &thread["chatId"])).collect();
    assert_eq!(threads, [(&json!("General"), &json!(general_chat)), (&json!("Taxes"), &json!(taxes_chat))]);
    let mut rigs: Vec<_> = hello["chats"].as_array().unwrap().iter().map(|chat| (&chat["id"], &chat["rig"])).collect();
    rigs.sort_by_key(|(_, rig)| rig.as_str());
    assert_eq!(rigs, [(&json!(general_chat), &json!("claude")), (&json!(taxes_chat), &json!("quiz"))]);
    assert_eq!(attach(&mut laptop, &general_chat).await[0]["text"], PLAN);
    assert_eq!(attach(&mut laptop, &taxes_chat).await[0]["text"], GREET);

    write_session(&server, &hello["chats"], &general_chat);
    control(&mut laptop, json!({ "type": "chat.close", "chatId": general_chat })).await;
    let reopened = timeout(Duration::from_secs(20), async {
        loop {
            control(&mut laptop, json!({ "type": "thread.open", "threadId": general })).await;
            // Opening the still closing Chat answers nothing.
            let Ok(message) = timeout(Duration::from_secs(1), next_control(&mut laptop, "assistants.changed")).await else { continue };
            let chat = message["assistants"][0]["threads"][0]["chatId"].as_str().unwrap_or(&general_chat);
            if chat != general_chat { break chat.to_owned(); }
        }
    }).await.expect("the Thread never reopened its Session");
    let (_, hello) = connect(server.port, "tablet").await;
    let chat = hello["chats"].as_array().unwrap().iter().find(|chat| chat["id"] == reopened).unwrap();
    assert_eq!((&chat["agentSession"], &chat["dormant"]), (&json!(SESSION), &json!(true)));
}

#[tokio::test]
async fn a_thread_whose_rig_is_gone_waits_for_another_instead_of_starting_its_sibling() {
    let server = Server::with_config("assistants-rig", &format!("{CLAUDE}{CODEX}{SIBLING}")).await;
    let (mut socket, _) = connect(server.port, "device").await;
    control(&mut socket, json!({ "type": "assistant.enable", "rig": "codex" })).await;
    let home = changed(&mut socket, |_| true).await;
    let general = home["threads"][0]["id"].clone();
    control(&mut socket, json!({ "type": "thread.open", "threadId": general })).await;
    let chat = bound(&mut socket, &general).await;
    attach(&mut socket, &chat).await;

    fs::write(server.root.path().join("config.toml"), format!("{CLAUDE}{SIBLING}")).unwrap();
    next_control(&mut socket, "config.changed").await;
    control(&mut socket, json!({ "type": "chat.send", "chatId": chat, "text": GREET })).await;
    let notice = next_control(&mut socket, "chat.item").await["item"]["text"].clone();
    assert_eq!(notice, "Couldn't start the Agent: The Rig codex is no longer configured. Choose another Rig.");

    control(&mut socket, json!({ "type": "assistant.rig", "assistantId": home["id"], "rig": "claude", "revision": home["revision"] })).await;
    let refitted = timeout(Duration::from_secs(10), async {
        loop {
            let chats = next_control(&mut socket, "chats.changed").await["chats"].clone();
            if chats[0]["rig"] == "claude" { break chats[0].clone(); }
        }
    }).await.expect("the Chat never took the chosen Rig");
    assert_eq!((&refitted["agent"], &refitted["dormant"], &refitted["queued"]), (&json!("claude-code"), &json!(true), &json!([GREET])));
}

async fn connect(port: u16, device: &str) -> (Socket, Value) {
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{port}/ws")).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": device })).await;
    let hello = next_control(&mut socket, "hello").await;
    (socket, hello)
}

/// The Host's Home once it changes to what `expected` accepts.
async fn changed(socket: &mut Socket, expected: impl Fn(&Value) -> bool) -> Value {
    timeout(Duration::from_secs(10), async {
        loop {
            let changed = next_control(socket, "assistants.changed").await;
            assert_eq!(changed["assistants"].as_array().unwrap().len(), 1, "{changed}");
            if expected(&changed["assistants"][0]) { break changed["assistants"][0].clone(); }
        }
    }).await.expect("Home never changed")
}

async fn bound(socket: &mut Socket, thread: &Value) -> String {
    let chat = |home: &Value| home["threads"].as_array().unwrap().iter().find(|other| other["id"] == *thread).and_then(|thread| thread["chatId"].as_str().map(str::to_owned));
    chat(&changed(socket, |home| chat(home).is_some()).await).unwrap()
}

async fn turn(socket: &mut Socket, chat_id: &str, text: &str) {
    control(socket, json!({ "type": "chat.send", "chatId": chat_id, "text": text })).await;
    timeout(Duration::from_secs(20), async {
        for status in ["working", "done"] {
            while { let message = next(socket).await; message["type"] != "chat.status" || message["chatId"] != chat_id || message["status"] != status } {}
        }
    }).await.expect("the turn never ended");
}

async fn attach(socket: &mut Socket, chat_id: &str) -> Vec<Value> {
    control(socket, json!({ "type": "chat.attach", "chatId": chat_id })).await;
    next_control(socket, "chat.items").await["items"].as_array().unwrap().clone()
}

/// Saves the history Claude Code would keep of a Chat's Session, which the fake doesn't.
fn write_session(server: &Server, chats: &Value, chat_id: &str) {
    let chat = chats.as_array().unwrap().iter().find(|chat| chat["id"] == chat_id).unwrap();
    let workspace = stampede::paths::canonicalize(Path::new(chat["cwd"].as_str().unwrap())).unwrap();
    let slug: String = workspace.to_str().unwrap().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let directory = server.root.path().join("home/.claude/projects").join(slug);
    fs::create_dir_all(&directory).unwrap();
    let entries = [
        json!({ "type": "user", "uuid": "prompt", "parentUuid": null, "sessionId": SESSION, "cwd": workspace, "message": { "role": "user", "content": PLAN } }),
        json!({ "type": "assistant", "uuid": "reply", "parentUuid": "prompt", "sessionId": SESSION, "cwd": workspace, "message": { "role": "assistant", "id": "reply", "content": [{ "type": "text", "text": "Hello" }] } }),
    ];
    fs::write(directory.join(format!("{SESSION}.jsonl")), entries.map(|entry| entry.to_string()).join("\n") + "\n").unwrap();
}
