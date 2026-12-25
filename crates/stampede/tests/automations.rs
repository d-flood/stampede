use crate::common;

use std::{fs, path::Path, process::Stdio, time::Duration};

use common::{Server, close_chat, control, next, next_control, pushed, subscribe};
use serde_json::{Value, json};
use tokio::{io::AsyncWriteExt, net::TcpStream, process::Command, time::{sleep, timeout}};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

const CONFIG: &str = r#"
[[rig]]
name = "claude"
agent = "claude-code"
command = "claude"
env = { STAMPEDE_FAKE_FIXTURE = "reminder" }
"#;

const MINUTE: i64 = 60_000;
/// 9:00 on January 7, 2030 in New York.
const NINE: i64 = 1_894_024_800_000;
const CHANGED: &str = "This Automation changed since you last saw it. Review it again.";

#[tokio::test]
async fn a_reminder_approved_twice_fires_once_after_its_chat_closes_and_the_host_restarts() {
    let mut server = start("reminder", NINE - 60 * MINUTE).await;
    let mut pushes = subscribe(&server, &["away"]).await;
    let (mut laptop, hello) = connect(&server, "laptop").await;
    let (mut phone, _) = connect(&server, "phone").await;
    assert_eq!((&hello["assistants"], &hello["automations"]), (&json!([]), &json!({ "paused": false, "automations": [] })));
    let (project, chat) = open_chat(&mut laptop).await;

    control(&mut laptop, json!({ "type": "chat.send", "chatId": chat, "text": "Remind me to water the ferns." })).await;
    let proposed = listed(&mut laptop, |listed| listed["automations"] != json!([])).await;
    assert_eq!(listed(&mut phone, |listed| listed["automations"] != json!([])).await, proposed);
    let reminder = &proposed["automations"][0];
    assert_eq!((&reminder["status"], &reminder["revision"], &reminder["project"]["id"], &reminder["origin"]["chatId"]), (&json!("proposed"), &json!(1), &project, &json!(chat)));
    assert_eq!(reminder["trigger"], json!({ "kind": "once", "at": NINE, "zone": "America/New_York" }));
    let id = reminder["id"].as_str().unwrap();
    timeout(Duration::from_secs(20), async {
        while { let message = next(&mut laptop).await; message["type"] != "chat.status" || message["status"] != "done" } {}
    }).await.expect("the proposing turn never ended");
    control(&mut laptop, json!({ "type": "chat.attach", "chatId": chat })).await;
    let items = next_control(&mut laptop, "chat.items").await;
    assert!(items["items"].as_array().unwrap().contains(&json!({ "kind": "automation", "id": id, "message": "Water the ferns on the balcony" })), "{items}");

    let approve = json!({ "action": "approve", "revision": 1 });
    assert_eq!(tokio::join!(act(&server, id, approve.clone()), act(&server, id, approve)), (Ok(()), Ok(())));
    close_chat(&mut laptop, server.root.path(), &chat).await;
    server.stop().await;
    assert_eq!(pushed(&mut pushes).await.1["chatId"], json!(chat));
    assert!(pushes.try_recv().is_err(), "a reminder fired before its time");

    set_clock(server.root.path(), NINE + MINUTE);
    server.restart().await;
    let (browser, notice) = pushed(&mut pushes).await;
    assert_eq!((browser.as_str(), &notice["automationId"], &notice["label"], &notice["projectId"]), ("away", &json!(id), &json!("Water the ferns on the balcony"), &project));
    fired(&server, id, "succeeded").await;
    server.stop().await;
    server.restart().await;
    let (mut phone, hello) = connect(&server, "phone").await;
    let finished = &hello["automations"]["automations"][0];
    assert_eq!((&finished["status"], &finished["occurrences"]), (&json!("finished"), &json!(1)));
    let latest = &finished["latest"];
    assert_eq!((&latest["cause"], &latest["dueAt"], &latest["startedAt"], &latest["outcome"]), (&json!("scheduled"), &json!(NINE), &json!(NINE + MINUTE), &json!("succeeded")));
    assert_eq!(attention(&mut phone, |items| items != &json!([])).await[0]["automationId"], id);
    act(&server, id, json!({ "action": "seen" })).await.unwrap();
    attention(&mut phone, |items| items == &json!([])).await;
    assert!(timeout(Duration::from_millis(300), pushes.recv()).await.is_err(), "the reminder was sent twice");
}

#[tokio::test]
async fn devices_control_reminders_and_a_restart_never_repeats_one_in_flight() {
    let mut server = start("reminder-controls", NINE - 60 * MINUTE).await;
    let mut pushes = subscribe(&server, &["stalled"]).await;
    let (mut laptop, _) = connect(&server, "laptop").await;
    let (mut phone, _) = connect(&server, "phone").await;
    let (_, chat) = open_chat(&mut laptop).await;

    let forged = json!({ "action": "propose", "message": "Hello", "at": "2030-01-07T09:00", "project": "another" });
    assert_eq!(call(&server, &chat, forged).await["isError"], true);
    let skipped = json!({ "action": "propose", "message": "Hello", "at": "2030-03-10T02:30", "time_zone": "America/New_York" });
    assert_eq!(call(&server, &chat, skipped.clone()).await["content"][0]["text"], "The clocks in America/New_York skip that time. Choose another.");
    assert_eq!(call(&server, "gone", skipped).await["content"][0]["text"], "This tool requires an open Stampede Chat.");

    let unreviewed = propose(&server, &chat, "Unreviewed", "2030-01-07T09:00").await;
    let moved = propose(&server, &chat, "Stretch", "2030-01-07T09:00").await;
    act(&server, &moved, json!({ "action": "approve", "revision": 1 })).await.unwrap();
    act(&server, &moved, json!({ "action": "edit", "revision": 1, "message": "Stand up", "at": "2030-01-07T10:00" })).await.unwrap();
    for action in ["approve", "pause", "run", "cancel"] {
        assert_eq!(act(&server, &moved, json!({ "action": action, "revision": 1 })).await, Err(CHANGED.into()));
    }
    let now = propose(&server, &chat, "Call home", "2030-01-08T09:00").await;
    assert_eq!(act(&server, &now, json!({ "action": "run", "revision": 1 })).await, Err("Approve this Automation first.".into()));
    act(&server, &now, json!({ "action": "approve", "revision": 1 })).await.unwrap();
    let due = propose(&server, &chat, "Take a break", "2030-01-07T09:01").await;
    act(&server, &due, json!({ "action": "approve", "revision": 1 })).await.unwrap();
    act(&server, &due, json!({ "action": "pause", "revision": 1 })).await.unwrap();
    let status = |status: &'static str| { let due = due.clone(); move |listed: &Value| find(listed, &due)["status"] == status };
    listed(&mut laptop, status("paused")).await;
    listed(&mut phone, status("paused")).await;

    // A reminder resumed after its time still sends, while the edited one no longer has the time it was first given.
    set_clock(server.root.path(), NINE + 2 * MINUTE);
    act(&server, &due, json!({ "action": "resume", "revision": 1 })).await.unwrap();
    assert_eq!(pushed(&mut pushes).await.1["automationId"], json!(due));
    put(&server, true).await;
    for socket in [&mut laptop, &mut phone] {
        let shown = listed(socket, |listed| listed["paused"] == true).await;
        assert_eq!((&find(&shown, &due)["latest"]["outcome"], &find(&shown, &moved)["occurrences"]), (&json!("running"), &json!(0)));
    }
    assert_eq!(act(&server, &now, json!({ "action": "run", "revision": 1 })).await, Err("Automations are paused on this Host. Resume them first.".into()));
    set_clock(server.root.path(), NINE + 61 * MINUTE);
    sleep(Duration::from_millis(200)).await;
    set_clock(server.root.path(), NINE + 62 * MINUTE);
    put(&server, false).await;
    let notice = pushed(&mut pushes).await.1;
    assert_eq!((&notice["automationId"], &notice["label"], &notice["since"]), (&json!(moved), &json!("Stand up"), &json!(NINE + 62 * MINUTE)));

    act(&server, &now, json!({ "action": "run", "revision": 1 })).await.unwrap();
    assert_eq!(pushed(&mut pushes).await.1["automationId"], json!(now));
    assert_eq!(act(&server, &now, json!({ "action": "run", "revision": 1 })).await, Err("This Automation is already running.".into()));
    act(&server, &now, json!({ "action": "cancel", "revision": 1 })).await.unwrap();

    close_chat(&mut laptop, server.root.path(), &chat).await;
    server.stop().await;
    set_clock(server.root.path(), NINE + 48 * 60 * MINUTE);
    server.restart().await;
    let (_, hello) = connect(&server, "phone").await;
    assert_eq!((&find(&hello["automations"], &unreviewed)["status"], &find(&hello["automations"], &unreviewed)["occurrences"]), (&json!("proposed"), &json!(0)));
    for (id, status, cause) in [(&moved, "finished", "scheduled"), (&due, "finished", "scheduled"), (&now, "cancelled", "manual")] {
        let shown = find(&hello["automations"], id);
        assert_eq!((&shown["status"], &shown["occurrences"], shown.get("nextDue")), (&json!(status), &json!(1), None));
        let occurrence = fired(&server, id, "uncertain").await;
        assert_eq!((&occurrence["cause"], &occurrence["steps"][0]["error"]), (&json!(cause), &json!("Stampede stopped while sending this, and didn't send it again.")));
    }
    assert!(timeout(Duration::from_millis(300), pushes.recv()).await.is_err(), "an uncertain reminder was repeated");
}

async fn start(prefix: &str, now: i64) -> Server {
    Server::with_prepared_root(prefix, Vec::new(), |root| {
        fs::write(root.join("config.toml"), CONFIG).unwrap();
        set_clock(root, now);
    }).await
}

fn set_clock(root: &Path, now: i64) {
    fs::write(root.join("clock.next"), now.to_string()).unwrap();
    fs::rename(root.join("clock.next"), root.join("clock")).unwrap();
}

async fn connect(server: &Server, device: &str) -> (Socket, Value) {
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": device })).await;
    let hello = next_control(&mut socket, "hello").await;
    (socket, hello)
}

async fn open_chat(socket: &mut Socket) -> (Value, String) {
    control(socket, json!({ "type": "project.open", "path": "~" })).await;
    let project = next_control(socket, "project.opened").await["projectId"].clone();
    control(socket, json!({ "type": "chat.create", "projectId": project, "rig": "claude" })).await;
    let chat = next_control(socket, "chat.created").await["chat"]["id"].as_str().unwrap().to_owned();
    (project, chat)
}

async fn listed(socket: &mut Socket, expected: impl Fn(&Value) -> bool) -> Value {
    timeout(Duration::from_secs(20), async {
        loop {
            let listed = next_control(socket, "automations.changed").await["listed"].clone();
            if expected(&listed) { break listed; }
        }
    }).await.expect("the Automations never changed as expected")
}

async fn attention(socket: &mut Socket, expected: impl Fn(&Value) -> bool) -> Value {
    timeout(Duration::from_secs(10), async {
        loop {
            let items = next_control(socket, "attention.changed").await["items"].clone();
            if expected(&items) { break items; }
        }
    }).await.expect("the Attention list never changed as expected")
}

fn find<'a>(listed: &'a Value, id: &str) -> &'a Value {
    listed["automations"].as_array().unwrap().iter().find(|automation| automation["id"] == id).unwrap_or(&Value::Null)
}

async fn call(server: &Server, chat: &str, arguments: Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_stampede"))
        .arg("chat-tools").arg("--data-dir").arg(server.root.path().join("data")).arg("--chat-id").arg(chat)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
    let request = json!({ "id": 1, "method": "tools/call", "params": { "name": "project_automation", "arguments": arguments } });
    child.stdin.take().unwrap().write_all(format!("{request}\n").as_bytes()).await.unwrap();
    let output = timeout(Duration::from_secs(30), child.wait_with_output()).await.unwrap().unwrap();
    serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].clone()
}

async fn propose(server: &Server, chat: &str, message: &str, at: &str) -> String {
    let result = call(server, chat, json!({ "action": "propose", "message": message, "at": at, "time_zone": "America/New_York" })).await;
    assert_eq!(result["isError"], false, "{result}");
    result["structuredContent"]["automation"].as_str().unwrap().to_owned()
}

async fn answered(request: reqwest::RequestBuilder, body: Value) -> Result<(), String> {
    let response = request.header("content-type", "application/json").body(body.to_string()).send().await.unwrap();
    if response.status().is_success() { Ok(()) } else { Err(response.text().await.unwrap()) }
}

async fn act(server: &Server, id: &str, action: Value) -> Result<(), String> {
    answered(reqwest::Client::new().post(format!("http://127.0.0.1:{}/api/automations/{id}", server.port)), action).await
}

async fn put(server: &Server, paused: bool) {
    answered(reqwest::Client::new().put(format!("http://127.0.0.1:{}/api/automations/paused", server.port)), json!(paused)).await.unwrap();
}

/// The Automation's only occurrence, once it ends as `outcome`.
async fn fired(server: &Server, id: &str, outcome: &str) -> Value {
    timeout(Duration::from_secs(10), async {
        loop {
            let page: Value = serde_json::from_str(&reqwest::get(format!("http://127.0.0.1:{}/api/automations/{id}/history", server.port)).await.unwrap().text().await.unwrap()).unwrap();
            let items = page["items"].as_array().unwrap();
            assert!(items.len() <= 1, "{page}");
            if let Some(item) = items.first().filter(|item| item["outcome"] == outcome) { break item.clone(); }
            sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap_or_else(|_| panic!("{id} never ended as {outcome}"))
}
