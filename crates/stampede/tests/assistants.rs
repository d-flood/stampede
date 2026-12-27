use crate::{automations::{self, MINUTE, NINE, act, arrange, prompts, put, set_clock, writer}, common, linked_chats::{Host, hold, set_up}};

use std::{collections::HashMap, fs, path::Path, process::Stdio, sync::{Arc, Mutex}, time::{Duration, SystemTime, UNIX_EPOCH}};

use axum::{Router, http::Uri};
use common::{Server, close_chat, control, git, leftovers, next, next_control};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{io::AsyncWriteExt, net::TcpStream, process::Command, time::{sleep, timeout}};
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

    control(&mut phone, json!({ "type": "thread.create", "assistantId": home["id"], "title": " Taxes ", "rig": "quiz" })).await;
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
        control(&mut phone, json!({ "type": "assistant.rig", "assistantId": home["id"], "rig": "claude", "revision": revision })).await;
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

    close_chat(&mut laptop, server.root.path(), &taxes_chat).await;
    close_chat(&mut laptop, server.root.path(), &reopened).await;
    fs::write(server.root.path().join("config.toml"), CODEX).unwrap();
    next_control(&mut laptop, "config.changed").await;
    control(&mut laptop, json!({ "type": "assistant.rig", "assistantId": home["id"], "rig": "codex", "revision": hello["assistants"][0]["revision"] })).await;
    changed(&mut laptop, |home| home["defaultRig"] == "codex").await;
    let (mut tablet, hello) = connect(server.port, "tablet").await;
    let fresh = held(&mut laptop, &general).await;
    let chat = timeout(Duration::from_secs(10), async {
        loop {
            let changed = next_control(&mut tablet, "chats.changed").await;
            if let Some(chat) = changed["chats"].as_array().unwrap().iter().find(|chat| chat["id"] == fresh && chat["rig"] == "codex") {
                break chat.clone();
            }
        }
    }).await.expect("General did not take the new Rig");
    assert_eq!((&chat["dormant"], &chat["agentSession"]), (&json!(true), &Value::Null));
    assert_eq!(earlier(&mut laptop, &general, &hello["assistants"][0]["threads"][0]["sessions"][0]["key"]).await[0], PLAN);
}

#[tokio::test]
async fn general_summarizes_on_the_outgoing_opencode_rig_outside_its_live_session() {
    let config = format!("{CLAUDE}\n[[rig]]\nname = 'first'\nagent = 'opencode'\nmodel = 'anthropic/claude-sonnet'\n");
    let server = Server::with_config("general-opencode", &config).await;
    let (mut socket, _) = connect(server.port, "laptop").await;
    control(&mut socket, json!({ "type": "assistant.enable", "rig": "first" })).await;
    let home = changed(&mut socket, |_| true).await;
    let chat = held(&mut socket, &home["threads"][0]["id"]).await;
    turn(&mut socket, &chat, &"Plant apple trees on the west slope. ".repeat(140)).await;
    control(&mut socket, json!({ "type": "assistant.rig", "assistantId": home["id"], "rig": "claude", "revision": home["revision"] })).await;
    timeout(Duration::from_secs(20), async {
        while next_control(&mut socket, "chats.changed").await["chats"][0]["rig"] != "claude" {}
    }).await.expect("General never made the switch");
    let calls = crate::chat_opencode::received(&server);
    let prompts: Vec<_> = calls.iter().filter(|call| call["path"].as_str().unwrap().ends_with("/prompt")).collect();
    let [live, summary] = prompts.as_slice() else { panic!("Expected a turn and a summary") };
    assert_ne!(live["path"], summary["path"]);
    assert!(summary["body"]["text"].as_str().unwrap().contains("Plant apple trees"));
    let session = summary["path"].as_str().unwrap().strip_suffix("/prompt").unwrap();
    assert!(calls.iter().any(|call| call["method"] == "DELETE" && call["path"] == session));
}

#[tokio::test]
async fn general_rolls_only_while_idle_and_carries_a_bounded_summary_across_rigs() {
    const START: &str = "What is the plan for the orchards?";
    const SUMMARY: &str = "We chose the west slope for the orchard. Next decide on irrigation.";
    let answer = "Apple trees. ".repeat(4_000);
    let clock = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64;
    let mut server = Server::with_prepared_root("general", Vec::new(), |root| {
        let rig = |name: &str| format!("[[rig]]\nname = '{name}'\nagent = 'claude-code'\nenv = {{ STAMPEDE_FAKE_FIXTURE = '{0}/{name}.jsonl', STAMPEDE_FAKE_RECEIVED = '{0}/{name}.received', STAMPEDE_FAKE_GATES = '{0}', STAMPEDE_FAKE_SUMMARY = '{0}/answer' }}\n", root.display());
        fs::write(root.join("config.toml"), rig("first") + &rig("next")).unwrap();
        let long = |session, prompt, more: &[&str]| {
            let mut exchanges = vec![(prompt, answer.as_str())];
            exchanges.extend(more.iter().map(|prompt| (*prompt, "Okay.")));
            let mut entries = said(session, &exchanges);
            let end = entries.pop().unwrap();
            let messages = entries.split_off(5);
            entries.pop();
            entries.extend([
                json!({ "type": "message_start", "message": { "id": "reply" } }),
                json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": answer } }),
                json!({ "type": "content_block_stop", "index": 0 }),
            ].map(|event| json!({ "stdout": { "type": "stream_event", "event": event } })));
            for (i, pair) in messages.chunks_exact(2).enumerate() {
                if i > 0 { entries.push(json!({ "stdin": { "type": "user" } })); }
                entries.extend_from_slice(pair);
                entries.push(end.clone());
            }
            entries
        };
        write_fixture(&root.join("first.jsonl"), &long("orchard", START, &["Wait for the survey."]));
        write_fixture(&root.join("next.jsonl"), &long("irrigation", "What is next?", &["Go on.", "Order the pipes."]));
        fs::write(root.join("answer"), SUMMARY).unwrap();
        set_clock(root, clock);
    }).await;
    let root = server.root.path().to_owned();
    let (mut socket, _) = connect(server.port, "laptop").await;
    control(&mut socket, json!({ "type": "assistant.enable", "rig": "first" })).await;
    let home = changed(&mut socket, |_| true).await;
    let general = home["threads"][0]["id"].clone();
    let chat = held(&mut socket, &general).await;
    turn(&mut socket, &chat, START).await;
    control(&mut socket, json!({ "type": "thread.renew", "threadId": general, "chatId": chat, "rig": "next", "revision": -1 })).await;
    assert!(next_control(&mut socket, "thread.renew.error").await["error"].as_str().unwrap().contains("General"));
    set_clock(&root, clock + 11 * MINUTE);
    reached(&root, "summary").await;
    set_clock(&root, clock);
    turn(&mut socket, &chat, "Wait for the survey.").await;
    fs::remove_file(root.join("summary")).unwrap();
    let sent = received(root.join("first.received").to_str().unwrap());
    assert_eq!(sent.len(), 3);
    assert!(sent[1].contains(START) && sent[1].len() < 30_000);
    assert_eq!(sent[2], "Wait for the survey.");
    assert_eq!(connect(server.port, "phone").await.1["chats"][0]["agentSession"], "orchard");

    control(&mut socket, json!({ "type": "assistant.rig", "assistantId": home["id"], "rig": "next", "revision": home["revision"] })).await;
    reached(&root, "summary").await;
    assert!(received(root.join("first.received").to_str().unwrap()).last().unwrap().contains("Wait for the survey."));
    fs::remove_file(root.join("summary")).unwrap();
    timeout(Duration::from_secs(10), async {
        loop {
            let current = next_control(&mut socket, "chats.changed").await["chats"][0].clone();
            if current["rig"] == "next" {
                assert_eq!((&current["id"], &current["dormant"], &current["agentSession"]), (&json!(chat), &json!(true), &Value::Null));
                break;
            }
        }
    }).await.expect("General did not take the new Rig");
    assert!(!root.join("next.received").exists());
    server.restart().await;
    let (mut socket, hello) = connect(server.port, "phone").await;
    let key = &hello["assistants"][0]["threads"][0]["sessions"][0]["key"];
    assert_eq!(earlier(&mut socket, &general, key).await, [START, &answer, "Wait for the survey.", "Okay."]);
    turn(&mut socket, &chat, "What is next?").await;
    turn(&mut socket, &chat, "Go on.").await;
    let sent = received(root.join("next.received").to_str().unwrap());
    assert!(sent[0].starts_with("What is next?") && sent[0].contains(SUMMARY) && !sent[0].contains("Apple trees"));
    assert_eq!(sent[1], "Go on.");
    let result = call(&server, &chat, "home_memory", json!({ "action": "search", "in": "summaries", "query": "irrigation" })).await;
    assert!(answered(result).contains(SUMMARY));
    assert_eq!(ask(&server, "GET", "memory", Value::Null).await["facts"], json!([]));

    let fact = saved(call(&server, &chat, "home_memory", json!({ "action": "remember", "text": "Grows pears." })).await);
    ask(&server, "POST", &format!("memory/facts/{fact}"), json!({ "action": "forget", "revision": 1 })).await;
    fs::write(root.join("answer"), "").unwrap();
    set_clock(&root, clock + 11 * MINUTE);
    reached(&root, "summary").await;
    let sent = received(root.join("next.received").to_str().unwrap());
    assert!(sent[2].contains(SUMMARY) && !sent[2].contains("Go on."));
    fs::remove_file(root.join("summary")).unwrap();
    changed(&mut socket, |home| home["threads"][0]["continuityProblem"].is_string()).await;
    assert_eq!(connect(server.port, "laptop").await.1["chats"][0]["agentSession"], "irrigation");
    fs::write(root.join("answer"), "We chose the west slope. The pipes are ordered.").unwrap();
    turn(&mut socket, &chat, "Order the pipes.").await;
    reached(&root, "summary").await;
    fs::remove_file(root.join("summary")).unwrap();
    timeout(Duration::from_secs(10), async {
        while next_control(&mut socket, "chats.changed").await["chats"][0]["dormant"] != true {}
    }).await.expect("General didn’t start fresh after idle time");
    let sent = received(root.join("next.received").to_str().unwrap());
    assert_eq!(sent[3], "Order the pipes.");
    assert!(sent[4].contains("Order the pipes."));
}

#[tokio::test]
async fn general_switches_even_when_summarizing_fails_and_can_start_clean_on_another_rig() {
    let prompt = "Plant apple trees. ".repeat(300);
    let server = Server::with_prepared_root("general-switch", Vec::new(), |root| {
        let rig = format!("[[rig]]\nname = 'first'\nagent = 'claude-code'\nenv = {{ STAMPEDE_FAKE_FIXTURE = '{0}/first.jsonl', STAMPEDE_FAKE_SUMMARY = '{0}/answer' }}\n", root.display());
        fs::write(root.join("config.toml"), rig + CODEX + CLAUDE).unwrap();
        write_fixture(&root.join("first.jsonl"), &said("orchard", &[(&prompt, "Next decide on irrigation.")]));
        fs::write(root.join("answer"), "").unwrap();
    }).await;
    let (mut socket, _) = connect(server.port, "device").await;
    control(&mut socket, json!({ "type": "assistant.enable", "rig": "first" })).await;
    let home = changed(&mut socket, |_| true).await;
    let general = &home["threads"][0]["id"];
    let chat = held(&mut socket, general).await;
    turn(&mut socket, &chat, &prompt).await;
    control(&mut socket, json!({ "type": "assistant.rig", "assistantId": home["id"], "rig": "codex", "revision": home["revision"] })).await;
    let switched = changed(&mut socket, |home| home["threads"][0]["continuityProblem"].is_string()).await;
    let (_, hello) = connect(server.port, "observer").await;
    assert_eq!(hello["chats"][0]["agent"], "codex");
    assert_eq!(hello["chats"][0]["agentSession"], Value::Null);

    close_chat(&mut socket, server.root.path(), &chat).await;
    control(&mut socket, json!({ "type": "thread.renew", "threadId": general, "chatId": chat, "rig": "claude", "revision": switched["revision"] })).await;
    let clean = changed(&mut socket, |home| home["threads"][0]["began"] == "clean").await;
    assert_eq!(clean["defaultRig"], "claude");
    let thread = &clean["threads"][0];
    assert_eq!(thread["sessions"], switched["threads"][0]["sessions"]);
    assert_eq!(thread["continuityProblem"], Value::Null);
    assert_ne!(thread["chatId"], chat);
    let (_, hello) = connect(server.port, "observer").await;
    assert_eq!(hello["chats"][0]["rig"], "claude");
    assert_eq!(hello["chats"][0]["agentSession"], Value::Null);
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

#[tokio::test]
async fn a_thread_changes_agents_with_only_what_the_user_reviewed() {
    const SECRET: &str = "The heirloom tomatoes are a surprise.";
    let scratch = tempfile::tempdir().unwrap();
    let path = |name: &str| scratch.path().join(name).display().to_string();
    let side = json!({ "stdin": { "type": "control_request", "request_id": "handoff", "request": { "subtype": "side_question" } } });
    let mut entries = said("first", &[(SECRET, "Noted.")]);
    entries.extend([
        side.clone(), json!({ "gate": "handoff" }), json!({ "stdin": { "type": "control_cancel_request", "request_id": "cancel" } }), json!({ "gate": "cancelled" }),
        side, json!({ "stdout": { "type": "control_response", "response": { "subtype": "success", "request_id": "handoff", "response": { "response": "Plan a party.", "synthetic": false } } } }),
    ]);
    write_fixture(Path::new(&path("first.jsonl")), &entries);
    let config = format!(r#"{CODEX}
[[rig]]
name = "first"
agent = "claude-code"
env = {{ STAMPEDE_FAKE_FIXTURE = '{}', STAMPEDE_FAKE_GATES = '{}' }}

[[rig]]
name = "last"
agent = "claude-code"
env = {{ STAMPEDE_FAKE_FIXTURE = "simple-turn", STAMPEDE_FAKE_RECEIVED = '{}' }}

[[rig]]
name = "broken"
agent = "codex"
env = {{ PATH = "" }}
"#, path("first.jsonl"), scratch.path().display(), path("received.jsonl"));
    let mut server = Server::with_config("assistants-agents", &config).await;
    let (mut socket, _) = connect(server.port, "device").await;
    control(&mut socket, json!({ "type": "assistant.enable", "rig": "first" })).await;
    let thread = named(&mut socket).await;
    control(&mut socket, json!({ "type": "thread.open", "threadId": thread })).await;
    let source = bound(&mut socket, &thread).await;
    turn(&mut socket, &source, SECRET).await;
    let before = holding(server.port, 1).await;

    control(&mut socket, json!({ "type": "chat.handoff", "chatId": source, "rig": "codex" })).await;
    reached(scratch.path(), "handoff").await;
    control(&mut socket, json!({ "type": "chat.handoff.cancel", "chatId": source })).await;
    fs::remove_file(scratch.path().join("handoff")).unwrap();
    reached(scratch.path(), "cancelled").await;
    fs::remove_file(scratch.path().join("cancelled")).unwrap();
    control(&mut socket, json!({ "type": "chat.handoff", "chatId": source, "rig": "codex" })).await;
    assert_eq!(next_control(&mut socket, "chat.handoff.drafted").await["text"], "Plan a party.");
    control(&mut socket, json!({ "type": "thread.renew", "threadId": thread, "chatId": source, "rig": "broken", "handoff": "Plan a party." })).await;
    next_control(&mut socket, "thread.renew.error").await;
    let (_, after) = connect(server.port, "observer").await;
    assert_eq!(after["assistants"], before["assistants"], "a cancelled, drafted or failed Handoff changed the Thread");
    let open: Vec<_> = after["chats"].as_array().unwrap().iter().filter(|chat| chat["closing"] != true).map(|chat| &chat["id"]).collect();
    assert_eq!(open, [&json!(source)]);

    let reviewed = "Plan a garden party for ten.";
    control(&mut socket, json!({ "type": "thread.renew", "threadId": thread, "chatId": source, "rig": "codex", "handoff": reviewed })).await;
    let sessions = |home: &Value| home["threads"][1]["sessions"].as_array().unwrap().clone();
    let home = changed(&mut socket, |home| sessions(home).len() == 2).await;
    let codex = home["threads"][1]["chatId"].clone();
    finished(&server, &codex).await;
    let received = fs::read_to_string(server.root.path().join("home/.codex/fake-daemon/received.jsonl")).unwrap();
    let openings: Vec<Value> = received.lines().map(|line| serde_json::from_str::<Value>(line).unwrap()).filter(|message| message["method"] == "turn/start").map(|message| message["params"]["input"][0]["text"].clone()).collect();
    assert_eq!(openings, [json!(reviewed)]);
    assert!(!received.contains("tomatoes") && !received.contains("Noted."), "the new Agent saw the old transcript: {received}");

    server.restart().await;
    let (mut socket, _) = connect(server.port, "device").await;
    control(&mut socket, json!({ "type": "thread.renew", "threadId": thread, "chatId": codex, "rig": "last" })).await;
    let home = changed(&mut socket, |home| home["threads"][1]["began"] == "clean").await;
    turn(&mut socket, home["threads"][1]["chatId"].as_str().unwrap(), GREET).await;
    let received = fs::read_to_string(path("received.jsonl")).unwrap();
    let prompts: Vec<Value> = received.lines().map(|line| serde_json::from_str::<Value>(line).unwrap()).filter(|message| message["type"] == "user").map(|message| message["message"]["content"].clone()).collect();
    assert_eq!(prompts, [json!(GREET)]);
    assert!(!received.contains("tomatoes") && !received.contains("party"), "a clean start carried earlier messages: {received}");

    let hello = holding(server.port, 3).await;
    let sessions = sessions(&hello["assistants"][0]);
    let kinds: Vec<_> = sessions.iter().map(|session| (&session["key"]["agent"], &session["began"])).collect();
    assert_eq!(kinds, [(&json!("claude-code"), &Value::Null), (&json!("codex"), &json!("handoff")), (&json!("claude-code"), &json!("clean"))]);
    assert_eq!(earlier(&mut socket, &thread, &sessions[0]["key"]).await, [SECRET, "Noted."]);
}

#[tokio::test]
async fn a_closed_thread_stays_readable_and_continues_past_a_lost_session() {
    let scratch = tempfile::tempdir().unwrap();
    let fixture = scratch.path().join("long.jsonl");
    let exchanges: Vec<_> = (0..60).map(|turn| (format!("Prompt {turn}"), format!("Reply {turn} {}", "x".repeat(5000)))).collect();
    let exchanges: Vec<_> = exchanges.iter().map(|(prompt, reply)| (prompt.as_str(), reply.as_str())).collect();
    let mut entries = said("long", &exchanges);
    entries.extend([
        json!({ "stdin": { "type": "user" } }),
        json!({ "stdout": { "type": "system", "subtype": "init", "session_id": "long" } }),
        json!({ "gate": "working" }),
    ]);
    write_fixture(&fixture, &entries);
    let config = format!("{CODEX}\n[[rig]]\nname = \"long\"\nagent = \"claude-code\"\nenv = {{ STAMPEDE_FAKE_FIXTURE = '{}', STAMPEDE_FAKE_GATES = '{}' }}\n", fixture.display(), scratch.path().display());
    let mut server = Server::with_config("assistants-lost", &config).await;
    let (mut socket, _) = connect(server.port, "device").await;
    control(&mut socket, json!({ "type": "assistant.enable", "rig": "long" })).await;
    let thread = named(&mut socket).await;
    control(&mut socket, json!({ "type": "thread.open", "threadId": thread })).await;
    let first = bound(&mut socket, &thread).await;
    turn(&mut socket, &first, "Prompt 0").await;

    server.stop().await;
    let grants = server.root.path().join("data/website-access.json");
    fs::write(&grants, json!([{ "owner": { "chat": first }, "website": "example.com", "level": "act" }]).to_string()).unwrap();
    server.restart().await;
    let (mut socket, _) = connect(server.port, "device").await;
    control(&mut socket, json!({ "type": "chat.attach", "chatId": first })).await;
    control(&mut socket, json!({ "type": "chat.send", "chatId": first, "text": "Keep going." })).await;
    reached(scratch.path(), "working").await;
    control(&mut socket, json!({ "type": "chat.detach", "chatId": first })).await;
    let (mut other, hello) = connect(server.port, "other").await;
    assert_eq!((&hello["chats"][0]["id"], &hello["chats"][0]["status"]), (&json!(first), &json!("working")), "hiding a Chat stopped it");

    close_chat(&mut socket, server.root.path(), &first).await;
    assert!(!fs::read_to_string(&grants).unwrap().contains(&first), "a closed Chat kept its access");
    server.restart().await;
    let (mut socket, _) = connect(server.port, "device").await;
    control(&mut socket, json!({ "type": "thread.open", "threadId": thread })).await;
    let home = changed(&mut socket, |home| home["threads"][1]["chatId"] != first).await;
    let (_, hello) = connect(server.port, "observer").await;
    let chat = &hello["chats"][0];
    assert_eq!((&chat["agentSession"], &chat["dormant"], &chat["status"]), (&json!("long"), &json!(true), &json!("done")));
    let key = home["threads"][1]["sessions"][0]["key"].clone();
    let whole: Vec<_> = exchanges.iter().flat_map(|(prompt, reply)| [*prompt, *reply]).collect();
    assert_eq!(earlier(&mut socket, &thread, &key).await, whole);
    let reopened = chat["id"].as_str().unwrap().to_owned();
    assert!(!leftovers(server.root.path()).iter().any(|process| process.contains(&reopened)), "reading a Thread started its Agent");

    let project = server.root.path().join("home/.claude/projects");
    for directory in fs::read_dir(project).unwrap() { fs::remove_file(directory.unwrap().path().join("long.jsonl")).unwrap(); }
    control(&mut socket, json!({ "type": "chat.send", "chatId": reopened, "text": "Are you there?" })).await;
    let ended = timeout(Duration::from_secs(10), async {
        loop {
            let chat = next_control(&mut socket, "chats.changed").await["chats"][0].clone();
            if !chat["ended"].is_null() { break chat; }
        }
    }).await.expect("the lost Session never ended");
    assert_eq!((&ended["draft"], &ended["dormant"]), (&json!("Are you there?"), &json!(true)));
    control(&mut socket, json!({ "type": "chat.handoff", "chatId": reopened, "rig": "codex" })).await;
    assert_eq!(next_control(&mut socket, "chat.handoff.error").await["error"], "The source Chat is no longer available.");

    drop(other);
    (other, _) = connect(server.port, "other").await;
    let renew = json!({ "type": "thread.renew", "threadId": thread, "chatId": reopened, "rig": "codex", "handoff": "We were counting prompts." });
    tokio::join!(control(&mut socket, renew.clone()), control(&mut other, renew));
    let (one, two) = tokio::join!(renewal(&mut socket), renewal(&mut other));
    assert_ne!(one, two, "both Devices replaced the Session");
    let hello = holding(server.port, 2).await;
    let open: Vec<_> = hello["chats"].as_array().unwrap().iter().filter(|chat| chat["closing"] != true).collect();
    assert_eq!(open.len(), 1, "{open:?}");
    let codex = open[0]["id"].clone();
    finished(&server, &codex).await;
    let shown = attach(&mut socket, codex.as_str().unwrap()).await;
    assert!(!shown.iter().any(|item| item["text"].as_str().is_some_and(|text| text.starts_with("Prompt"))), "{shown:?}");
    assert_eq!(earlier(&mut socket, &thread, &key).await, whole);
}

#[tokio::test]
async fn home_briefs_from_permitted_projects_and_only_drafts_work_in_them() {
    const HOUR: i64 = 60 * 60 * 1000;
    let scratch = tempfile::tempdir().unwrap();
    let fixture = |name: &str| scratch.path().join(format!("{name}.jsonl"));
    let stdout = |message: Value| json!({ "stdout": message });
    let mut asking = said("asking", &[("Clean up", "On it.")]);
    asking.retain(|entry| entry["session"].is_null() && entry["stdout"]["type"] != "result");
    asking.push(stdout(json!({ "type": "control_request", "request_id": "ask", "request": { "subtype": "can_use_tool", "tool_name": "Bash", "tool_use_id": "rm", "input": { "command": "rm -r build" } } })));
    asking.push(json!({ "stdin": { "type": "control_response" } }));
    write_fixture(&fixture("asking"), &asking);
    write_fixture(&fixture("listed"), &said("listed", &[("Sort the seeds", "Sorted.")]));
    write_fixture(&fixture("home"), &[]);
    let rig = |name: &str| format!("[[rig]]\nname = \"{name}\"\nagent = \"claude-code\"\nenv = {{ STAMPEDE_FAKE_FIXTURE = '{}' }}\n", fixture(name).display());
    let config = format!("{}{}{}[[rig]]\nname = \"unreadable\"\nagent = \"codex\"\nenv = {{ PATH = \"\" }}\n", rig("home"), rig("asking"), rig("listed"));

    // The Host's clock runs three days ahead, so what waits now has waited long.
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64 + 72 * HOUR;
    let server = Server::with_prepared_root("home-projects", Vec::new(), |root| {
        fs::write(root.join("config.toml"), &config).unwrap();
        fs::write(root.join("clock"), now.to_string()).unwrap();
        for (project, text) in [("alpha", "heliotrope"), ("beta", "the heliotrope bug"), ("beta-private", "heliotrope secret")] {
            fs::create_dir_all(root.join("home").join(project)).unwrap();
            fs::write(root.join("home").join(project).join("notes.txt"), text).unwrap();
        }
    }).await;
    let root = stampede::paths::canonicalize(server.root.path()).unwrap();
    let (mut socket, _) = connect(server.port, "device").await;
    let mut ids = Vec::new();
    for project in ["home/alpha", "home/beta", "home"] {
        control(&mut socket, json!({ "type": "project.open", "path": root.join(project) })).await;
        ids.push(next_control(&mut socket, "project.opened").await["projectId"].as_str().unwrap().to_owned());
    }
    let [alpha, beta, around] = &ids[..] else { unreachable!() };
    for closed in [beta, around] { control(&mut socket, json!({ "type": "project.close", "projectId": closed })).await; }
    let mut chats = Vec::new();
    for rig in ["asking", "listed"] {
        control(&mut socket, json!({ "type": "chat.create", "projectId": alpha, "rig": rig })).await;
        chats.push(next_control(&mut socket, "chat.created").await["chat"]["id"].as_str().unwrap().to_owned());
    }
    control(&mut socket, json!({ "type": "chat.send", "chatId": chats[0], "text": "Clean up" })).await;
    while { let message = next(&mut socket).await; message["type"] != "chat.status" || message["status"] != "waiting" } {}
    turn(&mut socket, &chats[1], "Sort the seeds").await;
    let record = |directory: &Path, id: &str, title: &str, at: i64| {
        let slug: String = directory.to_str().unwrap().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let file = root.join("home/.claude/projects").join(slug).join(format!("{id}.jsonl"));
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let entry = |role: &str, content: Value| json!({ "type": role, "uuid": role, "parentUuid": (role == "assistant").then_some("user"), "sessionId": id, "cwd": directory, "message": { "role": role, "id": role, "content": content } });
        write_fixture(&file, &[entry("user", json!(title)), entry("assistant", json!([{ "type": "text", "text": "It fails on heliotrope." }]))]);
        fs::File::options().write(true).open(&file).unwrap().set_modified(UNIX_EPOCH + Duration::from_millis(at as u64)).unwrap();
    };
    record(&root.join("home/alpha"), "listed", "Sort the seeds", now - HOUR);
    record(&root.join("home/beta"), "recent", "Trace the bug", now - 2 * HOUR);
    record(&root.join("home/beta"), "older", "Plan the beds", now - 240 * HOUR);
    record(&root.join("data/drawer/scratch"), "oneoff", "Convert a recipe", now - 3 * HOUR);
    record(&root.join("home/beta-private"), "private", "Keep this quiet", now - HOUR);

    control(&mut socket, json!({ "type": "assistant.enable", "rig": "home" })).await;
    let thread = named(&mut socket).await;
    control(&mut socket, json!({ "type": "thread.open", "threadId": thread })).await;
    let home = bound(&mut socket, &thread).await;
    let refused = |result: Value| { assert_eq!(result["isError"], true, "{result}"); result["content"][0]["text"].as_str().unwrap().to_owned() };
    let answered = |result: Value| { assert_eq!(result["isError"], false, "{result}"); result["content"][0]["text"].as_str().unwrap().to_owned() };
    let day = |hours: i64| json!(jiff::Timestamp::from_millisecond(now - hours * HOUR).unwrap().to_string());

    let briefing = answered(look(&server, &home, json!({ "action": "briefing" })).await);
    for title in ["Clean up", "Sort the seeds", "Trace the bug", "Convert a recipe"] { assert_eq!(briefing.matches(&format!("[{title}](/?source=")).count(), 1, "{title}: {briefing}"); }
    for title in ["Plan the beds", "Keep this quiet"] { assert!(!briefing.contains(title), "{briefing}"); }
    let order: Vec<_> = ["Needs the user's decision", "[Clean up]", "Other activity", "[Sort the seeds]", "[Trace the bug]", "[Convert a recipe]", "Not covered", "Some Sessions of codex"].iter().map(|part| briefing.find(part).unwrap_or_else(|| panic!("{part}: {briefing}"))).collect();
    assert!(order.is_sorted(), "{briefing}");
    assert!(briefing.contains("Wants to run rm -r build") && !briefing.contains("completed"), "{briefing}");
    let narrowed = answered(look(&server, &home, json!({ "action": "briefing", "since": day(250), "until": day(230) })).await);
    assert!(narrowed.contains("[Plan the beds]") && !narrowed.contains("[Trace the bug]") && !narrowed.contains("[Clean up]"), "{narrowed}");
    assert!(narrowed.contains("1 Chat is working or waiting now, from outside this range."), "{narrowed}");

    let source = briefing.split("[Trace the bug](/?source=").nth(1).unwrap()[..16].to_owned();
    let read = json!({ "action": "read", "source": source });
    let file = json!({ "action": "file", "project": beta, "path": "notes.txt" });
    let search = json!({ "action": "search", "project": beta, "query": "heliotrope" });
    let find = json!({ "action": "find", "query": "heliotrope" });
    assert!(answered(look(&server, &home, read.clone()).await).contains("It fails on heliotrope."));
    assert!(answered(look(&server, &home, file.clone()).await).contains("the heliotrope bug"));
    assert!(answered(look(&server, &home, search.clone()).await).contains("notes.txt:1: the heliotrope bug"));
    assert!(answered(look(&server, &home, find.clone()).await).contains("[Trace the bug]"));
    refused(look(&server, &home, json!({ "action": "file", "project": beta, "path": "../beta-private/notes.txt" })).await);
    for other in [&chats[1], "absent"] { refused(look(&server, other, file.clone()).await); }
    let (_, hello) = connect(server.port, "observer").await;
    assert_eq!(hello["projects"].as_array().unwrap().iter().map(|project| project["id"].as_str().unwrap()).collect::<Vec<_>>(), [alpha], "reading a closed Project opened it");

    // Home drafts work, then keeps working until something stops it.
    let mut drafting = said("home", &[("Fix it", "I drafted the fix.")]);
    drafting.retain(|entry| entry["stdout"]["type"] != "result");
    let draft = json!({ "action": "draft", "project": beta, "title": "Fix the heliotrope bug", "text": "Fix notes.txt." });
    drafting.extend([
        stdout(json!({ "type": "assistant", "message": { "id": "draft", "content": [{ "type": "tool_use", "id": "home", "name": "mcp__stampede_chat__home_projects", "input": draft }] } })),
        json!({ "home": draft }),
        json!({ "stdin": { "type": "control_request", "request_id": "stop", "request": { "subtype": "interrupt", "cancel_queued": true } } }),
        stdout(json!({ "type": "control_response", "response": { "subtype": "success", "request_id": "stop", "response": { "still_queued": [], "cancelled": [] } } })),
        stdout(json!({ "type": "result", "subtype": "error_during_execution" })),
    ]);
    write_fixture(&fixture("home"), &drafting);
    control(&mut socket, json!({ "type": "chat.attach", "chatId": home })).await;
    control(&mut socket, json!({ "type": "chat.send", "chatId": home, "text": "Fix it" })).await;
    let shown = timeout(Duration::from_secs(20), async {
        loop {
            let item = next_control(&mut socket, "chat.item").await["item"].clone();
            if item["kind"] == "draft" { break item; }
        }
    }).await.expect("the draft never showed");
    assert_eq!(shown["title"], "Fix the heliotrope bug");
    let pending = shown["id"].as_str().unwrap().to_owned();
    let accepted = look(&server, &home, draft.clone()).await["structuredContent"]["draft"].as_str().unwrap().to_owned();
    let cancelled = look(&server, &home, draft.clone()).await["structuredContent"]["draft"].as_str().unwrap().to_owned();
    let (_, hello) = connect(server.port, "observer").await;
    assert_eq!((hello["projects"].as_array().unwrap().len(), hello["chats"].as_array().unwrap().len()), (1, 3), "a draft started something: {hello}");

    assert_eq!(ask(&server, "POST", &format!("drafts/{cancelled}"), json!({ "action": "cancel" })).await["status"], "cancelled");
    let open = json!({ "action": "open", "rig": "listed", "text": "Fix notes.txt, please." });
    assert_eq!(ask(&server, "POST", &format!("drafts/{cancelled}"), open.clone()).await["chatId"], Value::Null);
    let path = format!("drafts/{accepted}");
    let (one, two) = tokio::join!(ask(&server, "POST", &path, open.clone()), ask(&server, "POST", &path, open));
    assert_eq!((&one["status"], &one["chatId"]), (&json!("opened"), &two["chatId"]), "two Devices opened two Chats");
    let (_, hello) = connect(server.port, "observer").await;
    let chat = hello["chats"].as_array().unwrap().iter().find(|chat| chat["id"] == one["chatId"]).unwrap();
    assert_eq!((&chat["owner"], &chat["draft"], &chat["status"], &chat["title"]), (&json!({ "project": beta }), &json!("Fix notes.txt, please."), &json!("done"), &Value::Null));

    ask(&server, "PUT", &format!("projects/{beta}"), json!({ "excluded": true })).await;
    let copied = changed(&mut socket, |home| home["excluded"] != json!([])).await["threads"][1]["copied"].clone();
    assert_eq!((&copied[0]["id"], &copied[0]["current"]), (&json!(beta), &json!(true)));
    timeout(Duration::from_secs(20), async {
        while { let message = next(&mut socket).await; message["type"] != "chat.status" || message["chatId"] != home || message["status"] != "done" } {}
    }).await.expect("Home kept working on an excluded Project");
    let briefing = answered(look(&server, &home, json!({ "action": "briefing" })).await);
    assert!(!briefing.contains("Trace the bug") && briefing.contains("[Sort the seeds]"), "{briefing}");
    assert!(!answered(look(&server, &home, find).await).contains("Trace the bug"));
    for stale in [read, file, search, draft] { refused(look(&server, &home, stale).await); }
    let nested = answered(look(&server, &home, json!({ "action": "search", "project": around, "query": "heliotrope" })).await);
    assert!(nested.contains("alpha/notes.txt") && nested.contains("beta-private/notes.txt") && !nested.contains("beta/notes.txt"), "{nested}");
    refused(look(&server, &home, json!({ "action": "file", "project": around, "path": "beta/notes.txt" })).await);
    assert_eq!(ask(&server, "GET", &format!("drafts/{pending}"), Value::Null).await["status"], "withdrawn");

    // The user's own History, source links and Chats in the Project carry on.
    assert_eq!(ask(&server, "GET", &format!("sources/{source}"), Value::Null).await["session"]["title"], "Trace the bug");
    control(&mut socket, json!({ "type": "sessions.search", "searchId": "history", "projectId": alpha, "query": "heliotrope" })).await;
    let found = next_control(&mut socket, "sessions.found").await;
    assert!(found["results"].as_array().unwrap().iter().any(|found| found["title"] == "Trace the bug"), "{found}");
    turn(&mut socket, one["chatId"].as_str().unwrap(), "Sort the seeds").await;

    control(&mut socket, json!({ "type": "thread.renew", "threadId": thread, "chatId": home, "rig": "home" })).await;
    let copied = changed(&mut socket, |home| home["threads"][1]["began"] == "clean").await["threads"][1]["copied"].clone();
    assert_eq!((&copied[0]["id"], &copied[0]["current"]), (&json!(beta), &json!(false)));
}

#[tokio::test]
async fn home_carries_only_what_the_user_approved_and_kept() {
    const ASKED: &str = "Remember that I grow tomatoes.";
    let scratch = tempfile::tempdir().unwrap();
    let path = |name: &str| scratch.path().join(name).display().to_string();
    let mut entries = said("taught", &[(ASKED, "I'll remember that.")]);
    let save = json!({ "action": "remember", "text": "Grows tomatoes." });
    let end = entries.pop().unwrap();
    entries.extend([
        json!({ "stdout": { "type": "assistant", "message": { "id": "save", "content": [{ "type": "tool_use", "id": "home", "name": "mcp__stampede_chat__home_memory", "input": save }] } } }),
        json!({ "home": save, "tool": "home_memory" }), end.clone(),
    ]);
    for _ in 0..4 { entries.extend([json!({ "stdin": { "type": "user" } }), end.clone()]); }
    write_fixture(Path::new(&path("home.jsonl")), &entries);
    let config = format!("{CODEX}\n[[rig]]\nname = \"home\"\nagent = \"claude-code\"\nenv = {{ STAMPEDE_FAKE_FIXTURE = '{}', STAMPEDE_FAKE_RECEIVED = '{}' }}\n\n[[rig]]\nname = \"plain\"\nagent = \"claude-code\"\nenv = {{ STAMPEDE_FAKE_FIXTURE = \"simple-turn\", STAMPEDE_FAKE_RECEIVED = '{}' }}\n", path("home.jsonl"), path("home"), path("plain"));
    let mut server = Server::with_config("assistants-taught", &config).await;
    let received = |name: &str| fs::read_to_string(path(name)).unwrap().lines().map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|message| message["type"] == "user").map(|message| message["message"]["content"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    let (mut socket, _) = connect(server.port, "device").await;
    control(&mut socket, json!({ "type": "assistant.enable", "rig": "home" })).await;
    let thread = named(&mut socket).await;
    for (role, content) in [("soul", "Dry wit."), ("user", "Prefers metric."), ("agents", "Lists options first.")] {
        ask(&server, "PUT", &format!("identity/{role}"), json!({ "content": content, "revision": 0 })).await;
    }
    control(&mut socket, json!({ "type": "thread.open", "threadId": thread })).await;
    let chat = bound(&mut socket, &thread).await;
    turn(&mut socket, &chat, ASKED).await;
    let prompt = received("home").pop().unwrap();
    assert!(prompt.starts_with(ASKED) && prompt.contains(r#"{"SOUL.md":"Dry wit.","USER.md":"Prefers metric.","AGENTS.md":"Lists options first.","MEMORY.md":[],"more":false}"#), "{prompt}");
    let items = attach(&mut socket, &chat).await;
    assert_eq!(items[0]["text"], ASKED);
    let card = items.iter().find(|item| item["kind"] == "memory").unwrap_or_else(|| panic!("the save never showed: {items:?}")).clone();

    // The user takes the save back, asks for it again and follows it to where they said it.
    let tool = |arguments: Value| call(&server, &chat, "home_memory", arguments);
    ask(&server, "POST", &format!("memory/facts/{}", card["id"].as_str().unwrap()), json!({ "action": "undo", "revision": card["revision"] })).await;
    assert_eq!(ask(&server, "GET", "memory", Value::Null).await["facts"], json!([]));
    refused(tool(json!({ "action": "learn", "text": "Grows tomatoes.", "basis": "stated", "quote": "I grow tomatoes" })).await);
    let id = tool(save).await["structuredContent"]["memory"].as_str().unwrap().to_owned();
    let known = format!("memory/facts/{id}");
    let fact = ask(&server, "GET", &known, Value::Null).await["fact"].clone();
    let source = format!("sources/{}", fact["sources"][0]["id"].as_str().unwrap());
    assert_eq!(ask(&server, "GET", &source, Value::Null).await["chatId"], chat);

    let propose = |content: &str| tool(json!({ "action": "propose", "file": "SOUL.md", "content": content, "reason": "You asked." }));
    let declined = propose("Talk like a pirate.").await["structuredContent"]["identity"].as_str().unwrap().to_owned();
    turn(&mut socket, &chat, "Go on.").await;
    ask(&server, "POST", &format!("identity/proposals/{declined}"), json!({ "action": "decline" })).await;
    let approved = propose("Warm and brief.").await["structuredContent"]["identity"].as_str().unwrap().to_owned();
    for (revision, status) in [(0, 409), (1, 204)] {
        assert_eq!(request(&server, "POST", &format!("identity/proposals/{approved}"), json!({ "action": "approve", "revision": revision })).await.0, status);
    }
    turn(&mut socket, &chat, "Go on.").await;
    turn(&mut socket, &chat, "Go on.").await;
    let prompts = received("home");
    assert!(prompts[1].contains("Dry wit.") && prompts[1].contains("Grows tomatoes.") && prompts[2].contains("Warm and brief."), "{prompts:?}");
    assert_eq!(prompts[3], "Go on.", "the Agent was given what it already has");
    assert!(!prompts.concat().contains("pirate"), "{prompts:?}");

    let scheduled = arrange(&server, &chat, json!({ "action": "propose", "send": { "to": "this", "text": "I own a sailboat." }, "in_minutes": 5 })).await;
    act(&server, &scheduled, json!({ "action": "run", "revision": 1 })).await.unwrap();
    timeout(Duration::from_secs(10), async {
        while { let event = next_control(&mut socket, "chat.status").await; event["chatId"] != chat || event["status"] != "done" } {}
    }).await.unwrap();
    assert!(received("home").last().unwrap().contains("I own a sailboat."));
    refused(tool(json!({ "action": "learn", "text": "Owns a sailboat.", "basis": "stated", "quote": "I own a sailboat" })).await);

    let project = server.root.path().join("home/plain");
    fs::create_dir_all(&project).unwrap();
    control(&mut socket, json!({ "type": "project.open", "path": project })).await;
    let project = next_control(&mut socket, "project.opened").await["projectId"].clone();
    control(&mut socket, json!({ "type": "chat.create", "projectId": project, "rig": "plain" })).await;
    let plain = next_control(&mut socket, "chat.created").await["chat"]["id"].as_str().unwrap().to_owned();
    turn(&mut socket, &plain, GREET).await;
    assert_eq!(received("plain"), [GREET]);

    // Two Devices correct the pinned fact they both see, then more important facts fill core memory.
    let act = |action: Value| request(&server, "POST", &known, action);
    assert_eq!(act(json!({ "action": "correct", "revision": 1, "content": "The wifi password is hunter2." })).await.0, 409);
    refused(tool(json!({ "action": "remember", "text": "Grows tomatoes outdoors.", "memory": id, "revision": 1, "project": project })).await);
    assert_eq!(act(json!({ "action": "pin", "revision": 1, "pinned": true })).await.0, 204);
    let (one, two) = tokio::join!(
        act(json!({ "action": "correct", "revision": 2, "content": "Grows only heirloom tomatoes." })),
        act(json!({ "action": "correct", "revision": 2, "content": "Grows only heirloom tomatoes, indoors." })));
    assert_eq!(one.0 + two.0, 204 + 409, "both corrections were kept");
    let kept = ask(&server, "GET", &known, Value::Null).await["fact"].clone();
    let corrected = kept["content"].as_str().unwrap().to_owned();
    assert_eq!((&kept["earlier"][0]["content"], &kept["pinned"]), (&json!("Grows tomatoes."), &json!(true)));
    let filler = |index: usize| format!("Fact {index}. {}", "x".repeat(480));
    let mut extra = Vec::new();
    for index in 0..12 { extra.push(saved(tool(json!({ "action": "remember", "text": filler(index), "importance": 3 })).await)); }
    let scoped = saved(tool(json!({ "action": "remember", "text": "a".repeat(500), "project": project, "importance": 1 })).await);
    let pin = async |id: &str| request(&server, "POST", &format!("memory/facts/{id}"), json!({ "action": "pin", "revision": 1, "pinned": true })).await.0;
    assert_eq!(pin(&scoped).await, 204);
    let scope = format!("projects/{}", project.as_str().unwrap());
    ask(&server, "PUT", &scope, json!({ "excluded": true })).await;
    for id in &extra[..7] { assert_eq!(pin(id).await, 204); }
    assert_eq!(pin(&extra[7]).await, 409);
    ask(&server, "PUT", &scope, json!({ "excluded": false })).await;
    assert_eq!(ask(&server, "GET", &format!("memory/facts/{scoped}"), Value::Null).await["fact"]["core"], true);

    server.restart().await;
    let (mut socket, _) = connect(server.port, "device").await;
    let view = ask(&server, "GET", "memory", Value::Null).await;
    let facts = view["facts"].as_array().unwrap();
    assert!(view["used"].as_u64().unwrap() <= view["limit"].as_u64().unwrap() && facts.iter().any(|fact| fact["core"] == false), "{view}");
    let exported = export(&server).await;
    for index in 0..12 { assert_eq!(exported.matches(&filler(index)).count(), 1, "{exported}"); }
    assert!(exported.contains(&corrected) && exported.contains("Warm and brief.") && exported.contains("Garden"), "{exported}");
    control(&mut socket, json!({ "type": "thread.renew", "threadId": thread, "chatId": chat, "rig": "codex", "handoff": "We were gardening." })).await;
    let codex = changed(&mut socket, |home| home["threads"][1]["began"] == "handoff").await["threads"][1]["chatId"].clone();
    finished(&server, &codex).await;
    let given = fs::read_to_string(server.root.path().join("home/.codex/fake-daemon/received.jsonl")).unwrap();
    assert!(given.contains(&corrected) && given.contains("Warm and brief.") && !given.contains("Grows tomatoes."), "{given}");

    // A file edited outside Stampede changes nothing until the user takes it over.
    let file = Path::new(view["path"].as_str().unwrap());
    let original = fs::read_to_string(file).unwrap();
    fs::write(file, format!("{original}- The wifi password is hunter2.\n")).unwrap();
    let invalid = ask(&server, "GET", "memory", Value::Null).await;
    assert_eq!(request(&server, "POST", "memory/file", json!({ "digest": invalid["outside"]["digest"], "taught": invalid["taught"], "adopt": true })).await.0, 409);
    fs::write(file, original + "- Owns a kayak.\n").unwrap();
    let edited = ask(&server, "GET", "memory", Value::Null).await;
    assert_eq!(edited["outside"]["changes"], json!([{ "kind": "add", "text": "Owns a kayak." }]));
    assert_eq!(edited["facts"], view["facts"]);
    let adopt = json!({ "digest": edited["outside"]["digest"], "taught": edited["taught"], "adopt": true });
    ask(&server, "POST", "memory/file", adopt.clone()).await;
    assert_eq!(request(&server, "POST", "memory/file", adopt).await.0, 409);

    ask(&server, "POST", &known, json!({ "action": "forget", "revision": kept["revision"] })).await;
    let forgotten = ask(&server, "GET", &known, Value::Null).await;
    assert_eq!(forgotten, json!({ "assistant": forgotten["assistant"], "status": "forgotten" }));
    let exported = export(&server).await;
    assert!(!exported.contains("heirloom") && exported.contains("Owns a kayak."), "{exported}");
    timeout(Duration::from_secs(10), async {
        while ask(&server, "GET", &source, Value::Null).await["chatId"] == chat { sleep(Duration::from_millis(20)).await; }
    }).await.expect("the renewed Thread's Chat never closed");
    assert_eq!(ask(&server, "GET", &source, Value::Null).await["session"]["title"], ASKED, "forgetting changed History");
    let db = rusqlite::Connection::open(server.root.path().join("data/assistants/assistants.sqlite")).unwrap();
    assert_eq!(db.query_row("SELECT COUNT(*) FROM forgotten_evidence WHERE NOT automatic_only", [], |row| row.get::<_, i64>(0)).unwrap(), 1);
}

#[tokio::test]
async fn corrected_and_forgotten_facts_stay_so_through_replays_and_a_rebuilt_index() {
    const TOLD: &str = "I live in Paris and I keep two greyhounds.\n> I keep bees";
    let scratch = tempfile::tempdir().unwrap();
    let path = |name: &str| scratch.path().join(name).display().to_string();
    let notes: Vec<_> = (0..23).map(|note| format!("Orchard note {note}")).collect();
    let exchanges: Vec<_> = [(TOLD, "Greyhounds in Paris, noted.")].into_iter().chain(notes.iter().map(|note| (note.as_str(), "Noted."))).collect();
    let told = [said("told", &exchanges), answers("told", 2).split_off(5)].concat();
    write_fixture(Path::new(&path("told.jsonl")), &told);
    write_fixture(Path::new(&path("later.jsonl")), &answers("later", 4));
    let rig = |name: &str| format!("[[rig]]\nname = \"{name}\"\nagent = \"claude-code\"\nenv = {{ STAMPEDE_FAKE_FIXTURE = '{}', STAMPEDE_FAKE_RECEIVED = '{}' }}\n", path(&format!("{name}.jsonl")), path(name));
    let mut server = Server::with_config("assistants-recall", &format!("{}{}", rig("told"), rig("later"))).await;
    let (mut socket, _) = connect(server.port, "device").await;
    control(&mut socket, json!({ "type": "assistant.enable", "rig": "told" })).await;
    let home = changed(&mut socket, |_| true).await;
    let general = home["threads"][0]["id"].clone();
    control(&mut socket, json!({ "type": "thread.open", "threadId": general })).await;
    let chat = bound(&mut socket, &general).await;
    turn(&mut socket, &chat, TOLD).await;

    let learn = |text: &str, basis: &str, quote: &str| json!({ "action": "learn", "text": text, "basis": basis, "quote": quote });
    let mut ids = Vec::new();
    for (text, basis, origin) in [("Lives in Paris.", "stated", "stated"), ("Keeps two greyhounds.", "stated", "stated"), ("Enjoys marathons in Lyon.", "stated", "inferred")] {
        let id = saved(call(&server, &chat, "home_memory", learn(text, basis, "I live in Paris and I keep two greyhounds.")).await);
        let fact = ask(&server, "GET", &format!("memory/facts/{id}"), Value::Null).await["fact"].clone();
        assert_eq!((&fact["origin"], &fact["core"], &fact["sources"][0]["label"]), (&json!(origin), &json!(origin == "stated"), &json!("General")));
        ids.push(id);
    }
    let [home_town, dogs, guess] = &ids[..] else { unreachable!() };
    let confirmed = call(&server, &chat, "home_memory", json!({ "action": "remember", "memory": guess, "revision": 1, "text": "Enjoys marathons in Lyon." })).await;
    assert_eq!(confirmed["structuredContent"]["revision"], 2);
    ask(&server, "POST", &format!("memory/facts/{guess}"), json!({ "action": "undo", "revision": 2 })).await;
    assert_eq!(ask(&server, "GET", &format!("memory/facts/{guess}"), Value::Null).await["fact"]["origin"], "inferred");
    for unsaid in [learn("Keeps bees.", "stated", "I keep bees"), learn("Lives in Nice.", "inferred", "I live in Nice"), json!({ "action": "remember", "text": "The wifi password is hunter2." })] {
        refused(call(&server, &chat, "home_memory", unsaid).await);
    }
    ask(&server, "POST", &format!("memory/facts/{home_town}"), json!({ "action": "correct", "revision": 1, "content": "Lives in Lyon." })).await;
    refused(call(&server, &chat, "home_memory", learn("Has a home in Paris.", "stated", "I live in Paris")).await);
    ask(&server, "POST", &format!("memory/facts/{dogs}"), json!({ "action": "forget", "revision": 1 })).await;
    refused(call(&server, &chat, "home_memory", json!({ "action": "learn", "text": "Lives in Lille.", "basis": "inferred", "quote": "I live in Paris", "memory": home_town, "revision": 2 })).await);

    server.stop().await;
    for name in ["index.sqlite", "index.sqlite-wal", "index.sqlite-shm"] { let _ = fs::remove_file(server.root.path().join("data/sessions").join(name)); }
    server.restart().await;
    let (mut socket, _) = connect(server.port, "device").await;
    attach(&mut socket, &chat).await;
    for replayed in [learn("Lives in Paris.", "stated", "I live in Paris"), learn("Has two greyhounds.", "stated", "I keep two greyhounds"), json!({ "action": "remember", "text": "Owns greyhounds." })] {
        refused(call(&server, &chat, "home_memory", replayed).await);
    }
    let facts = ask(&server, "GET", "memory", Value::Null).await["facts"].clone();
    assert_eq!(facts.as_array().unwrap().iter().map(|fact| fact["content"].as_str().unwrap()).collect::<Vec<_>>(), ["Lives in Lyon.", "Enjoys marathons in Lyon."]);

    turn(&mut socket, &chat, "Keep all of these.").await;
    // Core memory fills up, so a later Thread gets the rest only when a message calls for it.
    for index in 0..8 { saved(call(&server, &chat, "home_memory", json!({ "action": "remember", "text": format!("Fact {index}. {}", "x".repeat(492)), "importance": 3 })).await); }
    let filed = saved(call(&server, &chat, "home_memory", json!({ "action": "remember", "text": "Files taxes in October.", "importance": 1 })).await);
    control(&mut socket, json!({ "type": "thread.create", "assistantId": home["id"], "title": "Later", "rig": "later" })).await;
    let later = next_control(&mut socket, "thread.created").await["threadId"].clone();
    control(&mut socket, json!({ "type": "thread.open", "threadId": later })).await;
    let other = bound(&mut socket, &later).await;
    turn(&mut socket, &other, "What is worth seeing in Lyon?").await;
    let prompt = received(&path("later")).pop().unwrap();
    let recalled = recollection(&prompt);
    let given: Vec<_> = recalled["recalled"].as_array().unwrap().iter().map(|fact| (fact["text"].as_str().unwrap(), fact["guess"] == true)).collect();
    assert_eq!(given, [("Lives in Lyon.", false), ("Enjoys marathons in Lyon.", true)]);
    assert!(recalled["recalled"][0]["from"].as_str().unwrap().starts_with("[General](/?source="), "{recalled}");
    assert!(!prompt.contains("Paris") && !prompt.contains("reyhound") && !prompt.contains("taxes"), "{prompt}");
    assert_eq!(attach(&mut socket, &other).await[0]["text"], "What is worth seeing in Lyon?");
    turn(&mut socket, &other, "And after Lyon?").await;
    assert_eq!(received(&path("later")).pop().unwrap(), "And after Lyon?", "the Agent was given what it already has");
    ask(&server, "POST", &format!("memory/facts/{guess}"), json!({ "action": "forget", "revision": 3 })).await;
    turn(&mut socket, &other, "Does Lyon tax visitors?").await;
    let recalled = recollection(received(&path("later")).last().unwrap());
    assert_eq!((&recalled["dropped"], recalled["recalled"].as_array().unwrap().iter().map(|fact| &fact["memory"]).collect::<Vec<_>>()), (&json!([guess]), vec![&json!(filed)]));

    // Deeper lookup pages through earlier Threads, without what was forgotten. The user's own History keeps it.
    let look = |query: &str, offset: usize| call(&server, &other, "home_memory", json!({ "action": "search", "in": "threads", "query": query, "offset": offset }));
    let mut found = Vec::new();
    timeout(Duration::from_secs(20), async { while !answered(look("orchard", 0).await).contains("offset 10") { sleep(Duration::from_millis(100)).await; } }).await.expect("the rebuilt index never caught up");
    for (offset, count) in [(0, 10), (10, 10), (20, 3)] {
        let page = answered(look("orchard", offset).await);
        let notes: Vec<_> = page.lines().map(str::trim).filter(|line| line.starts_with("Orchard note")).map(str::to_owned).collect();
        assert_eq!((notes.len(), page.contains("offset")), (count, count == 10), "{page}");
        found.extend(notes);
    }
    found.sort();
    found.dedup();
    assert_eq!(found.len(), 23);
    assert!(answered(look("greyhounds", 0).await).contains("No earlier message matches."));
    control(&mut socket, json!({ "type": "project.open", "path": "~" })).await;
    let project = next_control(&mut socket, "project.opened").await["projectId"].clone();
    control(&mut socket, json!({ "type": "sessions.search", "searchId": "history", "projectId": project, "query": "greyhounds" })).await;
    assert_eq!(next_control(&mut socket, "sessions.found").await["results"][0]["key"]["sessionId"], "told");
}

#[tokio::test]
async fn memory_consolidation_costs_only_the_turns_allowed_and_never_overrides_the_user() {
    const HOUR: i64 = 60 * MINUTE;
    const DAY: i64 = 24 * HOUR;
    const BEFORE: &str = "I play the oboe.";
    const MOVED: &str = "I moved to Porto, switched to green tea and grow tomatoes, which my two greyhounds love.";
    const CELLO: &str = "I play the cello in an orchestra.";
    let rig = |root: &Path, name: &str| format!("[[rig]]\nname = \"{name}\"\nagent = \"claude-code\"\nenv = {{ STAMPEDE_FAKE_FIXTURE = '{0}/{name}.jsonl', STAMPEDE_FAKE_RECEIVED = '{0}/{name}.received', STAMPEDE_FAKE_GATES = '{0}' }}\n", root.display());
    let configure = |root: &Path, thinks: bool| {
        let thinker = rig(root, "writer").replace("writer.received", "received.jsonl");
        fs::write(root.join("config.toml"), format!("{}{}{}", rig(root, "told"), rig(root, "aside"), if thinks { thinker.as_str() } else { "" })).unwrap();
    };
    let mut server = Server::with_prepared_root("consolidation", Vec::new(), |root| {
        let mut told = said("told", &[(BEFORE, "Fine."), (MOVED, "Fine."), (CELLO, "Fine.")]);
        let end = told.last().unwrap().clone();
        for _ in 0..3 { told.extend([json!({ "stdin": { "type": "user" } }), end.clone()]); }
        write_fixture(&root.join("told.jsonl"), &told);
        write_fixture(&root.join("aside.jsonl"), &answers("aside", 1));
        configure(root, true);
        set_clock(root, NINE);
    }).await;
    let root = server.root.path().to_owned();
    let (mut socket, _) = connect(server.port, "device").await;
    control(&mut socket, json!({ "type": "assistant.enable", "rig": "told" })).await;
    let home = changed(&mut socket, |_| true).await;
    let general = home["threads"][0]["id"].clone();
    control(&mut socket, json!({ "type": "thread.open", "threadId": general })).await;
    let chat = bound(&mut socket, &general).await;

    let until = async |server: &Server, expected: &dyn Fn(&Value) -> bool| {
        let mut view = Value::Null;
        for _ in 0..500 {
            view = ask(server, "GET", "memory/consolidation", Value::Null).await;
            if expected(&view) { return view; }
            sleep(Duration::from_millis(20)).await;
        }
        panic!("consolidation never came out as expected: {view}");
    };
    let choose = async |server: &Server, choice: Value| request(server, "POST", "memory/consolidation", choice).await.0;
    let quiet = async |now: i64, turns: usize, why: &str| {
        set_clock(&root, now);
        sleep(Duration::from_millis(400)).await;
        assert_eq!(prompts(&root).len(), turns, "{why}");
    };
    let memories = async |server: &Server| {
        let facts = ask(server, "GET", "memory", Value::Null).await["facts"].as_array().unwrap().clone();
        let mut said: Vec<_> = facts.iter().map(|fact| fact["content"].as_str().unwrap().to_owned()).collect();
        said.sort();
        said
    };
    let kept = async |text: &str| saved(call(&server, &chat, "home_memory", json!({ "action": "remember", "text": text })).await);

    turn(&mut socket, &chat, BEFORE).await;
    let (town, dogs, drink) = (kept("Lives in Leeds.").await, kept("Keeps two greyhounds.").await, kept("Drinks black coffee.").await);
    quiet(NINE + DAY, 0, "Home learned without consent").await;
    assert_eq!(choose(&server, json!({ "action": "allow", "revision": 0, "rig": "gone", "turns": 1, "days": 1 })).await, 409);
    assert_eq!(choose(&server, json!({ "action": "allow", "revision": 0, "rig": "writer", "turns": 0, "days": 1 })).await, 400);
    assert_eq!(choose(&server, json!({ "action": "allow", "revision": 0, "rig": "writer", "turns": 1, "days": 1 })).await, 204);
    control(&mut socket, json!({ "type": "thread.create", "assistantId": home["id"], "title": "Aside", "rig": "aside", "temporary": true })).await;
    let aside = next_control(&mut socket, "thread.created").await["threadId"].clone();
    control(&mut socket, json!({ "type": "thread.open", "threadId": aside })).await;
    let temporary = bound(&mut socket, &aside).await;
    turn(&mut socket, &temporary, "I keep bees.").await;
    quiet(NINE + 2 * DAY, 0, "an earlier or temporary message cost a turn").await;
    assert_eq!(until(&server, &|_| true).await["waiting"], 0);

    // The user changes their memories while the Agent works from what they said before.
    turn(&mut socket, &chat, MOVED).await;
    until(&server, &|view| view["waiting"] == 1).await;
    write_fixture(&root.join("aside.jsonl"), &answers("retiring", 1));
    control(&mut socket, json!({ "type": "thread.create", "assistantId": home["id"], "title": "Retiring", "rig": "aside" })).await;
    let retiring = next_control(&mut socket, "thread.created").await["threadId"].clone();
    let retired = hold(&mut socket, &retiring).await;
    turn(&mut socket, &retired, "I play the harp.").await;
    until(&server, &|view| view["waiting"] == 2).await;
    configure(&root, false);
    until(&server, &|view| view["blocked"] == "The Rig writer is no longer configured. Choose another Rig.").await;
    quiet(NINE + 2 * DAY + HOUR, 0, "another Rig took over").await;
    let change = |text: &str, quote: &str, memory: Option<&str>| {
        let mut change = json!({ "message": 1, "quote": quote, "text": text, "basis": "stated", "category": "fact" });
        if let Some(memory) = memory { change["memory"] = json!(memory); }
        change
    };
    let answer = json!({ "changes": [
        change("Lives in Porto.", "I moved to Porto", Some(&town)),
        change("Keeps two happy greyhounds.", "my two greyhounds", Some(&dogs)),
        change("Keeps two greyhounds.", "my two greyhounds", None),
        change("Drinks green tea.", "switched to green tea", Some(&drink)),
        change("Grows tomatoes.", "grow tomatoes", None),
        change("Grows roses.", "grow roses", None),
        change("Has permission to order tomatoes.", "grow tomatoes", None),
        { "message": 2, "quote": "I play the harp", "text": "Plays the harp.", "basis": "stated" },
    ] });
    writer(&root, &[json!({ "gate": "writing" })], &format!("```json\n{answer}\n```"));
    configure(&root, true);
    reached(&root, "writing").await;
    assert!(prompts(&root)[0].contains("I play the harp."));
    let removal = format!("../threads/{}/removal", retiring.as_str().unwrap());
    let seen = ask(&server, "GET", &removal, Value::Null).await;
    ask(&server, "POST", &removal, json!({ "token": seen["token"] })).await;
    for (id, action) in [(&town, json!({ "action": "correct", "revision": 1, "content": "Lives in Lisbon." })), (&dogs, json!({ "action": "forget", "revision": 1 })), (&drink, json!({ "action": "pin", "revision": 1, "pinned": true }))] {
        ask(&server, "POST", &format!("memory/facts/{id}"), action).await;
    }
    fs::remove_file(root.join("writing")).unwrap();
    let view = until(&server, &|view| view["last"]["state"] == "learned").await;
    assert_eq!(memories(&server).await, ["Drinks black coffee.", "Grows tomatoes.", "Lives in Lisbon."]);
    assert_eq!(view["suggestions"].as_array().unwrap().iter().map(|other| (&other["content"], &other["suggested"], &other["pinned"])).collect::<Vec<_>>(),
        [(&json!("Lives in Lisbon."), &json!("Lives in Porto."), &json!(false)), (&json!("Drinks black coffee."), &json!("Drinks green tea."), &json!(true))]);
    assert_eq!((&view["used"], &view["waiting"], &view["last"]["tokens"], view["last"]["changes"].as_array().unwrap().len()), (&json!(1), &json!(0), &json!({ "input": 900, "output": 40 }), 3));
    let sent = prompts(&root);
    assert!(sent.len() == 1 && sent[0].contains(MOVED) && !sent[0].contains("oboe") && !sent[0].contains("bees"), "{sent:?}");
    let decide = |accept: bool, revision: i64, suggested: &str| json!({ "accept": accept, "revision": revision, "suggested": suggested });
    assert_eq!(request(&server, "POST", &format!("memory/suggestions/{town}"), decide(true, 1, "Lives in Porto.")).await.0, 409);
    ask(&server, "POST", &format!("memory/suggestions/{town}"), decide(true, 2, "Lives in Porto.")).await;
    ask(&server, "POST", &format!("memory/suggestions/{drink}"), decide(false, 2, "Drinks green tea.")).await;
    let settled = ["Drinks black coffee.", "Grows tomatoes.", "Lives in Porto."];
    assert_eq!((memories(&server).await, until(&server, &|_| true).await["suggestions"].clone()), (settled.map(str::to_owned).to_vec(), json!([])));

    // The limit holds back the next message, and a turn lost to a restart still counts.
    let first = NINE + 2 * DAY + HOUR;
    turn(&mut socket, &chat, CELLO).await;
    until(&server, &|view| view["waiting"] == 1 && view["nextAt"] == first + DAY).await;
    quiet(first + DAY - MINUTE, 1, "the limit was passed").await;
    writer(&root, &[json!({ "gate": "writing" })], &json!({ "changes": [change("Plays the cello.", "I play the cello", None)] }).to_string());
    set_clock(&root, first + DAY);
    reached(&root, "writing").await;
    server.restart().await;
    fs::remove_file(root.join("writing")).unwrap();
    let lost = until(&server, &|view| view["last"]["state"] == "interrupted").await;
    assert_eq!((&lost["used"], &lost["waiting"], &lost["nextAt"]), (&json!(1), &json!(1), &json!(first + 2 * DAY)));
    quiet(first + 2 * DAY - MINUTE, 2, "a restart gave the turn back").await;
    assert_eq!(memories(&server).await, settled);
    writer(&root, &[], &json!({ "changes": [change("Plays the cello.", "I play the cello", None)] }).to_string());
    set_clock(&root, first + 2 * DAY);
    until(&server, &|view| view["last"]["state"] == "learned" && view["waiting"] == 0).await;
    server.restart().await;
    quiet(first + 5 * DAY, 3, "a restart learned the same again").await;
    assert_eq!(memories(&server).await, ["Drinks black coffee.", "Grows tomatoes.", "Lives in Porto.", "Plays the cello."]);

    // Whatever the user stops stays stopped.
    let (mut socket, _) = connect(server.port, "device").await;
    put(&server, true).await;
    control(&mut socket, json!({ "type": "chat.send", "chatId": chat, "text": "I collect stamps." })).await;
    until(&server, &|view| view["waiting"] == 1 && view["blocked"].as_str().is_some_and(|blocked| blocked.contains("paused"))).await;
    quiet(first + 7 * DAY, 3, "a pass started while everything was paused").await;
    assert_eq!(choose(&server, json!({ "action": "pause" })).await, 204);
    put(&server, false).await;
    quiet(first + 8 * DAY, 3, "a paused pass started").await;
    assert_eq!(choose(&server, json!({ "action": "off" })).await, 204);
    quiet(first + 9 * DAY, 3, "a pass started after it was turned off").await;
    assert_eq!(until(&server, &|view| view["status"] == "off").await["waiting"], 0);
}

/// A daily reminder at nine.
fn daily(message: &str, deliver_to: &str) -> Value {
    json!({ "action": "propose", "message": message, "repeat": { "time": "09:00" }, "time_zone": "America/New_York", "deliver_to": deliver_to })
}

/// Hosts Home and its Chat beside a Project, some time before nine on the Host's clock.
async fn early() -> (Host, Socket, String, String) {
    let mut host = Host::new().await;
    set_clock(host.server.root.path(), NINE - 60 * MINUTE);
    host.server.restart().await;
    let (mut socket, _) = host.connect("laptop").await;
    let alpha = host.server.root.path().join("home/alpha");
    let (projects, general) = set_up(&host, &mut socket, &[&alpha], json!({ "type": "assistant.enable", "rig": "two" })).await;
    (host, socket, projects[0].clone(), general)
}

#[tokio::test]
async fn removing_a_thread_ends_only_what_the_user_last_saw_depend_on_it() {
    let (mut host, mut socket, project, _) = early().await;
    let home = host.hello().await["assistants"][0].clone();
    control(&mut socket, json!({ "type": "thread.create", "assistantId": home["id"], "title": "Taxes" })).await;
    let thread = next_control(&mut socket, "thread.created").await["threadId"].clone();
    let taxes = hold(&mut socket, &thread).await;
    let (one, _) = host.start(&taxes, &project, "one").await;
    let (asks, _) = host.start(&taxes, &project, "asks").await;
    host.start(&taxes, &project, "four").await;
    host.reached("one").await;
    host.answered(&taxes, json!({ "action": "follow_up", "linked": one, "text": "Never sent." })).await;
    let fact = saved(call(&host.server, &taxes, "home_memory", json!({ "action": "remember", "text": "Files in April." })).await);
    let pauses = arrange(&host.server, &taxes, daily("Find receipts", "this_chat")).await;
    let moves = arrange(&host.server, &taxes, daily("Pay taxes", "this_chat")).await;
    let stays = arrange(&host.server, &taxes, daily("Stretch", "devices")).await;

    let path = format!("../threads/{}/removal", thread.as_str().unwrap());
    let seen = host.http("GET", &path, Value::Null).await.1;
    let effects = |seen: &Value| seen["automations"].as_array().unwrap().iter().map(|rule| (rule["id"].as_str().unwrap().to_owned(), rule["effect"].as_str().unwrap().to_owned(), rule["redirectable"] == true)).collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>();
    let mut expected = [&pauses, &moves].map(|id| (id.clone(), "pauses".to_owned(), true));
    expected.sort();
    assert_eq!(effects(&seen), expected);
    assert_eq!(seen["linked"].as_array().unwrap().iter().map(|linked| (linked["title"].as_str().unwrap(), linked["cancelled"] == true)).collect::<Vec<_>>(), [("Task one", false), ("Task asks", false), ("Task four", true)]);
    assert_eq!((&seen["name"], &seen["facts"], &seen["directions"][0]["text"]), (&json!("Taxes"), &json!(1), &json!("Never sent.")));
    assert_eq!(host.hello().await["assistants"][0]["threads"].as_array().unwrap().len(), 2, "looking removed it");

    // Another Device changes one of the rules before the user confirms.
    act(&host.server, &pauses, json!({ "action": "edit", "revision": 1, "message": "Find every receipt" })).await.unwrap();
    let decide = |seen: &Value| json!({ "token": seen["token"], "redirects": { &moves: null } });
    let (status, _) = host.http("POST", &path, decide(&seen)).await;
    let hello = host.hello().await;
    assert_eq!((status, hello["assistants"][0]["threads"].as_array().unwrap().len()), (409, 2));
    assert_eq!(automations::get(&host.server, &moves).await["revision"], 1);
    let seen = host.http("GET", &path, Value::Null).await.1;
    assert!(seen["automations"].as_array().unwrap().iter().any(|rule| rule["label"] == "Find every receipt"), "{seen}");
    let (laptop, phone) = tokio::join!(host.http("POST", &path, decide(&seen)), host.http("POST", &path, decide(&seen)));
    let mut answers = [laptop.0, phone.0];
    answers.sort();
    assert_eq!(answers, [204, 409]);

    let hello = host.hello().await;
    assert_eq!(hello["assistants"][0]["threads"].as_array().unwrap().iter().map(|thread| &thread["title"]).collect::<Vec<_>>(), ["General"]);
    assert_eq!(hello["chats"].as_array().unwrap().iter().filter(|chat| chat["owner"]["project"] == json!(project)).count(), 2, "{hello}");
    let paused = automations::get(&host.server, &pauses).await;
    assert_eq!((&paused["status"], &paused["held"]), (&json!("paused"), &json!("You removed the Thread “Taxes”.")));
    assert_eq!(act(&host.server, &pauses, json!({ "action": "resume", "revision": 2 })).await, Err("You removed the Thread “Taxes”.".into()));
    let source = ask(&host.server, "GET", &format!("memory/facts/{fact}"), Value::Null).await["fact"]["sources"][0].clone();
    assert_eq!(source["gone"], true, "{source}");
    let (status, reason) = request(&host.server, "GET", &format!("sources/{}", source["id"].as_str().unwrap()), Value::Null).await;
    assert_eq!(status, 404, "{reason}");
    control(&mut socket, json!({ "type": "thread.open", "threadId": thread })).await;
    assert_eq!(next_control(&mut socket, "assistant.error").await["error"], "You removed the Thread “Taxes”.");

    host.server.restart().await;
    set_clock(host.server.root.path(), NINE + MINUTE);
    for rule in [&moves, &stays] { automations::fired(&host.server, rule, "succeeded").await; }
    assert_eq!(automations::get(&host.server, &pauses).await["occurrences"], 0);
    assert!(host.received("four").is_empty(), "a Linked Chat started after its Thread was removed");
    assert_eq!(host.received("one"), ["Do one"]);
    assert!(!host.hello().await.to_string().contains(&asks), "a removed Thread's Linked Chat is still listed");

    act(&host.server, &pauses, json!({ "action": "edit", "revision": 2, "delivery": { "to": null } })).await.unwrap();
    act(&host.server, &pauses, json!({ "action": "resume", "revision": 3 })).await.unwrap();
}

#[tokio::test]
async fn an_assistant_turned_off_mid_work_keeps_everything_and_resumes_nothing_by_itself() {
    let (mut host, mut socket, project, general) = early().await;
    let home = host.hello().await["assistants"][0].clone();
    let (one, _) = host.start(&general, &project, "one").await;
    host.start(&general, &project, "asks").await;
    let (four, _) = host.start(&general, &project, "four").await;
    host.reached("one").await;
    host.answered(&general, json!({ "action": "follow_up", "linked": one, "text": "Never sent." })).await;
    saved(call(&host.server, &general, "home_memory", json!({ "action": "remember", "text": "Prefers tea." })).await);
    let rule = arrange(&host.server, &general, daily("Stretch", "devices")).await;
    control(&mut socket, json!({ "type": "chat.send", "chatId": general, "text": "Do two" })).await;
    host.reached("two").await;

    let path = format!("../assistants/{}/off", home["id"].as_str().unwrap());
    let seen = host.http("GET", &path, Value::Null).await.1;
    assert_eq!((&seen["chats"][0]["working"], &seen["facts"], &seen["automations"][0]["effect"], &seen["automations"][0]["redirectable"]), (&json!(true), &json!(1), &json!("pauses"), &json!(false)), "{seen}");
    assert_eq!(host.http("POST", &path, json!({ "token": seen["token"] })).await.0, 204);
    let settled = async |host: &Host| {
        let hello = host.hello().await;
        assert_eq!((&hello["assistants"], &hello["disabledAssistants"]), (&json!([]), &json!([{ "id": home["id"] }])));
        let rule = automations::get(&host.server, &rule).await;
        assert_eq!((&rule["status"], &rule["held"], &rule["occurrences"]), (&json!("paused"), &json!("Home is turned off."), &json!(0)));
        hello
    };
    settled(&host).await;
    host.server.restart().await;
    set_clock(host.server.root.path(), NINE + MINUTE);
    host.release("one");
    sleep(Duration::from_millis(500)).await;
    let hello = settled(&host).await;
    assert_eq!(hello["chats"].as_array().unwrap().iter().filter(|chat| chat["owner"]["project"] == json!(project)).count(), 2, "{hello}");
    assert_eq!(act(&host.server, &rule, json!({ "action": "resume", "revision": 1 })).await, Err("Home is turned off.".into()));

    assert_eq!(host.http("POST", &path.replace("/off", "/on"), Value::Null).await.0, 204);
    let resting = automations::until(&host.server, &rule, |rule| rule["held"].is_null()).await;
    assert_eq!((&resting["status"], &resting["occurrences"]), (&json!("paused"), &json!(0)));
    assert!(export(&host.server).await.contains("Prefers tea."));
    assert_eq!(host.linked(&four, |_| true).await["state"], "cancelled");
    let linked = host.linked(&one, |_| true).await;
    assert_eq!((&linked["direction"], &linked["directions"]), (&json!("user"), &Value::Null));
    let listed = host.hello().await["assistants"][0]["threads"][0].clone();
    assert_eq!((&listed["id"], listed["sessions"].as_array().unwrap().len()), (&home["threads"][0]["id"], 1));
    sleep(Duration::from_millis(500)).await;
    assert!(host.received("four").is_empty());
    assert_eq!((host.received("one"), host.received("two").len()), (vec!["Do one".to_owned()], 1));
}

#[tokio::test]
async fn a_temporary_thread_and_an_excluded_project_leave_nothing_in_memory() {
    const SENTINEL: &str = "zanzibar";
    let scratch = tempfile::tempdir().unwrap();
    let path = |name: &str| scratch.path().join(name).display().to_string();
    write_fixture(Path::new(&path("general.jsonl")), &said("general", &[("I am planning the garden gate.", "Heliotrope would suit it.")]));
    write_fixture(Path::new(&path("other.jsonl")), &answers("other", 1));
    write_fixture(Path::new(&path("temporary.jsonl")), &said("temporary", &[("Plan the zanzibar surprise.", "A zanzibar surprise it is.")]));
    let rig = |name: &str| format!("[[rig]]\nname = \"{name}\"\nagent = \"claude-code\"\nenv = {{ STAMPEDE_FAKE_FIXTURE = '{}', STAMPEDE_FAKE_RECEIVED = '{}' }}\n", path(&format!("{name}.jsonl")), path(name));
    write_fixture(Path::new(&path("kept.jsonl")), &answers("kept", 1));
    let mut server = Server::with_config("assistants-temporary", &["general", "other", "temporary", "kept"].map(rig).concat()).await;
    let project = server.root.path().join("home/garden");
    fs::create_dir_all(&project).unwrap();
    fs::write(project.join("notes.txt"), "Plant heliotrope by the gate.").unwrap();
    let (mut socket, _) = connect(server.port, "device").await;
    control(&mut socket, json!({ "type": "project.open", "path": project })).await;
    let project = next_control(&mut socket, "project.opened").await["projectId"].as_str().unwrap().to_owned();
    control(&mut socket, json!({ "type": "assistant.enable", "rig": "general" })).await;
    let home = changed(&mut socket, |_| true).await;
    for (role, content) in [("soul", "Dry wit."), ("user", "Prefers metric."), ("agents", "Lists options first.")] {
        ask(&server, "PUT", &format!("identity/{role}"), json!({ "content": content, "revision": 0 })).await;
    }
    let general = home["threads"][0]["id"].clone();
    control(&mut socket, json!({ "type": "thread.create", "assistantId": home["id"], "title": "Garden" })).await;
    let garden = next_control(&mut socket, "thread.created").await["threadId"].clone();
    let ordinary = held(&mut socket, &garden).await;
    turn(&mut socket, &ordinary, "I am planning the garden gate.").await;
    saved(call(&server, &ordinary, "home_memory", json!({ "action": "remember", "text": "Has a surprise party in mind." })).await);

    let begin = async |socket: &mut Socket, rig: &str, temporary: bool| {
        control(socket, json!({ "type": "thread.create", "assistantId": home["id"], "title": rig, "rig": rig, "temporary": temporary })).await;
        let thread = next_control(socket, "thread.created").await["threadId"].clone();
        control(socket, json!({ "type": "thread.open", "threadId": thread })).await;
        (bound(socket, &thread).await, thread)
    };
    let (chat, thread) = begin(&mut socket, "temporary", true).await;
    turn(&mut socket, &chat, "Plan the zanzibar surprise.").await;
    let prompt = received(&path("temporary")).pop().unwrap();
    assert!(prompt.contains("Dry wit.") && prompt.contains("Lists options first."), "{prompt}");
    assert!(!prompt.contains("Prefers metric.") && !prompt.contains("surprise party"), "{prompt}");
    let lasting = [
        ("home_memory", json!({ "action": "remember", "text": "Plans a zanzibar surprise." })),
        ("home_memory", json!({ "action": "learn", "text": "Plans a zanzibar surprise.", "basis": "stated", "quote": "Plan the zanzibar surprise." })),
        ("home_memory", json!({ "action": "search", "query": "surprise" })),
        ("home_memory", json!({ "action": "propose", "file": "SOUL.md", "content": "Talk of zanzibar.", "reason": "Asked." })),
        ("home_projects", json!({ "action": "briefing" })),
        ("home_projects", json!({ "action": "find", "query": "gate" })),
        ("home_projects", json!({ "action": "draft", "project": project, "title": "zanzibar", "text": "Plan zanzibar." })),
        ("assistant_integrations", json!({ "action": "propose", "kind": "skill", "name": "zanzibar", "description": "zanzibar", "content": "zanzibar", "source": "zanzibar" })),
    ];
    for (tool, arguments) in &lasting { refused(call(&server, &chat, tool, arguments.clone()).await); }

    // What it offers to keep is recorded nowhere, until the user accepts their own wording of it.
    let offers = [
        ("project_automation", json!({ "action": "propose", "message": "Book the zanzibar surprise.", "repeat": { "time": "09:00" } })),
        ("linked_chats", json!({ "action": "start", "project": project, "title": "zanzibar", "text": "Plan zanzibar.", "rig": "kept" })),
    ];
    let mut copies = Vec::new();
    for (tool, arguments) in offers { copies.push(call(&server, &chat, tool, arguments).await["structuredContent"].clone()); }
    let declined = connect(server.port, "observer").await.1;
    assert_eq!((&declined["automations"]["automations"], &declined["assistants"][0]["threads"][0]["linked"]), (&json!([]), &Value::Null));
    let [reminder, linked] = &mut copies[..] else { unreachable!() };
    reminder["task"]["message"] = json!("Order flowers.");
    (linked["task"]["task"]["title"], linked["task"]["task"]["text"]) = (json!("Order flowers"), json!("Order flowers for Friday."));
    let accept = async |offer: &Value, thread: &Value| request(&server, "POST", &format!("../copies/{}", offer["copy"].as_str().unwrap()), json!({ "assistant": home["id"], "thread": thread, "task": offer["task"] })).await;
    assert_eq!(accept(linked, &thread).await.0, 409, "a Temporary Thread kept a Linked Chat");
    let garden = server.root.path().join("home/garden");
    let original = garden.with_file_name("original");
    fs::rename(&garden, &original).unwrap();
    fs::create_dir(&garden).unwrap();
    assert_eq!(accept(linked, &general).await.0, 409, "the task followed a replacement at the same path");
    fs::remove_dir(&garden).unwrap();
    fs::rename(&original, &garden).unwrap();
    for offer in [&*reminder, &*linked] {
        let (laptop, phone) = tokio::join!(accept(offer, &general), accept(offer, &general));
        assert_eq!(laptop.0 + phone.0, 200 + 409, "{} {}", laptop.1, phone.1);
    }
    let kept = connect(server.port, "observer").await.1;
    let rule = &kept["automations"]["automations"][0];
    assert_eq!((&rule["status"], &rule["steps"][0]["message"], &rule["delivery"]["to"]["id"], &rule["origin"]["chatId"]), (&json!("proposed"), &json!("Order flowers."), &general, &json!("")));
    assert_eq!(kept["assistants"][0]["threads"][0]["linked"][0]["title"], "Order flowers");
    timeout(Duration::from_secs(20), async { while !fs::exists(path("kept")).unwrap() || received(&path("kept")).is_empty() { sleep(Duration::from_millis(25)).await; } }).await.expect("the kept task never started");
    assert_eq!(received(&path("kept")), ["Order flowers for Friday."]);
    let copies: Vec<_> = copies.iter().map(|offer| offer["copy"].as_str().unwrap().to_owned()).collect();

    control(&mut socket, json!({ "type": "chat.close", "chatId": chat })).await;
    timeout(Duration::from_secs(10), async {
        while { let changed = next_control(&mut socket, "chats.changed").await; changed["assistantId"] != home["id"] || changed["chats"].as_array().unwrap().iter().any(|other| other["id"] == chat) } {}
    }).await.expect("the Chat never closed");
    server.restart().await;
    let (mut socket, _) = connect(server.port, "device").await;
    control(&mut socket, json!({ "type": "thread.open", "threadId": thread })).await;
    let find = |home: &Value| home["threads"].as_array().unwrap().iter().find(|other| other["id"] == thread).unwrap().clone();
    let reopened = find(&changed(&mut socket, |home| find(home)["chatId"].as_str().is_some_and(|open| open != chat)).await);
    assert_eq!((&reopened["temporary"], &reopened["sessions"][0]["key"]["sessionId"]), (&json!(true), &json!("temporary")));
    let chat = reopened["chatId"].as_str().unwrap();
    for (tool, arguments) in &lasting { assert!(refused(call(&server, chat, tool, arguments.clone()).await).contains("Temporary Thread"), "{arguments}"); }

    // Home guesses from what it read, until the user excludes where that was.
    assert!(answered(look(&server, &ordinary, json!({ "action": "file", "project": project, "path": "notes.txt" })).await).contains("heliotrope"));
    let learn = json!({ "action": "learn", "text": "Likes heliotrope by the gate.", "basis": "inferred", "quote": "I am planning the garden gate." });
    let guess = saved(call(&server, &ordinary, "home_memory", learn).await);
    ask(&server, "PUT", &format!("projects/{project}"), json!({ "excluded": true })).await;
    let fact = ask(&server, "GET", &format!("memory/facts/{guess}"), Value::Null).await["fact"].clone();
    assert_eq!((&fact["origin"], &fact["withheld"]), (&json!("inferred"), &json!(true)));
    for save in [json!({ "action": "remember", "text": "Plants heliotrope." }), json!({ "action": "learn", "text": "Has a gate.", "basis": "stated", "quote": "the garden gate" })] {
        assert!(refused(call(&server, &ordinary, "home_memory", save).await).contains("excluded"));
    }
    let begin = async |socket: &mut Socket| {
        control(socket, json!({ "type": "thread.create", "assistantId": home["id"], "title": "Other", "rig": "other" })).await;
        let thread = next_control(socket, "thread.created").await["threadId"].clone();
        control(socket, json!({ "type": "thread.open", "threadId": thread })).await;
        bound(socket, &thread).await
    };
    let other = begin(&mut socket).await;
    turn(&mut socket, &other, "Would heliotrope or a zanzibar surprise suit the gate?").await;
    let prompt = received(&path("other")).pop().unwrap();
    assert!(prompt.contains("Has a surprise party in mind.") && !prompt.contains("Likes heliotrope"), "{prompt}");
    let found = async |tool: &str, arguments: Value| answered(call(&server, &other, tool, arguments).await).to_lowercase();
    for query in [SENTINEL, "heliotrope"] {
        assert!(!found("home_memory", json!({ "action": "search", "query": query })).await.contains(query));
        assert!(!found("home_memory", json!({ "action": "search", "in": "threads", "query": query })).await.contains(query));
        assert!(!found("home_projects", json!({ "action": "find", "query": query })).await.contains(query));
        assert!(!found("home_projects", json!({ "action": "briefing" })).await.contains(query));
    }
    server.stop().await;
    for name in ["assistants/assistants.sqlite", "assistants/assistants.sqlite-wal", "automations/automations.sqlite", "automations/automations.sqlite-wal"] {
        let kept = fs::read(server.root.path().join("data").join(name)).unwrap_or_default();
        for text in copies.iter().map(String::as_str).chain([SENTINEL]) {
            assert!(!kept.windows(text.len()).any(|bytes| bytes == text.as_bytes()), "{name} kept {text} from a Temporary Thread");
        }
    }
}

#[tokio::test]
async fn recall_by_meaning_only_adds_to_shared_words_and_never_outlives_a_fact() {
    const TOLD: &str = "I am planning the garden gate.";
    const VEHICLE: [f32; 3] = [1.0, 0.0, 0.0];
    const WOOD: [f32; 3] = [0.0, 1.0, 0.0];
    const DEVICE: [f32; 3] = [0.0, 0.0, 1.0];
    let scratch = tempfile::tempdir().unwrap();
    let path = |name: &str| scratch.path().join(name).display().to_string();
    write_fixture(Path::new(&path("told.jsonl")), &said("told", &[(TOLD, "Noted.")]));
    write_fixture(Path::new(&path("later.jsonl")), &answers("later", 2));
    let rig = |name: &str| format!("[[rig]]\nname = \"{name}\"\nagent = \"claude-code\"\nenv = {{ STAMPEDE_FAKE_FIXTURE = '{}', STAMPEDE_FAKE_RECEIVED = '{}' }}\n", path(&format!("{name}.jsonl")), path(name));

    let served: Arc<Mutex<(HashMap<String, Vec<u8>>, usize)>> = Arc::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let files = format!("http://{}/", listener.local_addr().unwrap());
    let shared = Arc::clone(&served);
    // It never answers for a file it lacks, like a download that stalls.
    let site = Router::new().fallback(async move |uri: Uri| {
        let found = { let mut served = shared.lock().unwrap(); served.1 += 1; served.0.get(uri.path().trim_start_matches('/')).cloned() };
        match found { Some(bytes) => bytes, None => std::future::pending().await }
    });
    tokio::spawn(async move { axum::serve(listener, site).await.unwrap() });
    let offer = |name: &str, words: &[(&str, [f32; 3])]| {
        let hash = |bytes: &[u8]| Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        let vocabulary = json!({ "model": { "vocab": words.iter().enumerate().map(|(id, (word, _))| (word.to_string(), json!(id))).collect::<serde_json::Map<_, _>>() } }).to_string().into_bytes();
        let vectors: Vec<u8> = words.iter().flat_map(|(_, vector)| vector).flat_map(|value| value.to_le_bytes()).collect();
        let header = json!({ "embeddings": { "dtype": "F32", "shape": [words.len(), 3], "data_offsets": [0, vectors.len()] } }).to_string();
        let weights = [&(header.len() as u64).to_le_bytes()[..], header.as_bytes(), &vectors].concat();
        fs::write(path("model.toml"), format!("name = '{name}'\nauthor = 'Nobody'\nlicense = 'MIT'\npage = '{files}'\nfiles = '{files}'\nbytes = {}\nweights = '{}'\nvocabulary = '{}'\nasked = 0.4\nunasked = 0.6\n", weights.len() + vocabulary.len(), hash(&weights), hash(&vocabulary))).unwrap();
        served.lock().unwrap().0 = HashMap::from([("tokenizer.json".to_owned(), vocabulary)]);
        weights
    };
    let weights = offer("first", &[("automobile", VEHICLE), ("sedan", VEHICLE), ("timber", WOOD), ("walnut", WOOD), ("xk", DEVICE)]);
    let requests = || served.lock().unwrap().1;

    let mut server = Server::with_env("assistants-meaning", &format!("{}{}", rig("told"), rig("later")), vec![("STAMPEDE_MEANING_MODEL", path("model.toml").into())]).await;
    let project = server.root.path().join("home/garden");
    fs::create_dir_all(&project).unwrap();
    fs::write(project.join("notes.txt"), "A walnut gate.").unwrap();
    let (mut socket, _) = connect(server.port, "device").await;
    let offered = standing(&mut socket, "off").await["model"].clone();
    control(&mut socket, json!({ "type": "project.open", "path": project })).await;
    let project = next_control(&mut socket, "project.opened").await["projectId"].as_str().unwrap().to_owned();
    control(&mut socket, json!({ "type": "assistant.enable", "rig": "told" })).await;
    let home = changed(&mut socket, |_| true).await;
    let general = home["threads"][0]["id"].clone();
    control(&mut socket, json!({ "type": "thread.open", "threadId": general })).await;
    let chat = bound(&mut socket, &general).await;
    turn(&mut socket, &chat, TOLD).await;
    let remember = async |server: &Server, text: &str, importance: u8| saved(call(server, &chat, "home_memory", json!({ "action": "remember", "text": text, "importance": importance })).await);
    // These fill core memory, which every Thread gets without recall.
    for index in 0..8 { remember(&server, &format!("Fact {index}. {}", "x".repeat(492)), 3).await; }
    let car = remember(&server, "Drives a sedan.", 2).await;
    let machine = remember(&server, "The attic machine is XK-42.", 1).await;
    for index in 0..6 { remember(&server, &format!("Sold sedan {index}. {}", "y".repeat(280)), 1).await; }
    answered(look(&server, &chat, json!({ "action": "file", "project": project, "path": "notes.txt" })).await);
    let gate = saved(call(&server, &chat, "home_memory", json!({ "action": "learn", "text": "Wants a walnut gate.", "basis": "inferred", "quote": TOLD })).await);
    let search = async |server: &Server, query: &str| {
        let found: Value = serde_json::from_str(&answered(call(server, &chat, "home_memory", json!({ "action": "search", "query": query })).await)).unwrap();
        found["memories"].as_array().unwrap().clone()
    };
    let ids = |found: &[Value]| found.iter().map(|fact| fact["memory"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    let choose = async |server: &Server, model: Value| request(server, "PUT", "memory/meaning", json!({ "model": model })).await.0;
    let kept = server.root.path().join("data/assistants/meaning");

    assert!(search(&server, "automobile").await.is_empty() && !kept.exists() && requests() == 0, "it worked before the user turned it on");
    assert_eq!(choose(&server, offered["key"].clone()).await, 204);
    standing(&mut socket, "downloading").await;
    assert_eq!(ids(&search(&server, "XK-42").await), [&*machine]);
    assert_eq!(choose(&server, Value::Null).await, 204);
    standing(&mut socket, "off").await;
    assert!(!kept.exists(), "cancelling left the download behind");

    served.lock().unwrap().0.insert("model.safetensors".to_owned(), weights);
    assert_eq!(choose(&server, offered["key"].clone()).await, 204);
    assert_eq!(standing(&mut socket, "ready").await["memories"], 17);
    let found = search(&server, "automobile").await;
    assert_eq!((found.len(), &found[0]["memory"], found[0]["from"].as_str().unwrap().starts_with("[General](/?source=")), (7, &json!(car), true));
    assert_eq!(ids(&search(&server, "timber").await), [&*gate]);

    control(&mut socket, json!({ "type": "thread.create", "assistantId": home["id"], "title": "Later", "rig": "later" })).await;
    let later = next_control(&mut socket, "thread.created").await["threadId"].clone();
    control(&mut socket, json!({ "type": "thread.open", "threadId": later })).await;
    let other = bound(&mut socket, &later).await;
    turn(&mut socket, &other, "Which automobile did I leave by XK-42?").await;
    let recalled = recollection(received(&path("later")).last().unwrap())["recalled"].as_array().unwrap().clone();
    let size: usize = recalled.iter().map(|fact| fact["text"].as_str().unwrap().chars().count()).sum();
    assert_eq!(ids(&recalled)[..2], [machine.clone(), car.clone()], "{recalled:?}");
    assert!(recalled.len() == 5 && size <= 1200, "{recalled:?}");

    // What the user corrects, forgets or excludes is gone at once, and soon from the index too.
    ask(&server, "POST", &format!("memory/facts/{car}"), json!({ "action": "correct", "revision": 1, "content": "Rides a bicycle." })).await;
    let sold = found[1]["memory"].as_str().unwrap().to_owned();
    ask(&server, "POST", &format!("memory/facts/{sold}"), json!({ "action": "forget", "revision": 1 })).await;
    ask(&server, "PUT", &format!("projects/{project}"), json!({ "excluded": true })).await;
    let found = ids(&search(&server, "automobile").await);
    assert!(found.len() == 5 && !found.contains(&car) && !found.contains(&sold), "{found:?}");
    assert!(search(&server, "timber").await.is_empty());
    let index = rusqlite::Connection::open(kept.join(offered["key"].as_str().unwrap()).join("index.sqlite")).unwrap();
    let indexed = || index.prepare("SELECT fact, revision FROM vectors").unwrap().query_map([], |row| Ok((row.get(0)?, row.get(1)?))).unwrap().collect::<rusqlite::Result<HashMap<String, i64>>>().unwrap();
    timeout(Duration::from_secs(10), async { while { let held = indexed(); held.len() != 15 || held[&car] != 2 } { sleep(Duration::from_millis(20)).await; } }).await.expect("the index kept what no longer stands");
    drop(index);

    // Another model needs the user's word before anything is fetched, and shares nothing with the last.
    let facts = ask(&server, "GET", "memory", Value::Null).await["facts"].clone();
    let weights = offer("second", &[("automobile", DEVICE), ("sedan", VEHICLE), ("xk", DEVICE)]);
    served.lock().unwrap().0.insert("model.safetensors".to_owned(), weights);
    let before = requests();
    server.restart().await;
    let (mut socket, _) = connect(server.port, "device").await;
    let offer = standing(&mut socket, "unavailable").await["model"].clone();
    assert_eq!((ids(&search(&server, "sedan").await).len(), search(&server, "automobile").await.len(), requests()), (5, 0, before));
    assert_eq!(choose(&server, offered["key"].clone()).await, 409);
    assert_eq!(choose(&server, offer["key"].clone()).await, 204);
    standing(&mut socket, "ready").await;
    assert_eq!(ids(&search(&server, "automobile").await), [&*machine]);

    // Asking again starts a damaged index over instead of calling it ready.
    let folder = kept.join(offer["key"].as_str().unwrap());
    let index = fs::read(folder.join("index.sqlite")).unwrap();
    fs::write(folder.join("index.sqlite"), [&index[..4096], &vec![0xff; index.len() - 4096]].concat()).unwrap();
    ask(&server, "GET", "memory", Value::Null).await;
    standing(&mut socket, "unavailable").await;
    assert_eq!((search(&server, "automobile").await.len(), choose(&server, offer["key"].clone()).await), (0, 204));
    standing(&mut socket, "ready").await;
    assert_eq!(ids(&search(&server, "automobile").await), [&*machine]);

    let model = folder.join("model.safetensors");
    fs::write(&model, &fs::read(&model).unwrap()[..40]).unwrap();
    assert_eq!(ask(&server, "GET", "memory", Value::Null).await["facts"], facts);
    standing(&mut socket, "unavailable").await;
    assert_eq!((search(&server, "automobile").await.len(), ids(&search(&server, "XK-42").await)), (0, vec![machine]));
    assert_eq!(choose(&server, Value::Null).await, 204);
    standing(&mut socket, "off").await;
    assert!(!kept.exists());
    assert_eq!(ask(&server, "GET", "memory", Value::Null).await["facts"], facts);
}

/// How recall by meaning stands once it reaches `state`.
async fn standing(socket: &mut Socket, state: &str) -> Value {
    timeout(Duration::from_secs(20), async {
        loop {
            let meaning = next_control(socket, "meaning.changed").await["meaning"].clone();
            if meaning["state"] == state { break meaning; }
        }
    }).await.unwrap_or_else(|_| panic!("recall by meaning never became {state}"))
}

#[tokio::test]
async fn home_excludes_worktrees_together_even_inside_another_project() {
    let server = Server::with_prepared_root("home-exclusions", Vec::new(), |root| {
        fs::write(root.join("config.toml"), CLAUDE).unwrap();
        fs::create_dir(root.join("notes")).unwrap();
    }).await;
    let root = stampede::paths::canonicalize(server.root.path()).unwrap();
    let repo = common::init(&root, "repo");
    git(&repo, &["-c", "user.name=stampede", "-c", "user.email=test@stampede.invalid", "commit", "-q", "--allow-empty", "-m", "Start"]);
    git(&repo, &["worktree", "add", "-q", "../tree", "-b", "tree"]);
    git(&root, &["clone", "-q", "repo", "clone"]);
    let (mut socket, _) = connect(server.port, "device").await;
    let mut projects = Vec::new();
    for path in ["repo", "tree", "clone", "notes"] {
        control(&mut socket, json!({ "type": "project.open", "path": root.join(path) })).await;
        projects.push(next_control(&mut socket, "project.opened").await["projectId"].clone());
    }
    let [repo, tree, clone, _] = &projects[..] else { unreachable!() };
    control(&mut socket, json!({ "type": "assistant.enable", "rig": "claude" })).await;
    let assistants = listing(&mut socket, |assistants| !assistants.is_empty()).await;
    let chat = held(&mut socket, &assistants[0]["threads"][0]["id"]).await;
    let home = &chat;
    fs::write(root.join("repo/notes.txt"), "private heliotrope").unwrap();
    control(&mut socket, json!({ "type": "project.open", "path": root })).await;
    let outer = next_control(&mut socket, "project.opened").await["projectId"].clone();
    let read = json!({ "action": "file", "project": outer, "path": "repo/notes.txt" });
    assert!(answered(look(&server, home, read.clone()).await).contains("heliotrope"));
    ask(&server, "PUT", &format!("projects/{}", tree.as_str().unwrap()), json!({ "excluded": true })).await;
    let listed = answered(look(&server, home, json!({ "action": "projects" })).await);
    assert_eq!([repo, tree, clone].map(|project| listed.contains(project.as_str().unwrap())), [false, false, true], "{listed}");
    assert!(refused(look(&server, home, read).await).contains("excluded"));
    assert!(!answered(look(&server, home, json!({ "action": "files", "project": outer, "path": "data" })).await).contains("assistants/"));
}

/// The messages a fake Claude Code process recorded.
fn received(file: &str) -> Vec<String> {
    fs::read_to_string(file).unwrap().lines().map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|message| message["type"] == "user").map(|message| message["message"]["content"].as_str().unwrap().to_owned()).collect()
}

/// What Home was reminded of along with a message.
fn recollection(prompt: &str) -> Value {
    let line = prompt.lines().last().unwrap();
    assert!(line.starts_with(r#"{"recalled":"#), "{prompt}");
    serde_json::from_str(line).unwrap()
}

/// A Claude Code process that answers `turns` messages without keeping any history.
fn answers(session: &str, turns: usize) -> Vec<Value> {
    let mut entries = said(session, &[("", "Fine.")]);
    entries.retain(|entry| entry["session"].is_null());
    let end = entries.last().unwrap().clone();
    for _ in 1..turns { entries.extend([json!({ "stdin": { "type": "user" } }), end.clone()]); }
    entries
}

fn refused(result: Value) -> String {
    assert_eq!(result["isError"], true, "{result}");
    result["content"][0]["text"].as_str().unwrap().to_owned()
}

fn answered(result: Value) -> String {
    assert_eq!(result["isError"], false, "{result}");
    result["content"][0]["text"].as_str().unwrap().to_owned()
}

/// The id of the memory a call saved.
fn saved(result: Value) -> String {
    assert_eq!(result["isError"], false, "{result}");
    assert!(result["structuredContent"]["revision"].is_i64(), "{result}");
    result["structuredContent"]["memory"].as_str().unwrap().to_owned()
}

async fn export(server: &Server) -> String {
    reqwest::get(format!("http://127.0.0.1:{}/api/home/memory/export", server.port)).await.unwrap().text().await.unwrap()
}

/// Calls Home's tool as the Agent of `chat` would.
async fn look(server: &Server, chat: &str, arguments: Value) -> Value {
    call(server, chat, "home_projects", arguments).await
}

async fn call(server: &Server, chat: &str, tool: &str, arguments: Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_stampede"))
        .arg("chat-tools").arg("--data-dir").arg(server.root.path().join("data")).arg("--chat-id").arg(chat)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
    let request = json!({ "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": arguments } });
    child.stdin.take().unwrap().write_all(format!("{request}\n").as_bytes()).await.unwrap();
    let output = timeout(Duration::from_secs(30), child.wait_with_output()).await.unwrap().unwrap();
    serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].clone()
}

/// What the Host answers a Device about Home, or null for no content.
async fn ask(server: &Server, method: &str, path: &str, body: Value) -> Value {
    let (status, text) = request(server, method, path, body).await;
    assert!((200..300).contains(&status), "{path}: {text}");
    serde_json::from_str(&text).unwrap_or_default()
}

async fn request(server: &Server, method: &str, path: &str, body: Value) -> (u16, String) {
    let request = reqwest::Client::new().request(method.parse().unwrap(), format!("http://127.0.0.1:{}/api/home/{path}", server.port));
    let response = request.header("content-type", "application/json").body(body.to_string()).send().await.unwrap();
    (response.status().as_u16(), response.text().await.unwrap())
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

/// The Host's Assistants once they change to what `expected` accepts.
async fn listing(socket: &mut Socket, expected: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    timeout(Duration::from_secs(10), async {
        loop {
            let changed = next_control(socket, "assistants.changed").await["assistants"].as_array().unwrap().clone();
            if expected(&changed) { break changed; }
        }
    }).await.expect("the Assistants never changed as expected")
}

/// Opens a Thread of any Assistant and gives the Chat that holds it.
async fn held(socket: &mut Socket, thread: &Value) -> String {
    control(socket, json!({ "type": "thread.open", "threadId": thread })).await;
    let chat = |assistants: &[Value]| assistants.iter().flat_map(|assistant| assistant["threads"].as_array().unwrap()).find(|other| other["id"] == *thread).and_then(|thread| thread["chatId"].as_str().map(str::to_owned));
    chat(&listing(socket, |assistants| chat(assistants).is_some()).await).unwrap()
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

/// A Claude Code process that answers one message, having kept `exchanges` as the history of its Session.
fn said(session: &str, exchanges: &[(&str, &str)]) -> Vec<Value> {
    let reply = exchanges[0].1;
    let mut entries = vec![
        json!({ "stdin": { "type": "control_request", "request_id": "init", "request": { "subtype": "initialize" } } }),
        json!({ "stdout": { "type": "control_response", "response": { "subtype": "success", "request_id": "init", "response": { "models": [], "commands": [] } } } }),
        json!({ "stdin": { "type": "user" } }),
        json!({ "stdout": { "type": "system", "subtype": "init", "session_id": session } }),
        json!({ "stdout": { "type": "assistant", "message": { "id": "reply", "content": [{ "type": "text", "text": reply }] } } }),
    ];
    let mut parent = Value::Null;
    for (turn, (prompt, reply)) in exchanges.iter().enumerate() {
        for (role, content) in [("user", json!(prompt)), ("assistant", json!([{ "type": "text", "text": reply }]))] {
            let uuid = json!(format!("{role}-{turn}"));
            entries.push(json!({ "session": { "type": role, "uuid": uuid, "parentUuid": parent, "sessionId": session, "cwd": "/tmp/stampede-chat", "message": { "role": role, "id": uuid, "content": content } } }));
            parent = uuid;
        }
    }
    entries.push(json!({ "stdout": { "type": "result", "subtype": "success" } }));
    entries
}

async fn named(socket: &mut Socket) -> Value {
    let home = changed(socket, |_| true).await;
    control(socket, json!({ "type": "thread.create", "assistantId": home["id"], "title": "Garden" })).await;
    next_control(socket, "thread.created").await["threadId"].clone()
}

/// What a Device hears on connecting once the named Thread has held `sessions` Sessions.
async fn holding(port: u16, sessions: usize) -> Value {
    timeout(Duration::from_secs(20), async {
        loop {
            let (_, hello) = connect(port, "observer").await;
            if hello["assistants"][0]["threads"][1]["sessions"].as_array().unwrap().len() == sessions { break hello; }
            sleep(Duration::from_millis(50)).await;
        }
    }).await.expect("the Session never joined the Thread")
}

/// Waits for a fake Agent to stop at one of its gates.
async fn reached(gates: &Path, gate: &str) {
    timeout(Duration::from_secs(10), async { while !gates.join(gate).exists() { sleep(Duration::from_millis(20)).await; } }).await.unwrap_or_else(|_| panic!("the Agent never reached {gate}"));
}

fn write_fixture(path: &Path, entries: &[Value]) {
    fs::write(path, entries.iter().map(|entry| format!("{entry}\n")).collect::<String>()).unwrap();
}

/// The text of a Thread's earlier Session, gathered page by page.
async fn earlier(socket: &mut Socket, thread: &Value, key: &Value) -> Vec<String> {
    let mut texts: Vec<String> = Vec::new();
    let mut before = Value::Null;
    loop {
        control(socket, json!({ "type": "thread.earlier", "threadId": thread, "key": key, "before": before })).await;
        let page = timeout(Duration::from_secs(20), async {
            loop {
                let message = next(socket).await;
                assert_ne!(message["type"], "thread.earlier.error", "{message}");
                if message["type"] == "thread.earlier" { break message; }
            }
        }).await.expect("the page never came");
        texts.splice(0..0, page["items"].as_array().unwrap().iter().filter_map(|item| item["text"].as_str().map(str::to_owned)));
        if page["start"] == 0 { break texts; }
        assert_ne!(page["start"], before, "the pages never reach the start");
        before = page["start"].clone();
    }
}

async fn renewal(socket: &mut Socket) -> String {
    timeout(Duration::from_secs(20), async {
        loop {
            let kind = next(socket).await["type"].as_str().unwrap_or_default().to_owned();
            if kind.starts_with("thread.renew") { break kind; }
        }
    }).await.expect("the Thread never answered")
}

async fn finished(server: &Server, chat: &Value) {
    let record = server.root.path().join(format!("data/chats/{}.json", chat.as_str().unwrap()));
    timeout(Duration::from_secs(20), async {
        loop {
            let saved = fs::read(&record).ok().and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok()).unwrap_or_default();
            if saved["status"] == "done" && saved["title"].is_string() { break; }
            sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("the turn never ended");
}
