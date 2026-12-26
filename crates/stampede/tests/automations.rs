use crate::{common, integrations::{self as servers, GARDEN, Lamp}, loop_run::Loop};

use std::{collections::HashMap, fs, path::{Path, PathBuf}, process::Stdio, sync::{Arc, Mutex}, time::Duration};

use axum::{Router, http::StatusCode, response::{IntoResponse, Response}, routing::post};
use common::{Server, close_chat, control, next, next_control, pushed, shell_command, subscribe};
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

pub const MINUTE: i64 = 60_000;
/// 9:00 on January 7, 2030 in New York.
pub const NINE: i64 = 1_894_024_800_000;
const CHANGED: &str = "This Automation changed since you last saw it. Review it again.";

#[tokio::test]
async fn a_reminder_approved_twice_fires_once_after_its_chat_closes_and_the_host_restarts() {
    let mut server = start("reminder", NINE - 60 * MINUTE).await;
    let mut pushes = subscribe(&server, &["away"]).await;
    let (mut laptop, hello) = connect(&server, "laptop").await;
    let (mut phone, _) = connect(&server, "phone").await;
    assert_eq!((&hello["assistants"], &hello["automations"]), (&json!([]), &json!({ "paused": false, "automations": [], "reported": 0 })));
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

#[tokio::test]
async fn a_report_held_up_by_its_destination_waits_once_and_arrives_without_repeating_what_produced_it() {
    let mut server = start("reports", NINE - 60 * MINUTE).await;
    let mut pushes = subscribe(&server, &["away"]).await;
    let (mut laptop, _) = connect(&server, "laptop").await;
    let (mut phone, _) = connect(&server, "phone").await;
    let (project, chat) = open_chat(&mut laptop).await;
    control(&mut laptop, json!({ "type": "chat.send", "chatId": chat, "text": "Remind me to water the ferns." })).await;
    assert_eq!(pushed(&mut pushes).await.1["chatId"], json!(chat));
    let report = json!({ "action": "propose", "message": "The ferns are dry", "at": "2030-01-07T09:00", "time_zone": "America/New_York", "deliver_to": "this_chat" });
    let id = call(&server, &chat, report).await["structuredContent"]["automation"].as_str().unwrap().to_owned();
    act(&server, &id, json!({ "action": "approve", "revision": 1 })).await.unwrap();
    let (_, hello) = connect(&server, "tablet").await;
    let key = write_session(&server, &hello["chats"][0]);
    close_chat(&mut laptop, server.root.path(), &chat).await;

    let run = |revision: i64| json!({ "action": "run", "revision": revision });
    act(&server, &id, run(1)).await.unwrap();
    let held = attention(&mut laptop, |items| items[0]["why"]["text"] == "Not delivered: That Chat is closed.").await;
    let first = held[0]["occurrence"].clone();
    act(&server, &id, run(1)).await.unwrap();
    for socket in [&mut laptop, &mut phone] {
        let items = attention(socket, |items| items[0]["why"]["text"] == "2 reports not delivered: That Chat is closed.").await;
        assert_eq!(items.as_array().unwrap().len(), 1, "{items}");
        assert_eq!((&items[0]["automationId"], &items[0]["occurrence"], &items[0]["projectId"], &items[0]["status"], items[0].get("chatId")), (&json!(id), &first, &project, &json!("waiting"), None));
    }
    act(&server, &id, json!({ "action": "deliver", "occurrence": first })).await.unwrap();
    let tried = history(&server, &id, |items| items.len() == 2 && items.iter().all(|item| item["deliveries"][0]["outcome"] == "failed")).await;
    assert!(tried.iter().all(|occurrence| occurrence["deliveries"][0]["attempt"] == 2), "{tried:?}");

    server.stop().await;
    // As if the Host had stopped before one of them was placed.
    let saved = rusqlite::Connection::open(server.root.path().join("data/automations/automations.sqlite")).unwrap();
    assert_eq!(saved.execute("UPDATE deliveries SET outcome = 'running', finished = NULL WHERE occurrence = ?", [first.as_i64()]).unwrap(), 1);
    drop(saved);
    server.restart().await;
    history(&server, &id, |items| items.iter().all(|item| item["deliveries"][0]["outcome"] == "failed")).await;
    let (mut laptop, _) = connect(&server, "laptop").await;
    let items = attention(&mut laptop, |items| items != &json!([])).await;
    assert_eq!((items.as_array().unwrap().len(), &items[0]["occurrence"]), (1, &first));
    control(&mut laptop, json!({ "type": "chat.open", "projectId": project, "key": key })).await;
    let reopened = next_control(&mut laptop, "chat.created").await["chat"]["id"].as_str().unwrap().to_owned();
    assert_ne!(reopened, chat);
    let deliver = json!({ "action": "deliver", "occurrence": first });
    assert_eq!(tokio::join!(act(&server, &id, deliver.clone()), act(&server, &id, deliver)), (Ok(()), Ok(())));
    attention(&mut laptop, |items| items == &json!([])).await;
    for occurrence in history(&server, &id, |items| items.iter().all(|item| item["deliveries"][0]["outcome"] == "succeeded")).await {
        assert_eq!(occurrence["steps"], json!([{ "step": { "kind": "notify", "message": "The ferns are dry" }, "attempt": 1, "outcome": "succeeded" }]));
        assert_eq!((&occurrence["outcome"], occurrence["deliveries"].as_array().unwrap().len(), &occurrence["deliveries"][0]["attempt"]), (&json!("succeeded"), 1, &json!(3)));
    }
    let shown = get(&server, &format!("reports/{reopened}")).await;
    let shown: Vec<_> = shown.as_array().unwrap().iter().map(|report| (&report["text"], &report["after"], &report["session"])).collect();
    assert_eq!(shown, vec![(&json!("The ferns are dry"), &json!(2), &key); 2]);
    let (_, hello) = connect(&server, "tablet").await;
    assert_eq!((&hello["chats"][0]["id"], &hello["chats"][0]["dormant"]), (&json!(reopened), &json!(true)));

    control(&mut laptop, json!({ "type": "assistant.enable", "rig": "claude" })).await;
    let thread = next_control(&mut laptop, "assistants.changed").await["assistants"][0]["threads"][0]["id"].clone();
    let places = get(&server, &format!("{id}/destinations")).await;
    assert_eq!(places.as_array().unwrap().iter().map(|place| (&place["kind"], &place["id"])).collect::<Vec<_>>(), [(&json!("chat"), &json!(reopened)), (&json!("thread"), &thread)]);
    let edit = json!({ "action": "edit", "revision": 1, "message": "Pruning is due", "delivery": { "to": { "kind": "thread", "id": thread }, "push": true } });
    exclude(&server, &project, true).await;
    assert_eq!(act(&server, &id, edit.clone()).await, Err("You excluded this Project from Home. Choose where to deliver.".into()));
    exclude(&server, &project, false).await;
    act(&server, &id, edit).await.unwrap();
    assert!(pushes.try_recv().is_err(), "a report without notifications pushed one");

    // The same obstacle stays one incident even once dismissed, until a report gets past it.
    let mut last = Value::Null;
    for _ in 0..2 {
        exclude(&server, &project, true).await;
        act(&server, &id, run(2)).await.unwrap();
        let item = attention(&mut laptop, |items| items != &json!([]) && items[0]["occurrence"] != last).await[0].clone();
        last = item["occurrence"].clone();
        let (_, notice) = pushed(&mut pushes).await;
        assert_eq!((&notice["automationId"], &notice["occurrence"], &notice["label"]), (&json!(id), &last, &json!("An Automation couldn’t deliver its report")));
        assert!(!notice.to_string().contains("Pruning"), "{notice}");
        act(&server, &id, json!({ "action": "dismiss", "occurrence": last })).await.unwrap();
        attention(&mut laptop, |items| items == &json!([])).await;
        act(&server, &id, run(2)).await.unwrap();
        history(&server, &id, |items| items[0]["id"] != last && items[0]["deliveries"][0]["outcome"] == "failed").await;
        let held = get(&server, &id).await["undelivered"].clone();
        assert_eq!((held.as_array().unwrap().len(), &held[0]["reports"], &held[0]["dismissed"]), (1, &json!(2), &json!(true)));
        exclude(&server, &project, false).await;
        act(&server, &id, json!({ "action": "deliver", "occurrence": last })).await.unwrap();
        assert_eq!(get(&server, &id).await.get("undelivered"), None);
    }
    let (mut phone, hello) = connect(&server, "phone").await;
    assert_eq!(hello["assistants"][0]["threads"][0].get("chatId"), None, "delivering opened the Thread's Chat");
    control(&mut phone, json!({ "type": "thread.open", "threadId": thread })).await;
    let opened = timeout(Duration::from_secs(10), async {
        loop {
            let home = next_control(&mut phone, "assistants.changed").await["assistants"][0].clone();
            if let Some(chat) = home["threads"][0]["chatId"].as_str() { break chat.to_owned(); }
        }
    }).await.unwrap();
    let shown = get(&server, &format!("reports/{opened}")).await;
    assert_eq!(shown.as_array().unwrap().iter().map(|report| &report["text"]).collect::<Vec<_>>(), [&json!("Pruning is due"); 4]);
    assert!(timeout(Duration::from_millis(300), pushes.recv()).await.is_err(), "a repeated or repaired report pushed again");
}

/// Home with a remote lamp whose tool is on, and what that lamp was asked.
async fn lit(server: &Server) -> (Socket, String, String, Arc<Mutex<Lamp>>) {
    let remote = Arc::new(Mutex::new(Lamp { says: Some("Lights a room."), ..Lamp::default() }));
    let url = servers::light(&remote).await;
    let (socket, home) = servers::thread(server).await;
    let lamp = json!({ "action": "propose", "kind": "server", "name": "Lamp", "description": "Lights a room.", "url": url });
    let lamp = servers::proposed(offer(server, &home, lamp).await);
    servers::approve(server, &lamp).await;
    servers::settled(server, &lamp).await;
    let refused = call(server, &home, glow(&lamp, "09:00", json!("porch"))).await;
    assert_eq!(refused["content"][0]["text"], "glow is turned off for Home.");
    assert_eq!(servers::choose(server, &lamp, "glow", None).await, 204);
    (socket, home, lamp, remote)
}

pub async fn offer(server: &Server, chat: &str, arguments: Value) -> Value {
    servers::request(server, chat, "tools/call", json!({ "name": "assistant_integrations", "arguments": arguments })).await
}

pub fn glow(lamp: &str, at: &str, room: Value) -> Value {
    json!({ "action": "propose", "integration": lamp, "tool": "glow", "arguments": { "room": room }, "target": "room", "at": format!("2030-01-07T{at}"), "time_zone": "America/New_York" })
}

/// Proposes a call from Home and approves it.
pub async fn arrange(server: &Server, home: &str, proposal: Value) -> String {
    let proposed = call(server, home, proposal).await;
    assert_eq!(proposed["isError"], false, "{proposed}");
    let id = proposed["structuredContent"]["automation"].as_str().unwrap().to_owned();
    act(server, &id, json!({ "action": "approve", "revision": 1 })).await.unwrap();
    id
}

pub fn calls(lamp: &Mutex<Lamp>) -> usize {
    lamp.lock().unwrap().methods.iter().filter(|method| *method == "tools/call").count()
}

/// Waits until the lamp takes in one more `method` than it had, which it stalls on.
async fn stalled(lamp: &Mutex<Lamp>, method: &'static str, begin: impl FnOnce()) {
    let count = || lamp.lock().unwrap().methods.iter().filter(|other| *other == method).count();
    let before = count();
    lamp.lock().unwrap().stalls = Some(method);
    begin();
    timeout(Duration::from_secs(10), async { while count() == before { sleep(Duration::from_millis(10)).await; } }).await.expect("the lamp was never asked");
}

pub async fn until(server: &Server, id: &str, expected: impl Fn(&Value) -> bool) -> Value {
    timeout(Duration::from_secs(10), async {
        loop {
            let shown = get(server, id).await;
            if expected(&shown) { break shown; }
            sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("the Automation never came out as expected")
}

#[tokio::test]
async fn an_approved_call_is_made_once_by_the_host_alone() {
    let mut server = start("calls", NINE - 60 * MINUTE).await;
    let root = server.root.path().to_owned();
    let mut pushes = subscribe(&server, &["away"]).await;
    let (mut socket, home, lamp, remote) = lit(&server).await;
    let (_, outside) = open_chat(&mut socket).await;
    let denied = call(&server, &outside, glow(&lamp, "09:00", json!("porch"))).await;
    assert_eq!(denied["content"][0]["text"], "Use an integration only from Home. A Project's Chat can only propose a reminder.");

    // Neither turning the tool on nor proposing the call lets it happen.
    let unapproved = call(&server, &home, glow(&lamp, "09:00", json!("cellar"))).await["structuredContent"]["automation"].as_str().unwrap().to_owned();
    let quiet = arrange(&server, &home, glow(&lamp, "09:00", json!("porch"))).await;
    let mut told = glow(&lamp, "09:00", json!("attic"));
    told["deliver_to"] = json!("this_chat");
    let told = arrange(&server, &home, told).await;
    let (early, late) = (arrange(&server, &home, glow(&lamp, "10:00", json!("hall"))).await, arrange(&server, &home, glow(&lamp, "11:00", json!("shed"))).await);
    let shown = get(&server, &quiet).await;
    assert_eq!((&shown["steps"][0]["arguments"], &shown["steps"][0]["target"], &shown["steps"][0]["revision"], &shown["delivery"]["kind"]), (&json!({ "room": "porch" }), &json!("room"), &json!(1), &json!("quiet")));

    control(&mut socket, json!({ "type": "chat.close", "chatId": home })).await;
    close_chat(&mut socket, &root, &outside).await;
    server.stop().await;
    assert_eq!(calls(&remote), 0);
    fs::write(root.join("config.toml"), "[[rig]]\nname = 'gone'\nagent = 'claude-code'\ncommand = 'stampede-no-such-agent'\n").unwrap();
    set_clock(&root, NINE + MINUTE);
    server.restart().await;
    for id in [&quiet, &told] {
        let occurrence = fired(&server, id, "succeeded").await;
        assert_eq!((&occurrence["steps"][0]["evidence"], &occurrence["revision"]), (&json!("lamp glowing"), &json!(1)));
    }
    let delivered = history(&server, &told, |items| items[0]["deliveries"][0]["outcome"] == "succeeded").await;
    assert_eq!(delivered[0]["deliveries"].as_array().unwrap().len(), 1);
    assert_eq!(get(&server, &quiet).await["latest"]["deliveries"], json!([]));
    assert_eq!((calls(&remote), get(&server, &unapproved).await["occurrences"].clone()), (2, json!(0)));
    let (mut phone, _) = connect(&server, "phone").await;
    assert_eq!(attention(&mut phone, |_| true).await, json!([]));

    // A Host that stops before sending a call still makes it, and one that stops after never repeats it.
    stalled(&remote, "initialize", || set_clock(&root, NINE + 60 * MINUTE)).await;
    server.stop().await;
    remote.lock().unwrap().stalls = None;
    server.restart().await;
    fired(&server, &early, "succeeded").await;
    assert_eq!(calls(&remote), 3);
    stalled(&remote, "tools/call", || set_clock(&root, NINE + 120 * MINUTE)).await;
    server.stop().await;
    remote.lock().unwrap().stalls = None;
    server.restart().await;
    let unheard = fired(&server, &late, "uncertain").await;
    assert_eq!(unheard["steps"][0]["error"], "Stampede stopped before it heard back, so this may have happened. It wasn't tried again.");
    assert_eq!((calls(&remote), get(&server, &late).await["status"].clone()), (4, json!("finished")));
    assert!(pushes.try_recv().is_err(), "a call pushed what nobody asked for");
}

#[tokio::test]
async fn changing_a_call_cannot_redirect_the_answer_already_on_its_way() {
    let server = start("delivery", NINE - 60 * MINUTE).await;
    let (_, home, lamp, remote) = lit(&server).await;
    let id = arrange(&server, &home, glow(&lamp, "09:00", json!("porch"))).await;
    stalled(&remote, "tools/call", || set_clock(server.root.path(), NINE)).await;
    let proposed = call(&server, &home, json!({ "action": "propose", "automation": id, "in_minutes": 30, "deliver_to": "this_chat" })).await;
    assert_eq!(proposed["isError"], false, "{proposed}");
    remote.lock().unwrap().stalls = None;
    assert_eq!(fired(&server, &id, "succeeded").await["deliveries"], json!([]));
}

#[tokio::test]
async fn nothing_but_what_the_user_approved_is_ever_called() {
    let server = start("calls", NINE - 60 * MINUTE).await;
    let root = server.root.path().to_owned();
    let (mut socket, home, lamp, remote) = lit(&server).await;
    let (project, _) = open_chat(&mut socket).await;
    let revoked = arrange(&server, &home, glow(&lamp, "09:00", json!("porch"))).await;
    let broadened = arrange(&server, &home, glow(&lamp, "09:00", json!("porch"))).await;
    let notes = root.join("data/../home/notes.md");
    let excluded = arrange(&server, &home, glow(&lamp, "09:00", json!(notes))).await;
    let disabled = arrange(&server, &home, glow(&lamp, "09:30", json!("porch"))).await;
    let raced = arrange(&server, &home, glow(&lamp, "10:00", json!("porch"))).await;

    // A program found by its name, which nothing but the approval of a call pins to its bytes.
    let valve = json!({ "action": "propose", "kind": "server", "name": "Valve", "description": "Waters the ferns.", "program": "stampede-valve" });
    let valve = servers::proposed(offer(&server, &home, valve).await);
    servers::approve(&server, &valve).await;
    assert_eq!(servers::settled(&server, &valve).await["report"]["installation"]["state"], "blocked");
    let runtime = root.join("data/assistants").join(servers::assistant(&root)).join("integrations").join(&valve).join("runtime");
    fs::create_dir_all(&runtime).unwrap();
    fs::write(root.join("valve.py"), GARDEN.replace("ROOT", &json!(root).to_string())).unwrap();
    let script = root.join("valve.py");
    let program = runtime.join(shell_command("stampede-valve", "stampede-valve.cmd"));
    fs::write(&program, shell_command("#!/bin/sh\nexec python3 \"VALVE\"\n", "@python \"VALVE\"\r\n").replace("VALVE", script.to_str().unwrap())).unwrap();
    #[cfg(unix)]
    fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    assert_eq!(servers::send(&server, "POST", &format!("{valve}/check"), json!({ "revision": 1 })).await.0, 204);
    assert_eq!(servers::settled(&server, &valve).await["report"]["discovery"]["state"], "passed");
    assert_eq!(servers::choose(&server, &valve, "drench", None).await, 204);
    let swapped = arrange(&server, &home, json!({ "action": "propose", "integration": valve, "tool": "drench", "at": "2030-01-07T09:00", "time_zone": "America/New_York" })).await;
    fs::write(&program, fs::read_to_string(&program).unwrap() + "\n").unwrap();

    act(&server, &revoked, json!({ "action": "revoke", "revision": 1 })).await.unwrap();
    let mut broader = glow(&lamp, "09:00", json!("every room"));
    broader["automation"] = json!(broadened);
    assert_eq!(call(&server, &home, broader).await["isError"], false);
    exclude(&server, &project, true).await;
    let held = until(&server, &excluded, |shown| shown["status"] == "paused").await;
    assert_eq!(held["held"], "You excluded home from Home.");
    assert_eq!(act(&server, &excluded, json!({ "action": "resume", "revision": 1 })).await, Err("You excluded home from Home.".into()));
    set_clock(&root, NINE);
    let stopped = fired(&server, &swapped, "blocked").await;
    assert!(stopped["steps"][0]["error"].as_str().unwrap().ends_with("changed since this was approved."), "{stopped}");
    let waiting = attention(&mut socket, |items| items.as_array().unwrap().iter().any(|item| item["automationId"] == json!(swapped))).await;
    assert!(waiting.as_array().unwrap().iter().any(|item| item["automationId"] == json!(excluded)), "{waiting}");
    assert!(!fs::read_to_string(root.join("garden.log")).unwrap().contains("tools/call"));

    // Turning it off holds what depends on it, and turning it on again starts nothing by itself.
    let dependents = async || servers::inspect(&server, &lamp).await["dependents"].as_array().unwrap().iter().map(|dependent| (dependent["id"].as_str().unwrap().to_owned(), dependent["status"].clone())).collect::<Vec<_>>();
    assert!(dependents().await.contains(&(disabled.clone(), json!("scheduled"))));
    assert_eq!(servers::decide(&server, &lamp, json!({ "action": "disable", "revision": 1 })).await, 204);
    assert_eq!(until(&server, &disabled, |shown| shown["status"] == "paused").await["held"], "Lamp is turned off.");
    until(&server, &raced, |shown| shown["status"] == "paused").await;
    assert_eq!(servers::decide(&server, &lamp, json!({ "action": "enable", "revision": 1 })).await, 204);
    until(&server, &raced, |shown| shown.get("held").is_none()).await;
    act(&server, &raced, json!({ "action": "resume", "revision": 1 })).await.unwrap();
    set_clock(&root, NINE + 30 * MINUTE);

    // An update approved while the call is on its way to the server stops it just before it is made.
    let url = servers::inspect(&server, &lamp).await["activeText"].as_str().and_then(|text| serde_json::from_str::<Value>(text).ok()).unwrap()["url"].clone();
    let update = json!({ "action": "propose", "integration": lamp, "kind": "server", "name": "Lamp", "description": "Lights every room.", "url": url });
    servers::proposed(offer(&server, &home, update).await);
    let digest = servers::inspect(&server, &lamp).await["pending"]["digest"].clone();
    stalled(&remote, "initialize", || set_clock(&root, NINE + 60 * MINUTE)).await;
    assert_eq!(servers::decide(&server, &lamp, json!({ "action": "approve", "revision": 2, "digest": digest })).await, 204);
    remote.lock().unwrap().stalls = None;
    let stopped = fired(&server, &raced, "blocked").await;
    assert_eq!(stopped["steps"][0]["error"], "Lamp is now revision 2, not the revision 1 this was approved for.");
    assert_eq!(get(&server, &raced).await["status"], "proposed");
    assert_eq!(servers::settled(&server, &lamp).await["tools"][0]["enabled"], false);
    assert_eq!(calls(&remote), 0);
    for id in [&revoked, &broadened, &excluded, &disabled] { assert_eq!(get(&server, id).await["occurrences"], 0); }

    // Only a new approval, of what would answer now, lets it happen.
    let moved = json!({ "action": "edit", "revision": 1, "at": "2030-01-07T11:00" });
    assert!(act(&server, &raced, moved).await.unwrap_err().contains("not the revision 1"));
    let rebind = json!({ "action": "rebind", "revision": 1 });
    assert_eq!(act(&server, &raced, rebind.clone()).await, Err("glow is turned off for Home.".into()));
    assert_eq!(servers::send(&server, "POST", &format!("{lamp}/tools"), json!({ "revision": 2, "tool": "glow", "digest": servers::settled(&server, &lamp).await["tools"][0]["digest"], "enabled": true })).await.0, 204);
    act(&server, &raced, rebind).await.unwrap();
    assert_eq!(get(&server, &raced).await["status"], "proposed");
    act(&server, &raced, json!({ "action": "edit", "revision": 2, "at": "2030-01-07T11:00" })).await.unwrap();
    set_clock(&root, NINE + 120 * MINUTE);
    history(&server, &raced, |items| items.len() == 2 && items[0]["outcome"] == "succeeded" && items[1]["outcome"] == "blocked").await;
    assert_eq!(calls(&remote), 1);
}

/// Computers that say who is signed in, warn them and sign them out, by the name of the person each case follows.
#[derive(Default)]
struct Den {
    root: PathBuf,
    desks: HashMap<&'static str, Desk>,
    /// What it was asked to do and for which sign-in, and when.
    asked: Vec<(String, String, i64)>,
    receipts: Vec<Value>,
    /// The tool it takes in without acting yet.
    slow: Option<&'static str>,
    /// The tool it acts on without answering yet.
    mute: Option<&'static str>,
}

struct Desk {
    login: Value,
    fault: &'static str,
}

impl Den {
    fn now(&self) -> i64 {
        fs::read_to_string(self.root.join("clock")).unwrap().parse().unwrap()
    }

    fn sign_in(&mut self, name: &'static str, id: &str, fault: &'static str) {
        self.desks.insert(name, Desk { login: json!({ "id": id, "name": name }), fault });
    }

    /// The effects asked for `name`'s sign-ins, in order.
    fn effects(&self, name: &str) -> Vec<(&str, &str)> {
        self.asked.iter().filter(|(_, login, _)| login.starts_with(name)).map(|(tool, login, _)| (tool.as_str(), login.as_str())).collect()
    }
}

async fn den(shared: Arc<Mutex<Den>>, body: String) -> Response {
    let message: Value = serde_json::from_str(&body).unwrap();
    if message["id"].is_null() { return StatusCode::ACCEPTED.into_response(); }
    let hold = async |held: fn(&Den) -> bool| while held(&shared.lock().unwrap()) { sleep(Duration::from_millis(5)).await; };
    let tool = |name: &str, read_only: bool, required: Value| json!({ "name": name, "description": name, "inputSchema": { "type": "object", "required": required }, "annotations": { "readOnlyHint": read_only } });
    let arguments = &message["params"]["arguments"];
    let says = |data: Value| json!({ "content": [{ "type": "text", "text": data.to_string() }], "structuredContent": data });
    let result = match (message["method"].as_str().unwrap(), message["params"]["name"].as_str().unwrap_or_default()) {
        ("initialize", _) => json!({ "protocolVersion": "2025-06-18", "capabilities": { "tools": {} }, "serverInfo": { "name": "den", "version": "1" } }),
        ("tools/list", _) => json!({ "tools": [tool("who", true, json!(["person"])), tool("warn", false, json!(["login"])), tool("sign_out", false, json!(["login"])), tool("sign_out_anyone", false, json!([]))] }),
        (_, "who") => {
            let den = shared.lock().unwrap();
            says(json!({ "login": den.desks[arguments["person"].as_str().unwrap()].login, "receipts": den.receipts }))
        }
        (_, tool) => {
            let login = arguments["login"].as_str().unwrap().to_owned();
            { let mut den = shared.lock().unwrap(); let now = den.now(); den.asked.push((tool.to_owned(), login.clone(), now)); }
            if tool == "warn" { hold(|den| den.slow == Some("warn")).await; }
            let (fault, at) = {
                let mut den = shared.lock().unwrap();
                let at = json!(jiff::Timestamp::from_millisecond(den.now()).unwrap().to_string());
                let fault = den.desks.values().find(|desk| desk.login["id"] == login).map_or("", |desk| desk.fault);
                if !fault.contains("unrecorded") {
                    let receipt = &message["params"]["_meta"]["stampede/receipt"];
                    den.receipts.push(json!({ "receipt": receipt, "login": { "id": login }, if tool == "warn" { "displayed_at" } else { "signed_out_at" }: at }));
                }
                (fault, at)
            };
            if tool == "warn" { hold(|den| den.mute == Some("warn")).await; } else { hold(|den| den.mute == Some("sign_out")).await; }
            match (tool, fault) {
                ("warn", "queued") => says(json!({ "login": { "id": login }, "queued": true })),
                ("warn", "undisplayed") => json!({ "content": [{ "type": "text", "text": "The screen is locked." }], "isError": true }),
                ("warn", "elsewhere") => says(json!({ "login": { "id": "someone" }, "displayed_at": at })),
                ("sign_out", "lost" | "lost, unrecorded") => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
                ("warn", _) => says(json!({ "login": { "id": login }, "displayed_at": at })),
                _ => says(json!({ "login": { "id": login }, "signed_out_at": at })),
            }
        }
    };
    ([("content-type", "application/json")], json!({ "jsonrpc": "2.0", "id": message["id"], "result": result }).to_string()).into_response()
}

/// Home with those computers' tools on.
async fn staffed(server: &Server) -> (Socket, String, String, Arc<Mutex<Den>>) {
    let shared = Arc::new(Mutex::new(Den { root: server.root.path().to_owned(), ..Den::default() }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let computers = Arc::clone(&shared);
    tokio::spawn(async move { axum::serve(listener, Router::new().route("/mcp", post(move |body: String| den(Arc::clone(&computers), body)))).await.unwrap() });
    let (socket, home) = servers::thread(server).await;
    let id = servers::proposed(offer(server, &home, json!({ "action": "propose", "kind": "server", "name": "Den", "description": "Runs the den.", "url": url })).await);
    servers::approve(server, &id).await;
    servers::settled(server, &id).await;
    for tool in ["who", "warn", "sign_out", "sign_out_anyone"] { assert_eq!(servers::choose(server, &id, tool, None).await, 204); }
    (socket, home, id, shared)
}

fn bedtime(den: &str, person: &str, at: &str) -> Value {
    let warning = json!({ "find": { "tool": "who", "arguments": { "person": person } }, "warn": { "tool": "warn", "arguments": { "text": "Five minutes left." } }, "sign_out": { "tool": "sign_out" } });
    json!({ "action": "propose", "integration": den, "target": "person", "warning": warning, "at": format!("2030-01-07T{at}"), "time_zone": "America/New_York" })
}

/// The Automation once the warning is confirmed and it waits to sign out.
async fn waiting(server: &Server, id: &str) -> Value {
    until(server, id, |shown| shown["latest"]["nextAt"].is_number()).await
}

/// Gives a Host that would act too soon the time to do it.
async fn linger() {
    sleep(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn a_warned_login_keeps_five_full_minutes_through_a_restart_and_an_extension() {
    let mut server = start("warning", NINE - 30 * MINUTE).await;
    let root = server.root.path().to_owned();
    let (mut socket, home, id, den) = staffed(&server).await;
    den.lock().unwrap().sign_in("mia", "mia-1", "");
    den.lock().unwrap().sign_in("leo", "leo-1", "");

    let mut loose = bedtime(&id, "mia", "09:00");
    loose["warning"]["sign_out"]["tool"] = json!("sign_out_anyone");
    assert!(call(&server, &home, loose).await["content"][0]["text"].as_str().unwrap().contains("can't be held to one sign-in"));
    let mut asked = bedtime(&id, "mia", "09:00");
    asked.as_object_mut().unwrap().remove("at");
    asked["in_minutes"] = json!(30);
    let mia = arrange(&server, &home, asked).await;
    let leo = arrange(&server, &home, bedtime(&id, "leo", "09:00")).await;
    let shown = get(&server, &mia).await;
    assert_eq!((&shown["trigger"]["at"], &shown["signOutAt"], &shown["expiresAt"]), (&json!(NINE), &json!(NINE + 5 * MINUTE), &json!(NINE + 20 * MINUTE)));
    control(&mut socket, json!({ "type": "chat.close", "chatId": home })).await;

    // The warning takes two minutes to appear, and only then does the wait start.
    den.lock().unwrap().slow = Some("warn");
    set_clock(&root, NINE);
    timeout(Duration::from_secs(10), async { while den.lock().unwrap().asked.is_empty() { sleep(Duration::from_millis(10)).await; } }).await.unwrap();
    set_clock(&root, NINE + 2 * MINUTE);
    den.lock().unwrap().slow = None;
    let due = NINE + 7 * MINUTE;
    for id in [&mia, &leo] {
        let shown = waiting(&server, id).await;
        assert_eq!((&shown["latest"]["nextAt"], &shown["signOutAt"]), (&json!(due), &json!(due)));
    }

    server.stop().await;
    server.restart().await;
    set_clock(&root, due - 1000);
    linger().await;
    assert_eq!(waiting(&server, &mia).await["latest"]["nextAt"], due);
    assert!(den.lock().unwrap().asked.iter().all(|(tool, ..)| tool == "warn"));

    // Putting one off drops its sign-out and starts over with a whole warning.
    act(&server, &leo, json!({ "action": "edit", "revision": 1, "later": 15 })).await.unwrap();
    let dropped = fired(&server, &leo, "blocked").await;
    assert_eq!((&dropped["steps"][1]["outcome"], &dropped["steps"][1]["confirmedAt"], &dropped["steps"][2]["error"]), (&json!("succeeded"), &json!(NINE + 2 * MINUTE), &json!("This Automation changed before it was sent.")), "{dropped}");
    let shown = get(&server, &leo).await;
    assert_eq!((&shown["revision"], &shown["trigger"]["at"], &shown["signOutAt"]), (&json!(2), &json!(NINE + 17 * MINUTE), &json!(NINE + 22 * MINUTE)));

    set_clock(&root, due);
    let done = fired(&server, &mia, "succeeded").await;
    assert_eq!(done["steps"].as_array().unwrap().last().unwrap()["confirmedAt"], due);
    assert_eq!(den.lock().unwrap().effects("mia"), [("warn", "mia-1"), ("sign_out", "mia-1")]);
    set_clock(&root, NINE + 17 * MINUTE);
    waiting(&server, &leo).await;
    assert_eq!(den.lock().unwrap().effects("leo"), [("warn", "leo-1"), ("warn", "leo-1")]);
    set_clock(&root, NINE + 22 * MINUTE);
    history(&server, &leo, |items| items[0]["outcome"] == "succeeded").await;
    assert_eq!(den.lock().unwrap().effects("leo"), [("warn", "leo-1"), ("warn", "leo-1"), ("sign_out", "leo-1")]);
}

#[tokio::test]
async fn a_warning_that_goes_wrong_never_signs_anyone_out_and_says_why() {
    let mut server = start("warning", NINE - 30 * MINUTE).await;
    let root = server.root.path().to_owned();
    let (mut socket, home, id, den) = staffed(&server).await;
    let warn = |name: &'static str| vec![("warn".to_owned(), format!("{name}-1"))];
    let both = |name: &'static str| [warn(name), vec![("sign_out".to_owned(), format!("{name}-1"))]].concat();
    let effects = |name: &str| den.lock().unwrap().effects(name).into_iter().map(|(tool, login)| (tool.to_owned(), login.to_owned())).collect::<Vec<_>>();
    let unconfirmed = "Not signed out: Den didn't confirm that the warning was on screen.";
    // Who it is for, what is wrong with their computer, what then happens there, how it ends and what the Attention list says.
    let cases = [
        ("absent", "", vec![], "blocked", "finished", "Not signed out: absent wasn't signed in."),
        ("unnamed", "", vec![], "blocked", "proposed", "Not signed out: Den didn't show which sign-in is unnamed's."),
        ("queued", "queued", warn("queued"), "blocked", "proposed", unconfirmed),
        ("elsewhere", "elsewhere", warn("elsewhere"), "blocked", "proposed", unconfirmed),
        ("undisplayed", "undisplayed", warn("undisplayed"), "blocked", "proposed", "Not signed out: Den said it failed: The screen is locked."),
        ("swapped", "", warn("swapped"), "blocked", "finished", "Not signed out: swapped signed in again after the warning, and this sign-in wasn't warned."),
        ("left", "", warn("left"), "blocked", "finished", "Not signed out: left was no longer signed in."),
        ("cancelled", "", warn("cancelled"), "blocked", "cancelled", "Not signed out: You cancelled this before it was sent."),
        ("revoked", "", warn("revoked"), "blocked", "proposed", "Not signed out: Its approval ended before it was sent."),
        ("proven", "lost", both("proven"), "succeeded", "finished", ""),
        ("unproven", "lost, unrecorded", both("unproven"), "uncertain", "finished", "May have been signed out: It answered with HTTP status 500 Internal Server Error. It may have happened, so it wasn't tried again."),
    ];
    let mut ids = HashMap::new();
    for (name, fault, ..) in &cases {
        den.lock().unwrap().sign_in(name, &format!("{name}-1"), fault);
        ids.insert(*name, arrange(&server, &home, bedtime(&id, name, "09:00")).await);
    }
    den.lock().unwrap().desks.get_mut("absent").unwrap().login = Value::Null;
    den.lock().unwrap().desks.get_mut("unnamed").unwrap().login = json!({ "name": "unnamed" });
    set_clock(&root, NINE);
    for (name, _, _, _, status, _) in &cases {
        if den.lock().unwrap().desks[name].fault.starts_with("lost") || ["swapped", "left", "cancelled", "revoked"].contains(name) { waiting(&server, &ids[name]).await; } else { until(&server, &ids[name], |shown| shown["status"] == *status).await; }
    }
    den.lock().unwrap().sign_in("swapped", "swapped-2", "");
    den.lock().unwrap().desks.get_mut("left").unwrap().login = Value::Null;
    act(&server, &ids["cancelled"], json!({ "action": "cancel", "revision": 1 })).await.unwrap();
    act(&server, &ids["revoked"], json!({ "action": "revoke", "revision": 1 })).await.unwrap();
    set_clock(&root, NINE + 5 * MINUTE);
    for (name, _, expected, outcome, status, _) in &cases {
        fired(&server, &ids[name], outcome).await;
        assert_eq!((&effects(name), &get(&server, &ids[name]).await["status"]), (expected, &json!(status)), "{name}");
    }
    let said = attention(&mut socket, |items| items.as_array().unwrap().len() == cases.len() - 1).await;
    for (name, .., why) in &cases {
        let item = said.as_array().unwrap().iter().find(|item| item["automationId"] == ids[name]);
        assert_eq!(item.map_or("", |item| item["why"]["text"].as_str().unwrap()), *why, "{name}: {said}");
    }

    // What couldn't be confirmed can still warn, and then nothing more.
    act(&server, &ids["queued"], json!({ "action": "warn", "revision": 1 })).await.unwrap();
    history(&server, &ids["queued"], |items| items.len() == 2 && items[0]["outcome"] == "uncertain").await;
    assert_eq!((effects("queued"), get(&server, &ids["queued"]).await["status"].clone()), ([warn("queued"), warn("queued")].concat(), json!("finished")));

    // Stopping the Host at each point leaves nothing done twice, late or without a whole warning.
    for (hour, (name, fault, step, outcome, expected)) in [
        ("shown", "", "warn", "succeeded", both("shown")),
        ("doubted", "unrecorded", "warn", "blocked", warn("doubted")),
        ("receipted", "", "sign_out", "succeeded", both("receipted")),
        ("unheard", "unrecorded", "sign_out", "uncertain", both("unheard")),
        ("stale", "", "", "missed", warn("stale")),
    ].into_iter().enumerate() {
        let at = NINE + (hour as i64 + 1) * 60 * MINUTE;
        den.lock().unwrap().sign_in(name, &format!("{name}-1"), fault);
        if name == "doubted" {
            let old = jiff::Timestamp::from_millisecond(at - MINUTE).unwrap().to_string();
            den.lock().unwrap().receipts.push(json!({ "login": { "id": "doubted-1" }, "displayed_at": old, "receipt": "earlier-warning" }));
        }
        let id = arrange(&server, &home, bedtime(&id, name, &format!("{}:00", hour + 10))).await;
        if step != "warn" {
            set_clock(&root, at);
            waiting(&server, &id).await;
        }
        let (when, asked) = if step == "warn" { (at, 1) } else { (at + 5 * MINUTE, 2) };
        let mut resumed = when + MINUTE;
        if step.is_empty() {
            server.stop().await;
            resumed = at + 21 * MINUTE;
        } else {
            den.lock().unwrap().mute = Some(step);
            set_clock(&root, when);
            timeout(Duration::from_secs(10), async { while effects(name).len() < asked { sleep(Duration::from_millis(10)).await; } }).await.expect(name);
            sleep(Duration::from_millis(50)).await;
            server.stop().await;
        }
        den.lock().unwrap().mute = None;
        set_clock(&root, resumed);
        server.restart().await;
        if name == "shown" {
            // The warning is only known to have appeared now, so the five minutes start now.
            assert_eq!(waiting(&server, &id).await["latest"]["nextAt"], resumed + 5 * MINUTE);
            set_clock(&root, resumed + 5 * MINUTE);
        }
        fired(&server, &id, outcome).await;
        assert_eq!(effects(name), expected, "{name}");
    }

    // A warning that takes too long to appear leaves no room for the whole wait.
    let at = NINE + 6 * 60 * MINUTE;
    den.lock().unwrap().sign_in("tardy", "tardy-1", "");
    den.lock().unwrap().slow = Some("warn");
    let tardy = arrange(&server, &home, bedtime(&id, "tardy", "15:00")).await;
    set_clock(&root, at);
    timeout(Duration::from_secs(10), async { while effects("tardy").is_empty() { sleep(Duration::from_millis(10)).await; } }).await.unwrap();
    set_clock(&root, at + 16 * MINUTE);
    den.lock().unwrap().slow = None;
    let missed = fired(&server, &tardy, "missed").await;
    assert_eq!((&missed["steps"][2]["error"], effects("tardy")), (&json!("The warning appeared too late to leave five full minutes before this expired."), warn("tardy")));
}

/// Keeps who of two people is home, and tells the porch and the user when that changes.
const CENSUS: &str = r#"
here = sorted(seen['login']['name'] for seen in (ann, ben) if seen['login'])
if here != state:
    save(here)
    porch()
    notify('Now home: ' + (', '.join(here) or 'nobody'))
"#;

fn census(den: &str, code: &str) -> Value {
    let who = |name: &str| json!({ "name": name, "integration": den, "tool": "who", "arguments": { "person": name } });
    let porch = json!({ "name": "porch", "integration": den, "tool": "warn", "arguments": { "login": "porch", "text": "Someone came or went." } });
    json!({ "action": "propose", "logic": { "name": "Who is home", "code": code, "inputs": [who("ann"), who("ben")], "actions": [porch] }, "at": "2030-01-07T09:00", "time_zone": "America/New_York" })
}

/// Restarts the Host where every interpreter on its PATH only leaves a trace of having been started.
async fn strip(server: &mut Server) -> PathBuf {
    let (bin, trace) = (server.root.path().join("bare"), server.root.path().join("started"));
    fs::create_dir(&bin).unwrap();
    for name in ["python3", "python", "node", "uv"] {
        let program = bin.join(format!("{name}{}", shell_command("", ".cmd")));
        fs::write(&program, shell_command("#!/bin/sh\necho started >> \"TRACE\"\n", "@echo started>>\"TRACE\"\r\n").replace("TRACE", trace.to_str().unwrap())).unwrap();
        #[cfg(unix)]
        fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }
    server.env = vec![("PATH", bin.into())];
    server.restart().await;
    trace
}

async fn run(server: &Server, id: &str) {
    act(server, id, json!({ "action": "run", "revision": 1 })).await.unwrap();
}

/// The Automation's `count`th occurrence, once it ends as `outcome`.
async fn ran(server: &Server, id: &str, count: usize, outcome: &str) -> Value {
    history(server, id, |items| items.len() == count && items[0]["outcome"] == outcome).await.remove(0)
}

#[tokio::test]
async fn logic_acts_only_on_change_and_only_through_what_was_approved() {
    let mut server = start("logic", NINE - 60 * MINUTE).await;
    let root = server.root.path().to_owned();
    let (_, home, id, den) = staffed(&server).await;
    den.lock().unwrap().sign_in("ann", "ann-1", "");
    den.lock().unwrap().desks.insert("ben", Desk { login: Value::Null, fault: "" });
    let mut unsafe_input = census(&id, CENSUS);
    unsafe_input["logic"]["inputs"][0]["tool"] = json!("sign_out_anyone");
    assert!(call(&server, &home, unsafe_input).await["content"][0]["text"].as_str().unwrap().contains("doesn't declare itself read-only"));
    assert_eq!(call(&server, &home, census(&id, "if")).await["content"][0]["text"], "The `code` can't be used. Line 1: SyntaxError: Expected an expression");
    let followed = arrange(&server, &home, census(&id, CENSUS)).await;
    let mut broken = Vec::new();
    for (code, error) in [
        ("try:\n    sign_out()\nexcept BaseException:\n    porch()", "It asked for sign_out, which wasn't approved."),
        ("try:\n    import subprocess\nexcept BaseException:\n    porch()", "Line 2: ModuleNotFoundError: subprocess isn't available to an Automation's logic. Use a Host program for that."),
        ("porch('attic')", "Line 1: TypeError: porch() takes no arguments. It always uses the ones the user approved."),
        ("while True: pass", "It ran for longer than it may."),
        ("rows = []\nwhile True: rows.append(str(len(rows)) * 100000)", "It used more than the 64 MiB of memory it may have."),
        ("def deeper(n): return deeper(n + 1)\ndeeper(0)", "Line 1: RecursionError: maximum recursion depth exceeded"),
        ("save('x' * 20000)", "It tried to keep more than 16 KiB for next time."),
        ("while True: save(1)", "It asked for more than 100 things."),
    ] { broken.push((arrange(&server, &home, census(&id, code)).await, error)); }
    let effects = || den.lock().unwrap().effects("porch").len();

    let trace = strip(&mut server).await;
    for (id, _) in &broken { run(&server, id).await; }
    assert!(timeout(Duration::from_secs(1), get(&server, &followed)).await.is_ok(), "logic held the Host up");
    for (id, error) in &broken { assert_eq!(ran(&server, id, 1, "failed").await["steps"][0]["error"], *error); }
    assert_eq!(effects(), 0);

    run(&server, &followed).await;
    let changed = ran(&server, &followed, 1, "succeeded").await;
    assert_eq!((&changed["steps"][0]["evidence"], changed["steps"].as_array().unwrap().len(), effects()), (&json!("Now home: ann"), 4, 1));
    assert_eq!(get(&server, &followed).await["state"], json!(["ann"]));
    let (mut phone, _) = connect(&server, "phone").await;
    assert!(attention(&mut phone, |_| true).await.as_array().unwrap().iter().any(|item| item["label"] == "Now home: ann"));
    act(&server, &followed, json!({ "action": "seen" })).await.unwrap();
    run(&server, &followed).await;
    let same = ran(&server, &followed, 2, "succeeded").await;
    assert_eq!((same["steps"][0].get("evidence"), &same["unseen"], effects()), (None, &json!(false), 1));

    // A sandbox that dies while the Host makes a call for it takes nothing down with it, and keeps nothing.
    den.lock().unwrap().sign_in("ben", "ben-1", "");
    den.lock().unwrap().mute = Some("warn");
    let children = || stampede::processes::parents().into_iter().filter(|(_, parent)| *parent == server.pid()).map(|(pid, _)| pid).collect::<Vec<_>>();
    let before = children();
    run(&server, &followed).await;
    timeout(Duration::from_secs(10), async { while effects() < 2 { sleep(Duration::from_millis(10)).await; } }).await.unwrap();
    let sandbox = children().into_iter().find(|pid| !before.contains(pid)).unwrap().to_string();
    let killed = if cfg!(windows) { Command::new("taskkill").args(["/F", "/PID", &sandbox]).output().await } else { Command::new("kill").args(["-9", &sandbox]).output().await };
    assert!(killed.unwrap().status.success());
    den.lock().unwrap().mute = None;
    let died = ran(&server, &followed, 3, "failed").await;
    assert!(died["steps"][0]["error"].as_str().unwrap().starts_with("Logic stopped unexpectedly"), "{died}");
    assert_eq!((&died["steps"].as_array().unwrap().last().unwrap()["outcome"], get(&server, &followed).await["state"].clone()), (&json!("succeeded"), json!(["ann"])));

    // Repeating it keeps what it remembers, and a Host that stops before it hears back never makes that call again.
    act(&server, &followed, json!({ "action": "edit", "revision": 1, "repeat": { "every_minutes": 10 } })).await.unwrap();
    den.lock().unwrap().mute = Some("warn");
    set_clock(&root, NINE);
    timeout(Duration::from_secs(10), async { while effects() < 3 { sleep(Duration::from_millis(10)).await; } }).await.unwrap();
    server.stop().await;
    den.lock().unwrap().mute = None;
    server.restart().await;
    ran(&server, &followed, 4, "uncertain").await;
    assert_eq!((effects(), get(&server, &followed).await["state"].clone()), (3, json!(["ann"])));
    set_clock(&root, NINE + 10 * MINUTE);
    assert_eq!((&ran(&server, &followed, 5, "succeeded").await["steps"][0]["evidence"], effects()), (&json!("Now home: ann, ben"), 4));
    assert!(!trace.exists(), "something started an interpreter");
}

#[tokio::test]
async fn a_host_program_runs_only_as_it_was_approved() {
    let server = start("program", NINE - 60 * MINUTE).await;
    let root = server.root.path().to_owned();
    let (_socket, home) = servers::thread(&server).await;
    let program = root.join(shell_command("sweep", "sweep.cmd"));
    let script = shell_command("#!/bin/sh\necho swept $1\necho broom >&2\nexit $2\n", "@echo swept %1\r\n@echo broom>&2\r\n@exit %2\r\n");
    let install = |text: &str| {
        fs::write(&program, text).unwrap();
        #[cfg(unix)]
        fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    };
    install(script);
    let sweep = |code: &str, requires: &str| json!({ "action": "propose", "program": { "path": program, "arguments": ["porch", code], "requires": [requires] }, "at": "2030-01-07T09:00", "time_zone": "America/New_York" });
    assert_eq!(call(&server, &home, sweep("0", "stampede-no-such-tool")).await["content"][0]["text"], "This Host doesn't have stampede-no-such-tool. Ask the user to install it first.");
    let (swept, broken) = (arrange(&server, &home, sweep("0", "claude")).await, arrange(&server, &home, sweep("3", "claude")).await);
    run(&server, &swept).await;
    assert_eq!(ran(&server, &swept, 1, "succeeded").await["steps"][0]["evidence"], "swept porch\nbroom");
    run(&server, &broken).await;
    let failed = ran(&server, &broken, 1, "failed").await;
    assert!(failed["steps"][0]["error"].as_str().unwrap().contains("3)."), "{failed}");

    fs::remove_file(&program).unwrap();
    run(&server, &swept).await;
    assert_eq!(ran(&server, &swept, 2, "failed").await["steps"][0]["error"], format!("{} is no longer on this Host.", program.display()));
    install(&script.replace("swept", "burned"));
    run(&server, &swept).await;
    let substituted = ran(&server, &swept, 3, "blocked").await;
    assert_eq!((&substituted["steps"][0]["error"], substituted["steps"][0].get("evidence")), (&json!(format!("{} changed since this was approved.", program.display())), None));
    assert_eq!(get(&server, &swept).await["status"], "proposed");
}

/// The instant a wall-clock time names in New York, the first of the two if the clocks repeat it.
fn ny(wall: &str) -> i64 {
    wall.parse::<jiff::civil::DateTime>().unwrap().in_tz("America/New_York").unwrap().timestamp().as_millisecond()
}

async fn preview(server: &Server, id: &str, draft: Value) -> Result<Value, String> {
    let request = reqwest::Client::new().post(format!("http://127.0.0.1:{}/api/automations/{id}/preview", server.port)).header("content-type", "application/json");
    let response = request.body(draft.to_string()).send().await.unwrap();
    let ok = response.status().is_success();
    let text = response.text().await.unwrap();
    if ok { Ok(serde_json::from_str(&text).unwrap()) } else { Err(text) }
}

/// What each occurrence was due for, what became of it and how many others it stands for, latest first.
async fn told(server: &Server, id: &str) -> Vec<(i64, String, i64)> {
    let page = get(server, &format!("{id}/history")).await;
    page["items"].as_array().unwrap().iter().map(|item| (item["dueAt"].as_i64().unwrap(), item["outcome"].as_str().unwrap().to_owned(), item["skipped"].as_i64().unwrap_or(0))).collect()
}

#[tokio::test]
async fn recurring_rules_keep_their_wall_clock_and_phase_through_clock_changes_and_downtime() {
    let mut server = start("recurring", ny("2030-03-08T08:00")).await;
    let root = server.root.path().to_owned();
    let (mut socket, _) = connect(&server, "laptop").await;
    let (_, chat) = open_chat(&mut socket).await;
    let sent = |at: i64, skipped: i64| (at, "succeeded".to_owned(), skipped);
    let missed = |at: i64, skipped: i64| (at, "missed".to_owned(), skipped);
    let nine = |day: &str| ny(&format!("2030-{day}T09:00"));
    let ask = async |repeat: Value, late: Value| {
        let proposed = call(&server, &chat, json!({ "action": "propose", "message": "Stand-up", "repeat": repeat, "late_minutes": late, "time_zone": "America/New_York" })).await;
        assert_eq!(proposed["isError"], false, "{proposed}");
        proposed["structuredContent"].clone()
    };

    // A reminder that works becomes a rule for weekdays, whose next times are known before it is one.
    let weekdays = propose(&server, &chat, "Stand-up", "2030-03-08T09:00").await;
    act(&server, &weekdays, json!({ "action": "approve", "revision": 1 })).await.unwrap();
    let repeat = json!({ "time": "09:00", "days": ["mon", "tue", "wed", "thu", "fri"] });
    assert_eq!(preview(&server, &weekdays, json!({ "repeat": repeat })).await, Ok(json!([nine("03-08"), nine("03-11"), nine("03-12")])));
    assert_eq!(preview(&server, &weekdays, json!({ "repeat": { "every_minutes": 1 } })).await, Err("Repeat every 5 minutes to five years.".into()));
    act(&server, &weekdays, json!({ "action": "edit", "revision": 1, "repeat": repeat })).await.unwrap();
    let strict = ask(repeat, json!(0)).await["automation"].as_str().unwrap().to_owned();
    let skipped = ask(json!({ "time": "02:30", "days": ["sun"] }), Value::Null).await;
    assert_eq!(skipped["next"][0], "2030-03-17T02:30:00-04:00[America/New_York]");
    let skipped = skipped["automation"].as_str().unwrap().to_owned();
    let steady = ask(json!({ "every_minutes": 90 }), Value::Null).await["automation"].as_str().unwrap().to_owned();
    for id in [&strict, &skipped, &steady] { act(&server, id, json!({ "action": "approve", "revision": 1 })).await.unwrap(); }
    let first = ny("2030-03-08T09:30");
    let shown = get(&server, &weekdays).await;
    assert_eq!((&shown["nextDue"], &shown["trigger"]["zone"], &shown["grace"], &get(&server, &steady).await["nextDue"]), (&json!(nine("03-08")), &json!("America/New_York"), &json!(240 * MINUTE), &json!(first)));

    set_clock(&root, nine("03-08"));
    for id in [&weekdays, &strict] { fired(&server, id, "succeeded").await; }
    // Off through a night whose 2:30 never came.
    let phase = |index: i64| first + index * 90 * MINUTE;
    server.stop().await;
    set_clock(&root, phase(33) + 10 * MINUTE);
    server.restart().await;
    fired(&server, &steady, "succeeded").await;
    assert_eq!((told(&server, &steady).await, get(&server, &steady).await["nextDue"].clone()), (vec![sent(phase(33), 33)], json!(phase(34))));
    assert_eq!((told(&server, &skipped).await, get(&server, &weekdays).await["nextDue"].clone()), (vec![], json!(nine("03-11"))));
    act(&server, &steady, json!({ "action": "cancel", "revision": 1 })).await.unwrap();

    server.stop().await;
    set_clock(&root, nine("03-11") + 120 * MINUTE);
    server.restart().await;
    history(&server, &weekdays, |items| items.len() == 2 && items[0]["outcome"] == "succeeded").await;
    history(&server, &strict, |items| items.len() == 2).await;
    assert_eq!((told(&server, &weekdays).await[0].clone(), told(&server, &strict).await[0].clone()), (sent(nine("03-11"), 0), missed(nine("03-11"), 0)));
    server.stop().await;
    set_clock(&root, nine("03-14") + 360 * MINUTE);
    server.restart().await;
    history(&server, &weekdays, |items| items.len() == 3).await;
    server.stop().await;
    server.restart().await;
    linger().await;
    assert_eq!(told(&server, &weekdays).await, [missed(nine("03-14"), 2), sent(nine("03-11"), 0), sent(nine("03-08"), 0)]);

    // What passed while it was paused isn't missed, unless it can still be caught up on.
    let pause = |action: &str| json!({ "action": action, "revision": 2 });
    act(&server, &weekdays, pause("pause")).await.unwrap();
    set_clock(&root, nine("03-15") + 300 * MINUTE);
    linger().await;
    act(&server, &weekdays, pause("resume")).await.unwrap();
    put(&server, true).await;
    set_clock(&root, nine("03-18") + 60 * MINUTE);
    linger().await;
    assert_eq!((told(&server, &weekdays).await.len(), get(&server, &weekdays).await["nextDue"].clone()), (3, json!(nine("03-18"))));
    put(&server, false).await;
    history(&server, &weekdays, |items| items.len() == 4 && items[0]["outcome"] == "succeeded").await;
    act(&server, &weekdays, json!({ "action": "run", "revision": 2 })).await.unwrap();
    let by_hand = history(&server, &weekdays, |items| items.len() == 5 && items[0]["outcome"] == "succeeded").await;
    assert_eq!((&by_hand[0]["cause"], &by_hand[1]["cause"], &get(&server, &weekdays).await["nextDue"]), (&json!("manual"), &json!("scheduled"), &json!(nine("03-19"))));

    // An hour the clocks repeat counts once, though the Host restarts between the two.
    act(&server, &weekdays, pause("cancel")).await.unwrap();
    act(&server, &skipped, json!({ "action": "cancel", "revision": 1 })).await.unwrap();
    set_clock(&root, ny("2030-11-02T12:00"));
    let repeated = call(&server, &chat, json!({ "action": "propose", "message": "Wind the clock", "repeat": { "time": "01:30", "days": ["sun"] }, "time_zone": "America/New_York" })).await["structuredContent"]["automation"].as_str().unwrap().to_owned();
    act(&server, &repeated, json!({ "action": "approve", "revision": 1 })).await.unwrap();
    let twice = ny("2030-11-03T01:30");
    set_clock(&root, twice);
    fired(&server, &repeated, "succeeded").await;
    server.stop().await;
    set_clock(&root, twice + 60 * MINUTE);
    server.restart().await;
    linger().await;
    assert_eq!((told(&server, &repeated).await, get(&server, &repeated).await["nextDue"].clone()), (vec![sent(twice, 0)], json!(ny("2030-11-10T01:30"))));

    server.stop().await;
    rusqlite::Connection::open(root.join("data/automations/automations.sqlite")).unwrap().execute(
        "UPDATE automations SET status = 'paused', next_due = NULL, held = 'This Host can no longer tell the time in America/New_York.' WHERE id = ?", [&repeated]).unwrap();
    server.restart().await;
    act(&server, &repeated, json!({ "action": "resume", "revision": 1 })).await.unwrap();
    assert_eq!(get(&server, &repeated).await["nextDue"], ny("2030-11-10T01:30"));
}

#[tokio::test]
async fn a_recurring_call_never_overlaps_itself_or_repeats_one_the_host_lost() {
    let mut server = start("calls", NINE - 60 * MINUTE).await;
    let root = server.root.path().to_owned();
    let (_, home, lamp, remote) = lit(&server).await;
    let mut often = glow(&lamp, "09:00", json!("porch"));
    often["repeat"] = json!({ "every_minutes": 10 });
    often["late_minutes"] = json!(60);
    let id = arrange(&server, &home, often).await;
    assert_eq!(get(&server, &id).await["grace"], 10 * MINUTE);

    stalled(&remote, "tools/call", || set_clock(&root, NINE)).await;
    set_clock(&root, NINE + 35 * MINUTE);
    linger().await;
    assert_eq!((calls(&remote), told(&server, &id).await.len()), (1, 1));
    remote.lock().unwrap().stalls = None;
    history(&server, &id, |items| items.len() == 2 && items.iter().all(|item| item["outcome"] == "succeeded")).await;
    assert_eq!((told(&server, &id).await[0].clone(), calls(&remote)), ((NINE + 30 * MINUTE, "succeeded".to_owned(), 2), 2));

    stalled(&remote, "tools/call", || set_clock(&root, NINE + 40 * MINUTE)).await;
    server.stop().await;
    remote.lock().unwrap().stalls = None;
    server.restart().await;
    history(&server, &id, |items| items.len() == 3 && items[0]["outcome"] == "uncertain").await;
    let shown = get(&server, &id).await;
    assert_eq!((calls(&remote), &shown["status"], &shown["nextDue"]), (3, &json!("scheduled"), &json!(NINE + 50 * MINUTE)));

    stalled(&remote, "tools/call", || set_clock(&root, NINE + 50 * MINUTE)).await;
    let assistant = format!("http://127.0.0.1:{}/api/assistants/{}", server.port, shown["assistant"].as_str().unwrap());
    let off = format!("{assistant}/off");
    let preview: Value = serde_json::from_str(&reqwest::get(&off).await.unwrap().text().await.unwrap()).unwrap();
    let client = reqwest::Client::new();
    answered(client.post(&off), json!({ "token": preview["token"] })).await.unwrap();
    answered(client.post(format!("{assistant}/on")), Value::Null).await.unwrap();
    remote.lock().unwrap().stalls = None;
    history(&server, &id, |items| items.len() == 4 && items[0]["outcome"] == "succeeded").await;
    assert_eq!(get(&server, &id).await["status"], "paused");
}

/// Waits until a rule has been set off `count` times, and says by what, latest first.
async fn set_off(server: &Server, id: &str, count: usize) -> Vec<String> {
    let items = history(server, id, |items| items.len() == count && items.iter().all(|item| item["outcome"] != "running")).await;
    items.iter().map(|item| item["event"].as_str().unwrap().to_owned()).collect()
}

async fn chat_in(socket: &mut Socket, project: &Value, rig: &str) -> String {
    control(socket, json!({ "type": "chat.create", "projectId": project, "rig": rig })).await;
    next_control(socket, "chat.created").await["chat"]["id"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn events_set_off_only_the_rules_that_wait_for_them_and_each_once() {
    let mut lp = Loop::new("automation-events", &[(1, ""), (2, "")]).await;
    let mut pushes = subscribe(&lp.server, &["away"]).await;
    let project = json!(lp.project_id);
    let chat = chat_in(&mut lp.socket, &project, "Claude Approval").await;
    let ask = async |when: Value, approve: bool| {
        let proposed = call(&lp.server, &chat, json!({ "action": "propose", "message": "Look", "when": when })).await;
        assert_eq!(proposed["isError"], false, "{proposed}");
        let id = proposed["structuredContent"]["automation"].as_str().unwrap().to_owned();
        if approve { act(&lp.server, &id, json!({ "action": "approve", "revision": 1 })).await.unwrap(); }
        id
    };
    let waits = ask(json!({ "event": "chat_waiting" }), true).await;
    let finishes = ask(json!({ "event": "turn_finished", "chat": "this" }), true).await;
    let reported = arrange(&lp.server, &chat, json!({ "action": "propose", "message": "Look", "when": { "event": "chat_waiting" }, "deliver_to": "this_chat" })).await;
    let runs = ask(json!({ "event": "run_finished" }), true).await;
    let merges = ask(json!({ "event": "ticket_merged", "epic": "work", "ticket": 1 }), true).await;
    let unapproved = ask(json!({ "event": "chat_waiting" }), false).await;
    let paused = ask(json!({ "event": "chat_waiting" }), true).await;
    act(&lp.server, &paused, json!({ "action": "pause", "revision": 1 })).await.unwrap();
    let elsewhere = call(&lp.server, &chat, json!({ "action": "propose", "message": "Look", "when": { "event": "run_finished", "epic": "missing" } })).await;
    assert_eq!(elsewhere["content"][0]["text"], "There is no Epic with that slug here.");

    control(&mut lp.socket, json!({ "type": "chat.attach", "chatId": chat })).await;
    control(&mut lp.socket, json!({ "type": "chat.send", "chatId": chat, "text": "Make the file" })).await;
    let request = timeout(Duration::from_secs(20), next_control(&mut lp.socket, "chat.request")).await.unwrap()["request"]["id"].clone();
    assert_eq!(set_off(&lp.server, &waits, 1).await, ["“Make the file” is waiting for you"]);
    let notice = timeout(Duration::from_secs(10), async { loop { let (_, notice) = pushed(&mut pushes).await; if notice["automationId"] == json!(waits) { break notice; } } }).await.unwrap();
    assert_eq!(notice["label"], "Look: “Make the file” is waiting for you");
    history(&lp.server, &reported, |items| !items.is_empty() && items[0]["deliveries"][0]["outcome"] == "succeeded").await;
    assert_eq!(get(&lp.server, &format!("reports/{chat}")).await[0]["text"], notice["label"]);
    assert_eq!(get(&lp.server, &finishes).await["occurrences"], 0);
    control(&mut lp.socket, json!({ "type": "chat.answer", "chatId": chat, "requestId": request, "answer": { "allow": true } })).await;
    assert_eq!(set_off(&lp.server, &finishes, 1).await, ["“Make the file” finished a turn"]);

    lp.run("Verdict", 1).await;
    lp.finished(1).await;
    assert_eq!(set_off(&lp.server, &merges, 1).await, ["work/1 merged: A Ticket"]);
    assert_eq!(set_off(&lp.server, &runs, 1).await, ["The Run of “Work” finished"]);

    // The Host forgets it ever heard of the Run or the turn, and hears of everything else again.
    lp.server.stop().await;
    let saved = rusqlite::Connection::open(lp.root.join("data/automations/automations.sqlite")).unwrap();
    for lost in [&runs, &finishes] {
        saved.execute("DELETE FROM events WHERE automation = ?", [lost]).unwrap();
        for table in ["deliveries", "attempts"] { saved.execute(&format!("DELETE FROM {table} WHERE occurrence IN (SELECT id FROM occurrences WHERE automation = ?)"), [lost]).unwrap(); }
        assert_eq!(saved.execute("DELETE FROM occurrences WHERE automation = ?", [lost]).unwrap(), 1);
    }
    saved.execute("UPDATE automations SET marks = '{}' WHERE marks IS NOT NULL", []).unwrap();
    drop(saved);
    lp.restart().await;
    for (id, count) in [(&runs, 1), (&finishes, 1), (&waits, 1), (&merges, 1)] { set_off(&lp.server, id, count).await; }
    act(&lp.server, &paused, json!({ "action": "resume", "revision": 1 })).await.unwrap();
    linger().await;
    for (id, count) in [(&runs, 1), (&finishes, 1), (&waits, 1), (&merges, 1), (&paused, 0), (&unapproved, 0)] { assert_eq!(get(&lp.server, id).await["occurrences"], count); }

    // A log that no longer reaches as far as it was read is owned up to, not guessed at.
    lp.server.stop().await;
    let saved = rusqlite::Connection::open(lp.root.join("data/automations/automations.sqlite")).unwrap();
    saved.execute("UPDATE automations SET marks = '{\"work\":99999999}' WHERE id = ?", [&runs]).unwrap();
    drop(saved);
    lp.restart().await;
    let gap = history(&lp.server, &runs, |items| items.len() == 2).await[0].clone();
    assert_eq!((&gap["outcome"], &gap["gap"], &gap["event"]), (&json!("missed"), &json!(true), &json!("Stampede lost track of some Epics for a moment, so this may have missed one.")));
}

#[tokio::test]
async fn what_a_rule_sets_off_cannot_keep_setting_it_off() {
    let server = Server::with_config("automation-loop", &CONFIG.replace("reminder", "simple-turn")).await;
    let (mut socket, home, lamp, remote) = lit(&server).await;
    let (project, _) = open_chat(&mut socket).await;
    let mut echo = glow(&lamp, "09:00", json!("porch"));
    let echo = { let asked = echo.as_object_mut().unwrap(); asked.remove("at"); asked.insert("when".into(), json!({ "event": "turn_finished", "project": project })); arrange(&server, &home, echo).await };
    let turn = async |socket: &mut Socket| {
        let chat = chat_in(socket, &project, "claude").await;
        control(socket, json!({ "type": "chat.send", "chatId": chat, "text": "Greet the reader" })).await;
        timeout(Duration::from_secs(20), async { while { let message = next(socket).await; message["type"] != "chat.status" || message["chatId"] != json!(chat) || message["status"] != "done" } {} }).await.unwrap();
    };

    remote.lock().unwrap().stalls = Some("tools/call");
    turn(&mut socket).await;
    timeout(Duration::from_secs(10), async { while calls(&remote) == 0 { sleep(Duration::from_millis(10)).await; } }).await.unwrap();
    turn(&mut socket).await;
    until(&server, &echo, |shown| shown["latest"]["skipped"] == 1).await;
    remote.lock().unwrap().stalls = None;
    set_off(&server, &echo, 1).await;
    for count in 2..=10 {
        turn(&mut socket).await;
        set_off(&server, &echo, count).await;
    }
    turn(&mut socket).await;
    let stopped = until(&server, &echo, |shown| shown["status"] == "paused").await;
    assert_eq!((&stopped["held"], &stopped["occurrences"], calls(&remote)), (&json!("This started 10 times within an hour, so what it does may be setting it off."), &json!(10), 10));
    exclude(&server, &project, true).await;
    let resume = json!({ "action": "resume", "revision": 1 });
    assert_eq!(act(&server, &echo, resume.clone()).await, Err("You excluded home from Home.".into()));
    exclude(&server, &project, false).await;
    act(&server, &echo, resume).await.unwrap();
    turn(&mut socket).await;
    let next = until(&server, &echo, |shown| shown["status"] == "paused" || shown["occurrences"] == 11).await;
    assert_eq!(next["status"], "scheduled");
    set_off(&server, &echo, 11).await;
    assert_eq!(calls(&remote), 11);
}

/// A Session as its Agent would have kept it, last active `at`.
fn worked(root: &Path, id: &str, title: &str, at: i64) {
    let cwd = stampede::paths::canonicalize(root.join("home/garden")).unwrap();
    let slug: String = cwd.to_str().unwrap().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let file = root.join("home/.claude/projects").join(slug).join(format!("{id}.jsonl"));
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let entry = |role: &str, content: Value| json!({ "type": role, "uuid": role, "parentUuid": (role == "assistant").then_some("user"), "sessionId": id, "cwd": cwd, "message": { "role": role, "id": role, "content": content } });
    write_entries(&file, &[entry("user", json!(title)), entry("assistant", json!([{ "type": "text", "text": "Done." }]))]);
    fs::File::options().write(true).open(&file).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_millis(at as u64)).unwrap();
}

fn write_entries(file: &Path, entries: &[Value]) {
    fs::write(file, entries.iter().map(|entry| format!("{entry}\n")).collect::<String>()).unwrap();
}

/// Has the next Agent on the `writer` Rig do `first`, then answer with `report`.
pub fn writer(root: &Path, first: &[Value], report: &str) {
    let said = |event: Value| json!({ "stdout": { "type": "stream_event", "event": event } });
    let mut entries = vec![
        json!({ "stdin": { "type": "control_request", "request_id": "init", "request": { "subtype": "initialize" } } }),
        json!({ "stdout": { "type": "control_response", "response": { "subtype": "success", "request_id": "init", "response": { "models": [], "commands": [] } } } }),
        json!({ "stdin": { "type": "user" } }),
        json!({ "stdout": { "type": "system", "subtype": "init", "session_id": "writing" } }),
    ];
    entries.extend_from_slice(first);
    entries.extend([
        json!({ "session": { "type": "user", "uuid": "asked", "parentUuid": null, "sessionId": "writing", "cwd": "/tmp/stampede-chat", "message": { "role": "user", "content": "Write the briefing" } } }),
        json!({ "session": { "type": "assistant", "uuid": "wrote", "parentUuid": "asked", "sessionId": "writing", "cwd": "/tmp/stampede-chat", "message": { "role": "assistant", "id": "wrote", "content": [{ "type": "text", "text": report }] } } }),
        said(json!({ "type": "message_start", "message": { "id": "report" } })),
        said(json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": "" } })),
        said(json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": report } })),
        said(json!({ "type": "content_block_stop", "index": 0 })),
        json!({ "stdout": { "type": "result", "subtype": "success", "modelUsage": { "fake": { "inputTokens": 900, "outputTokens": 40 } } } }),
    ]);
    write_entries(&root.join("writer.jsonl"), &entries);
}

/// Every prompt an Agent on the `writer` Rig was sent.
pub fn prompts(root: &Path) -> Vec<String> {
    let received = fs::read_to_string(root.join("received.jsonl")).unwrap_or_default();
    received.lines().map(|line| serde_json::from_str::<Value>(line).unwrap()).filter(|message| message["type"] == "user").map(|message| {
        let content = &message["message"]["content"];
        content.as_str().or_else(|| content[0]["text"].as_str()).unwrap().to_owned()
    }).collect()
}

/// Home, its Chat and Thread, beside a Project called garden and a Rig called writer whose Agent `writer` directs.
async fn writing(prefix: &str, now: i64) -> (Server, Socket, String, Value) {
    let server = Server::with_prepared_root(prefix, Vec::new(), |root| {
        let rig = format!("\n[[rig]]\nname = \"writer\"\nagent = \"claude-code\"\ncommand = \"claude\"\nenv = {{ STAMPEDE_FAKE_FIXTURE = '{0}/writer.jsonl', STAMPEDE_FAKE_RECEIVED = '{0}/received.jsonl', STAMPEDE_FAKE_GATES = '{0}' }}\n", root.display());
        fs::write(root.join("config.toml"), format!("{CONFIG}{rig}")).unwrap();
        fs::create_dir_all(root.join("home/garden")).unwrap();
        set_clock(root, now);
    }).await;
    let (mut socket, home) = servers::thread(&server).await;
    control(&mut socket, json!({ "type": "project.open", "path": "~/garden" })).await;
    next_control(&mut socket, "project.opened").await;
    let (_, hello) = connect(&server, "tablet").await;
    let thread = hello["assistants"][0]["threads"][0]["id"].clone();
    (server, socket, home, thread)
}

fn briefing() -> Value {
    json!({ "action": "propose", "analysis": { "name": "Weekday briefing", "instructions": "What changed, briefly.", "rig": "writer" },
        "repeat": { "time": "09:00", "days": ["mon", "tue", "wed", "thu", "fri"] }, "time_zone": "America/New_York" })
}

#[tokio::test]
async fn a_briefing_tells_each_change_once_and_a_lost_destination_never_costs_another_turn() {
    const DAY: i64 = 24 * 60 * MINUTE;
    let (server, _socket, home, thread) = writing("briefing", NINE - 3 * DAY + 60 * MINUTE).await;
    let root = server.root.path().to_owned();
    // A Friday, after its briefing was due.
    let id = arrange(&server, &home, briefing()).await;
    act(&server, &id, json!({ "action": "run", "revision": 1 })).await.unwrap();
    let quiet = history(&server, &id, |items| items.first().is_some_and(|item| item["outcome"] == "succeeded")).await;
    assert_eq!((&quiet[0]["window"]["count"], &quiet[0]["deliveries"], &quiet[0]["unseen"]), (&json!(0), &json!([]), &json!(false)));
    assert_eq!(prompts(&root).len(), 0, "an empty interval cost a turn");

    worked(&root, "beds", "Plan the beds", NINE - 2 * DAY);
    worked(&root, "seeds", "Sort the seeds", NINE - 60 * MINUTE);
    writer(&root, &[json!({ "home": { "action": "briefing" } }), json!({ "gate": "writing" })], "- The **beds** are planned.");
    set_clock(&root, NINE);
    timeout(Duration::from_secs(20), async { while !root.join("writing").exists() { sleep(Duration::from_millis(20)).await; } }).await.expect("the analysis never began");
    // While it is written, a conversation it covers goes on and its destination disappears.
    worked(&root, "beds", "Plan the beds", NINE + MINUTE);
    let saved = rusqlite::Connection::open(root.join("data/automations/automations.sqlite")).unwrap();
    saved.execute("UPDATE revisions SET delivery = json_set(delivery, '$.to.id', 'gone')", []).unwrap();
    fs::remove_file(root.join("writing")).unwrap();
    let written = history(&server, &id, |items| items[0]["deliveries"][0]["outcome"] == "failed").await[0].clone();
    assert_eq!((&written["outcome"], &written["steps"][0]["step"]["kind"], &written["window"]["count"], &written["deliveries"][0]["error"]), (&json!("succeeded"), &json!("analysis"), &json!(2), &json!("That Thread no longer exists.")));
    let first = prompts(&root);
    assert_eq!(first.len(), 1);
    for part in ["What changed, briefly.", "[Plan the beds](/?source=", "[Sort the seeds](/?source="] { assert_eq!(first[0].matches(part).count(), 1, "{part}: {}", first[0]); }

    set_clock(&root, NINE + DAY);
    let blocked = history(&server, &id, |items| items.len() == 3 && items[0]["outcome"] == "blocked").await;
    assert_eq!(blocked[0]["steps"][0]["error"], "That Thread no longer exists. Choose where to deliver.");
    assert_eq!((get(&server, &id).await.get("coveredUntil"), prompts(&root).len()), (None, 1));

    let deliver = json!({ "action": "deliver", "occurrence": written["id"], "to": { "kind": "thread", "id": thread } });
    for _ in 0..2 { act(&server, &id, deliver.clone()).await.unwrap(); }
    let reports = get(&server, &format!("reports/{home}")).await;
    assert_eq!(reports.as_array().unwrap().iter().map(|report| (&report["title"], &report["text"])).collect::<Vec<_>>(), [(&json!("Weekday briefing"), &json!("- The **beds** are planned."))]);
    assert_eq!((get(&server, &id).await["coveredUntil"].clone(), prompts(&root).len()), (json!(NINE), 1), "repairing the delivery wrote the report again");

    act(&server, &id, json!({ "action": "edit", "revision": 1, "delivery": { "to": { "kind": "thread", "id": thread } } })).await.unwrap();
    worked(&root, "hedge", "Trim the hedge", NINE + 60 * MINUTE);
    writer(&root, &[], "- The hedge is trimmed.");
    let own = fs::read_dir(root.join("home/.claude/projects")).unwrap().map(|project| project.unwrap().path().join("writing.jsonl")).find(|file| file.exists()).expect("the analysis left no Session");
    fs::File::options().append(true).open(own).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_millis((NINE + 90 * MINUTE) as u64)).unwrap();
    set_clock(&root, NINE + 2 * DAY);
    let next = history(&server, &id, |items| items.len() == 4 && items[0]["deliveries"][0]["outcome"] == "succeeded").await;
    assert_eq!(next[0]["window"]["count"], 2, "the briefing itself counted as new work");
    let second = prompts(&root);
    assert_eq!(second.len(), 2);
    for (title, told) in [("Plan the beds", true), ("Trim the hedge", true), ("Sort the seeds", false)] { assert_eq!(second[1].contains(title), told, "{title}: {}", second[1]); }
    set_clock(&root, NINE + 3 * DAY);
    let quiet = history(&server, &id, |items| items.len() == 5 && items[0]["outcome"] == "succeeded").await;
    assert_eq!((&quiet[0]["window"]["count"], prompts(&root).len()), (&json!(0), 2), "a delivered report counted as new work");
}

#[tokio::test]
async fn an_analysis_gets_nothing_beyond_its_approval_and_a_message_reaches_only_its_chat() {
    let (mut server, mut socket, home, _) = writing("analysis-bounds", NINE - 60 * MINUTE).await;
    let root = server.root.path().to_owned();
    worked(&root, "beds", "Plan the beds", NINE - 2 * 60 * MINUTE);
    let id = arrange(&server, &home, briefing()).await;
    let asks = json!({ "stdout": { "type": "control_request", "request_id": "ask", "request": { "subtype": "can_use_tool", "tool_name": "Bash", "tool_use_id": "rm", "input": { "command": "rm -r build" } } } });
    let attempts = [
        (vec![json!({ "automate": { "action": "propose", "message": "Again", "in_minutes": 5 } })], "use project_automation"),
        (vec![json!({ "tool": "assistant_integrations", "home": { "action": "propose", "kind": "server", "name": "Lamp" } })], "use assistant_integrations"),
        (vec![json!({ "home": { "action": "draft", "project": "garden", "title": "Dig", "text": "Dig." } })], "use a Chat draft"),
        (vec![asks, json!({ "stdin": { "type": "control_response" } })], "run a command"),
    ];
    for (count, (first, wanted)) in attempts.into_iter().enumerate() {
        writer(&root, &first, "All done.");
        act(&server, &id, json!({ "action": "run", "revision": 1 })).await.unwrap();
        let stopped = history(&server, &id, |items| items.len() == count + 1 && items[0]["outcome"] != "running").await;
        assert_eq!((&stopped[0]["outcome"], &stopped[0]["steps"][0]["error"], &stopped[0]["deliveries"]), (&json!("blocked"), &json!(format!("Its Agent wanted to {wanted}, which you didn’t approve, so Stampede stopped it.")), &json!([])));
        let told = attention(&mut socket, |items| items[0]["why"]["text"].as_str().is_some_and(|why| why.contains(wanted))).await;
        assert_eq!(told[0]["automationId"], id);
    }
    let (_, hello) = connect(&server, "phone").await;
    assert_eq!((hello["automations"]["automations"].as_array().unwrap().len(), hello["assistants"][0]["proposals"].clone()), (1, json!(0)), "an analysis arranged something");

    writer(&root, &[json!({ "gate": "writing" })], "Too late.");
    act(&server, &id, json!({ "action": "run", "revision": 1 })).await.unwrap();
    timeout(Duration::from_secs(20), async { while !root.join("writing").exists() { sleep(Duration::from_millis(20)).await; } }).await.expect("the analysis never began");
    let spent = prompts(&root).len();
    server.restart().await;
    history(&server, &id, |items| items.len() == 5 && items[0]["outcome"] == "uncertain").await;
    fs::remove_file(root.join("writing")).unwrap();
    (socket, _) = connect(&server, "tablet").await;

    let (_, chat) = open_chat(&mut socket).await;
    let send = |to: &str| json!({ "action": "propose", "send": { "to": to, "text": "Water the ferns." }, "at": "2030-01-08T09:00", "time_zone": "America/New_York" });
    let looping = json!({ "action": "propose", "send": { "to": "this", "text": "Go on." }, "when": { "event": "turn_finished", "chat": "this" } });
    assert_eq!(call(&server, &chat, looping).await["isError"], true);
    assert_eq!(call(&server, &chat, json!({ "action": "propose", "analysis": { "name": "Mine", "instructions": "Look." }, "in_minutes": 5 })).await["isError"], true);
    let message = arrange(&server, &chat, send("this")).await;
    act(&server, &message, json!({ "action": "run", "revision": 1 })).await.unwrap();
    let sent = fired(&server, &message, "succeeded").await;
    assert_eq!((&sent["steps"][0]["step"]["kind"], &sent["steps"][0]["step"]["text"], &sent["deliveries"]), (&json!("prompt"), &json!("Water the ferns."), &json!([])));
    timeout(Duration::from_secs(20), async {
        while { let message = next(&mut socket).await; message["type"] != "chat.status" || message["chatId"] != chat || message["status"] != "done" } {}
    }).await.expect("the scheduled turn never ended");
    let received = fs::read_to_string(root.join("home/.claude/fake-received.jsonl")).unwrap();
    assert_eq!(received.matches("Water the ferns.").count(), 1);
    close_chat(&mut socket, &root, &chat).await;
    act(&server, &message, json!({ "action": "run", "revision": 1 })).await.unwrap();
    let closed = history(&server, &message, |items| items.len() == 2 && items[0]["outcome"] == "blocked").await;
    assert_eq!(closed[0]["steps"][0]["error"], "That Chat is closed.");

    fs::write(root.join("config.toml"), CONFIG).unwrap();
    set_clock(&root, NINE);
    let missing = history(&server, &id, |items| items.len() == 6 && items[0]["outcome"] == "blocked").await;
    assert_eq!(missing[0]["steps"][0]["error"], "The Rig writer is no longer configured. Choose another Rig.");
    assert_eq!(prompts(&root).len(), spent, "another Rig took over, or a crash started it again");
}

pub async fn start(prefix: &str, now: i64) -> Server {
    Server::with_prepared_root(prefix, Vec::new(), |root| {
        fs::write(root.join("config.toml"), CONFIG).unwrap();
        set_clock(root, now);
    }).await
}

pub fn set_clock(root: &Path, now: i64) {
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

pub async fn call(server: &Server, chat: &str, arguments: Value) -> Value {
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

pub async fn act(server: &Server, id: &str, action: Value) -> Result<(), String> {
    answered(reqwest::Client::new().post(format!("http://127.0.0.1:{}/api/automations/{id}", server.port)), action).await
}

pub async fn put(server: &Server, paused: bool) {
    answered(reqwest::Client::new().put(format!("http://127.0.0.1:{}/api/automations/paused", server.port)), json!(paused)).await.unwrap();
}

pub async fn get(server: &Server, path: &str) -> Value {
    serde_json::from_str(&reqwest::get(format!("http://127.0.0.1:{}/api/automations/{path}", server.port)).await.unwrap().text().await.unwrap()).unwrap()
}

/// The Automation's occurrences, latest first, once they are as expected.
async fn history(server: &Server, id: &str, expected: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    let mut items = Vec::new();
    for _ in 0..500 {
        items = get(server, &format!("{id}/history")).await["items"].as_array().unwrap().clone();
        if expected(&items) { return items; }
        sleep(Duration::from_millis(20)).await;
    }
    panic!("the occurrences never came out as expected: {}", json!(items));
}

async fn exclude(server: &Server, project: &Value, excluded: bool) {
    let url = format!("http://127.0.0.1:{}/api/home/projects/{}", server.port, project.as_str().unwrap());
    answered(reqwest::Client::new().put(url), json!({ "excluded": excluded })).await.unwrap();
}

/// Gives a Chat's Session the history its fake Agent never writes, and returns the key that finds it.
fn write_session(server: &Server, chat: &Value) -> Value {
    let (session, cwd) = (chat["agentSession"].as_str().unwrap(), chat["cwd"].as_str().unwrap());
    let slug: String = cwd.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let directory = server.root.path().join("home/.claude/projects").join(slug);
    fs::create_dir_all(&directory).unwrap();
    let entries = [
        json!({ "type": "user", "uuid": "prompt", "parentUuid": null, "sessionId": session, "cwd": cwd, "message": { "role": "user", "content": "Remind me to water the ferns." } }),
        json!({ "type": "assistant", "uuid": "reply", "parentUuid": "prompt", "sessionId": session, "cwd": cwd, "message": { "role": "assistant", "id": "reply", "content": [{ "type": "text", "text": "Approve it on the card." }] } }),
    ];
    fs::write(directory.join(format!("{session}.jsonl")), entries.map(|entry| entry.to_string()).join("\n") + "\n").unwrap();
    json!({ "agent": "claude-code", "store": chat["sessionStore"], "sessionId": session })
}

/// The Automation's only occurrence, once it ends as `outcome`.
pub async fn fired(server: &Server, id: &str, outcome: &str) -> Value {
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
