use crate::common;

use std::{ffi::OsString, fs, path::Path, time::Duration};

use common::{Server, close_chat, control, next, next_control};
use serde_json::{Value, json};
use tokio::{net::TcpStream, time::{sleep, timeout}};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

const OK: &str = "Reply with the single word ok.";
const SKILL: &str = "/openai-docs Reply with the single word ok. Use no tools.";
const CLAUDE_MODES: &[[&str; 2]] = &[
    ["default", "default"],
    ["acceptEdits", "accept edits"],
    ["plan", "plan"],
    ["auto", "auto"],
    ["dontAsk", "dont ask"],
    ["bypassPermissions", "bypass permissions"],
];
const CODEX_MODES: &[[&str; 2]] = &[
    ["read-only", "read only"],
    ["default", "default"],
    ["approve-for-me", "approve for me"],
    ["full-access", "full access"],
    ["plan", "plan"],
];

const MANAGEMENT: &[&str] = &[
    "mcp", "hooks", "memory", "permissions", "plugin", "plugins", "statusline", "theme", "export", "add-dir",
    "agents", "login", "logout", "config", "heapdump", "fast", "clear",
];

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[derive(Default)]
struct View {
    settings: Vec<Value>,
    capabilities: Value,
    statuses: Vec<Value>,
    items: Vec<Value>,
    requests: Vec<Value>,
    thread: Value,
}

#[tokio::test]
async fn claude_built_ins_reach_the_agent_as_control_requests_and_user_text() {
    let config = tempfile::tempdir().unwrap();
    let env = vec![("CLAUDE_CONFIG_DIR", config.path().into())];
    let directory = tempfile::tempdir().unwrap();
    let fixture = clear_fixture("claude-code", directory.path());
    let (server, mut socket, chat_id, mut view) = launch_fixture("claude-code", env, &fixture).await;
    view.follow(&mut socket, &chat_id, |view| view.setting("effort").is_some() && view.capabilities["models"][0].is_object()).await;
    assert_eq!(view.last(), json!({ "model": "opus", "effort": "xhigh", "mode": "default", "pending": [] }));
    let initialize = &recorded("claude-code")[3]["stdout"]["response"]["response"];
    let commands: Vec<Value> = initialize["commands"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|command| !MANAGEMENT.contains(&command["name"].as_str().unwrap()) && !command["name"].as_str().unwrap().starts_with("__"))
        .map(|command| {
            json!({ "name": command["name"], "description": command["description"], "hint": command["argumentHint"] })
        })
        .collect();
    let listed = initialize["models"].as_array().unwrap();
    assert_eq!(view.capabilities["commands"], json!(commands));
    assert!(view.capabilities["commands"].as_array().unwrap().iter().all(|command| {
        let name = command["name"].as_str().unwrap();
        !MANAGEMENT.contains(&name) && !name.starts_with("__")
    }));
    let models = view.capabilities["models"].as_array().unwrap();
    assert_eq!(models.len(), listed.len());
    assert_eq!(models[0], json!({ "value": "default", "label": "Default (Opus 5.5)" }));
    assert_eq!(models[1], json!({ "value": "opus", "label": "Opus 5.5", "detail": "latest" }));
    assert_eq!(models[2], json!({ "value": "fable", "label": "Fable 5.1", "detail": "latest" }));
    assert_eq!(models[7], json!({ "value": "claude-opus-5", "label": "Opus 5" }));
    assert_eq!(view.capabilities["efforts"], json!(["low", "medium", "high", "xhigh", "max"]));
    assert_eq!(view.capabilities["modes"], modes(CLAUDE_MODES));

    for (command, value) in [("model", "sonnet"), ("effort", "low"), ("mode", "plan")] {
        let seen = view.settings.len();
        run(&mut socket, &chat_id, json!({ "command": command, "value": value })).await;
        let settled = |view: &View| view.settings.len() > seen && view.last()["pending"] == json!([]);
        view.follow(&mut socket, &chat_id, settled).await;
        assert_eq!(view.settings[seen][command], value);
        assert_eq!(view.settings[seen]["pending"], json!([command]), "{command} is pending until Claude answers");
    }
    assert_eq!(view.last(), json!({ "model": "sonnet", "effort": "low", "mode": "plan", "pending": [] }));

    view.turn(&mut socket, &chat_id, json!({ "type": "chat.send", "chatId": chat_id, "text": OK })).await;
    assert_eq!(
        view.items,
        [
            json!({ "kind": "user", "text": OK, "images": 0 }),
            json!({ "kind": "text", "text": "ok", "streaming": false, "phase": "final" })
        ]
    );
    assert_eq!(record(&server, &chat_id)["todos"], json!([{ "text": "Old session task", "status": "pending" }]));
    assert!(record(&server, &chat_id)["context"].is_object());
    assert!(record(&server, &chat_id)["tokens"].is_object());
    let first = record(&server, &chat_id)["agentSession"].clone();
    assert_eq!(first, "3aaa0747-0136-4d46-af51-0ec0de032562");
    view.turn(&mut socket, &chat_id, json!({ "type": "chat.run", "chatId": chat_id, "command": "compact" })).await;
    timeout(Duration::from_secs(10), async {
        while record(&server, &chat_id)["context"]["used"] != 4436 { sleep(Duration::from_millis(20)).await; }
    }).await.expect("the context meter shows Claude's post-compact usage");
    view.turn(&mut socket, &chat_id, json!({ "type": "chat.send", "chatId": chat_id, "text": "/clear" })).await;
    assert_eq!(view.items, Vec::<Value>::new(), "a conversation reset leaves an empty transcript");
    assert_eq!(record(&server, &chat_id)["agentSession"], "6fc0d30d-f1f5-4ff0-93f6-de0071507543");
    assert_eq!(record(&server, &chat_id)["context"], Value::Null);
    assert_eq!(record(&server, &chat_id)["tokens"], Value::Null);
    assert_eq!(record(&server, &chat_id)["todos"], json!([]));

    let received: Vec<Value> = fs::read_to_string(config.path().join("fake-received.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .map(|message| match message["type"].as_str() {
            Some("control_request") => message["request"].clone(),
            _ => message["message"]["content"].clone(),
        })
        .collect();
    assert_eq!(
        received,
        [
            json!({ "subtype": "initialize" }),
            json!({ "subtype": "get_settings" }),
            json!({ "subtype": "set_model", "model": "sonnet" }),
            json!({ "subtype": "get_settings" }),
            json!({ "subtype": "apply_flag_settings", "settings": { "effortLevel": "low" } }),
            json!({ "subtype": "set_permission_mode", "mode": "plan" }),
            json!(OK),
            json!("/compact"),
            json!({ "subtype": "get_context_usage", "detail": "summary" }),
            json!("/clear"),
        ]
    );
    close_chat(&mut socket, server.root.path(), &chat_id).await;
}

#[tokio::test]
async fn claude_side_questions_carry_their_thread_beside_main_and_across_a_restart() {
    let fixture = format!("{}/tests/fixtures/chats/claude-code/side-question.synthetic.jsonl", env!("CARGO_MANIFEST_DIR"));
    let config = format!(r#"
[[rig]]
name = "agent"
agent = "claude-code"
env = {{ STAMPEDE_FAKE_FIXTURE = "{}" }}

[[rig]]
name = "snapshot"
agent = "claude-code"
model = "haiku"
effort = "low"
env = {{ STAMPEDE_FAKE_FIXTURE = "side-question-copy" }}
"#, fixture.replace('\\', "/"));
    let directory = tempfile::tempdir().unwrap();
    let launched = directory.path().join("launched.jsonl");
    let (mut server, mut socket, chat_id, mut view) = launch_config(&config, vec![("STAMPEDE_FAKE_ARGS", launched.clone().into())]).await;
    view.turn(&mut socket, &chat_id, json!({ "type": "chat.send", "chatId": chat_id, "text": "Keep this" })).await;
    view.follow(&mut socket, &chat_id, |view| view.capabilities["sideQuestions"] == true).await;
    let (items, statuses) = (view.items.clone(), view.statuses.len());

    control(&mut socket, json!({ "type": "chat.sideQuestion", "chatId": chat_id, "question": "What was kept?" })).await;
    view.follow(&mut socket, &chat_id, |view| view.thread[0]["state"] == "answered").await;
    let answered = json!({ "question": "What was kept?", "state": "answered", "answer": "First answer", "copy": false });
    control(&mut socket, json!({ "type": "chat.sideQuestion", "chatId": chat_id, "question": "Why?" })).await;
    view.follow(&mut socket, &chat_id, |view| view.thread[1]["state"] == "asking").await;
    let log = server.root.path().join("home/.claude/fake-received.jsonl");
    let asked = timeout(Duration::from_secs(10), async {
        loop {
            let log = fs::read_to_string(&log).unwrap_or_default();
            let asked: Vec<Value> = log.lines().map(|line| serde_json::from_str::<Value>(line).unwrap()["request"].clone())
                .filter(|request| request["subtype"] == "side_question").collect();
            if asked.len() == 2 { break asked; }
            sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("the fake never heard both Side questions");
    assert_eq!(asked[0], json!({ "subtype": "side_question", "question": "What was kept?", "history": [] }));
    assert_eq!(asked[1], json!({ "subtype": "side_question", "question": "Why?", "history": [{ "question": "What was kept?", "response": "First answer" }] }));
    assert_eq!(view.items, items, "Side questions stay out of the transcript");
    assert_eq!(view.statuses.len(), statuses, "Side questions leave the Chat's status alone");

    control(&mut socket, json!({ "type": "chat.attach", "chatId": chat_id })).await;
    let asking = json!({ "question": "Why?", "state": "asking", "copy": false });
    assert_eq!(next_control(&mut socket, "chat.sideQuestions").await["thread"], json!([answered, asking]));

    server.restart().await;
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
    next_control(&mut socket, "hello").await;
    control(&mut socket, json!({ "type": "chat.attach", "chatId": chat_id })).await;
    let failed = json!({ "question": "Why?", "state": "failed", "error": "Stampede restarted before the answer arrived", "copy": false });
    assert_eq!(next_control(&mut socket, "chat.sideQuestions").await["thread"], json!([answered, failed]));
    let source = record(&server, &chat_id);
    close_chat(&mut socket, server.root.path(), &chat_id).await;

    let key = json!({ "agent": "claude-code", "store": source["sessionStore"], "sessionId": source["agentSession"] });
    control(&mut socket, json!({ "type": "sessions.list", "projectId": source["owner"]["project"] })).await;
    timeout(Duration::from_secs(20), async {
        loop {
            let listed = next_control(&mut socket, "sessions.listed").await;
            if listed["sessions"].as_array().unwrap().iter().any(|session| session["key"] == key) { break; }
        }
    }).await.expect("the Session was never listed");
    control(&mut socket, json!({ "type": "chat.open", "projectId": source["owner"]["project"], "key": key })).await;
    let dormant = timeout(Duration::from_secs(20), next_control(&mut socket, "chat.created")).await.expect("the Dormant Chat never opened")["chat"].clone();
    assert_eq!(dormant["dormant"], true);
    let id = dormant["id"].as_str().unwrap();
    let mut view = View::default();
    control(&mut socket, json!({ "type": "chat.attach", "chatId": id })).await;
    view.follow(&mut socket, id, |view| view.capabilities["sideQuestions"] == true && view.items.len() >= 2).await;
    control(&mut socket, json!({ "type": "chat.rig", "chatId": id, "rig": "snapshot" })).await;
    view.follow(&mut socket, id, |view| view.setting("model") == Some("haiku")).await;
    let (items, statuses) = (view.items.clone(), view.statuses.len());
    let before = fs::read_to_string(&launched).unwrap().lines().count();
    control(&mut socket, json!({ "type": "chat.sideQuestion", "chatId": id, "question": "What was kept?" })).await;
    view.follow(&mut socket, id, |view| view.thread[0]["state"] == "answered").await;
    assert_eq!(view.thread, json!([{ "question": "What was kept?", "state": "answered", "answer": "Snapshot answer", "copy": true }]));
    let saved = record(&server, id);
    assert_eq!((&saved["dormant"], &saved["status"]), (&json!(true), &dormant["status"]));
    assert_eq!(view.items, items);
    assert_eq!(view.statuses.len(), statuses);
    let launches: Vec<Vec<String>> = fs::read_to_string(&launched).unwrap().lines().skip(before).map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(launches.len(), 1, "{launches:?}");
    assert!(launches[0].contains(&"--no-session-persistence".to_owned()));
    assert!(!launches[0].contains(&"--resume".to_owned()));
    assert!(launches[0].windows(2).any(|pair| pair == ["--model", "haiku"]));
    assert!(launches[0].windows(2).any(|pair| pair == ["--effort", "low"]));
    let received = fs::read_to_string(log).unwrap();
    let last = received.lines().map(|line| serde_json::from_str::<Value>(line).unwrap()).filter(|message| message["type"] == "user").last().unwrap();
    let prompt = last["message"]["content"].as_str().unwrap();
    assert!(prompt.starts_with("This is a side question") && prompt.contains("Keep this") && prompt.contains("Kept reply") && prompt.ends_with("Side question: What was kept?"), "{prompt}");
    close_chat(&mut socket, server.root.path(), id).await;
}

#[tokio::test]
async fn claude_speed_and_ultracode_reach_the_agent_as_flag_settings() {
    let config = tempfile::tempdir().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let fixture = write_fixture(directory.path(), &[]);
    let env = vec![("CLAUDE_CONFIG_DIR", config.path().into())];
    let (server, mut socket, chat_id, mut view) = launch_fixture("claude-code", env, &fixture).await;
    view.follow(&mut socket, &chat_id, |view| view.setting("effort").is_some() && view.capabilities["ultracode"] == true).await;
    assert_eq!(view.capabilities["speeds"], json!([
        { "value": "standard", "label": "standard" },
        { "value": "fast", "label": "fast", "detail": "Costs more; plans use usage credits" },
    ]));

    for (command, value) in [("speed", "fast"), ("ultracode", "on"), ("effort", "low")] {
        run(&mut socket, &chat_id, json!({ "command": command, "value": value })).await;
        view.follow(&mut socket, &chat_id, |view| view.setting(command) == Some(value) && view.last()["pending"] == json!([])).await;
    }
    assert_eq!(view.last(), json!({ "model": "opus", "effort": "low", "speed": "fast", "ultracode": "on", "mode": "default", "pending": [] }));

    run(&mut socket, &chat_id, json!({ "command": "model", "value": "sonnet" })).await;
    view.follow(&mut socket, &chat_id, |view| view.setting("model") == Some("sonnet") && view.last()["pending"] == json!([])).await;
    assert_eq!(view.capabilities["speeds"], json!([]));
    assert_eq!(view.setting("speed"), None, "a model without Fast stops asking for it");

    let expected = [
        json!({ "subtype": "initialize" }),
        json!({ "subtype": "get_settings" }),
        json!({ "subtype": "apply_flag_settings", "settings": { "fastMode": true } }),
        json!({ "subtype": "apply_flag_settings", "settings": { "ultracode": true } }),
        json!({ "subtype": "apply_flag_settings", "settings": { "effortLevel": "low", "ultracode": true } }),
        json!({ "subtype": "apply_flag_settings", "settings": { "fastMode": false } }),
        json!({ "subtype": "set_model", "model": "sonnet" }),
        json!({ "subtype": "get_settings" }),
    ];
    let requests = timeout(Duration::from_secs(5), async {
        loop {
            let log = fs::read_to_string(config.path().join("fake-received.jsonl")).unwrap();
            let requests: Vec<Value> = log.lines().map(|line| serde_json::from_str::<Value>(line).unwrap()["request"].clone()).collect();
            if requests.len() >= expected.len() { break requests; }
            sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap_or_else(|_| {
        let log = fs::read_to_string(config.path().join("fake-received.jsonl")).unwrap();
        log.lines().map(|line| serde_json::from_str::<Value>(line).unwrap()["request"].clone()).collect()
    });
    assert_eq!(requests, expected);
    close_chat(&mut socket, server.root.path(), &chat_id).await;
}

#[tokio::test]
async fn a_finished_workflow_wakes_claude_for_a_turn_nobody_sent() {
    let config = tempfile::tempdir().unwrap();
    let env = vec![("CLAUDE_CONFIG_DIR", config.path().into())];
    let (server, mut socket, chat_id, mut view) = launch_fixture("claude-code", env, "workflow").await;
    view.follow(&mut socket, &chat_id, |view| view.setting("model").is_some()).await;

    control(&mut socket, json!({ "type": "chat.send", "chatId": chat_id, "text": "Run the workflow" })).await;
    view.follow(&mut socket, &chat_id, |view| !view.requests.is_empty()).await;
    assert!(view.requests[0]["title"].as_str().unwrap().starts_with("Claude wants to run a workflow: Two agents"));
    assert!(view.requests[0]["detail"].as_str().unwrap().contains("await parallel(["), "the approval shows the script itself");
    let answer = json!({ "type": "chat.answer", "chatId": chat_id, "requestId": view.requests[0]["id"], "answer": { "allow": true } });
    control(&mut socket, answer).await;

    let answered = |view: &View| view.items.last().is_some_and(|item| item["text"].as_str().is_some_and(|text| text.contains("**alpha** and **beta**") && item["streaming"] == false));
    view.follow(&mut socket, &chat_id, |view| answered(view) && view.statuses.last().is_some_and(|status| status == "done")).await;
    assert!(view.statuses.ends_with(&[json!("working"), json!("done"), json!("working"), json!("done")]), "{:?}", view.statuses);
    let workflow = view.items.iter().find(|item| item["kind"] == "subagent").unwrap();
    assert_eq!(workflow["name"], "alpha-beta-pair");
    assert_eq!(workflow["task"], "Two agents, no tools: one replies alpha, the other replies beta");
    assert_eq!(workflow["status"], "done");
    assert_eq!(workflow["outcome"], "completed");
    assert_eq!(workflow["totals"]["tokens"], 45313);
    close_chat(&mut socket, server.root.path(), &chat_id).await;
}

#[tokio::test]
async fn a_codex_speed_rides_the_next_turn() {
    let (server, mut socket, chat_id, mut view) = launch_fixture("codex", Vec::new(), "simple-turn").await;
    view.follow(&mut socket, &chat_id, |view| view.capabilities["speeds"][1]["value"] == "priority").await;
    assert_eq!(view.capabilities["speeds"][0], json!({ "value": "default", "label": "standard" }));
    assert_eq!(view.capabilities["speeds"][1]["label"], "fast");
    assert_eq!(view.capabilities["ultracode"], false);

    run(&mut socket, &chat_id, json!({ "command": "speed", "value": "priority" })).await;
    view.follow(&mut socket, &chat_id, |view| view.setting("speed") == Some("priority")).await;
    assert_eq!(view.last()["pending"], json!(["speed"]));
    view.turn(&mut socket, &chat_id, json!({ "type": "chat.send", "chatId": chat_id, "text": OK })).await;
    assert_eq!(view.last()["pending"], json!([]));

    let log = received(&server);
    let turn = log.iter().find(|message| message["method"] == "turn/start").unwrap();
    assert_eq!(turn["params"]["serviceTier"], "priority");
    close_chat(&mut socket, server.root.path(), &chat_id).await;
}

#[tokio::test]
async fn codex_built_ins_ride_the_next_turn_or_reach_the_daemon_as_requests() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = clear_fixture("codex", directory.path());
    let (server, mut socket, chat_id, mut view) = launch_fixture("codex", Vec::new(), &fixture).await;
    let declared = |view: &View| {
        view.setting("model").is_some()
            && view.capabilities["models"][0].is_object()
            && view.capabilities["commands"][0].is_object()
    };
    view.follow(&mut socket, &chat_id, declared).await;
    assert_eq!(view.last(), json!({ "model": "gpt-6.1-sol", "effort": "high", "mode": "read-only", "pending": [] }));
    let fixture = recorded("codex");
    let listed = |id| {
        let answer = fixture.iter().find(|entry| entry["stdout"]["id"] == id && entry["stdout"]["result"].is_object());
        &answer.unwrap()["stdout"]["result"]["data"]
    };
    let models: Vec<Value> = listed(2).as_array().unwrap().iter().map(|model| {
        let value = model["model"].as_str().unwrap();
        let label = model["displayName"].as_str().unwrap_or(value);
        json!({ "value": value, "label": label })
    }).collect();
    let skills: Vec<&Value> = listed(3)[0]["skills"].as_array().unwrap().iter().map(|skill| &skill["name"]).collect();
    assert_eq!(view.capabilities["models"], json!(models));
    let commands = view.capabilities["commands"].as_array().unwrap();
    let commands: Vec<&Value> = commands.iter().map(|command| &command["name"]).collect();
    assert_eq!(commands, skills);
    assert_eq!(view.capabilities["efforts"], json!(["low", "medium", "high", "xhigh", "max", "ultra"]));
    assert_eq!(view.capabilities["modes"], modes(CODEX_MODES));

    for (command, value) in [("model", "gpt-6-luna"), ("effort", "low"), ("mode", "plan")] {
        let seen = view.settings.len();
        run(&mut socket, &chat_id, json!({ "command": command, "value": value })).await;
        view.follow(&mut socket, &chat_id, |view| view.settings.len() > seen).await;
    }
    assert_eq!(
        view.last(),
        json!({ "model": "gpt-6-luna", "effort": "low", "mode": "plan", "pending": ["model", "effort", "mode"] })
    );
    assert_eq!(view.capabilities["efforts"], json!(["low", "medium", "high", "xhigh", "max"]));
    assert_eq!(methods(&server), ["initialize", "initialized", "config/read", "thread/start", "model/list", "skills/list"]);

    view.turn(&mut socket, &chat_id, json!({ "type": "chat.send", "chatId": chat_id, "text": OK })).await;
    assert_eq!(view.last()["pending"], json!([]), "the overrides went out with the turn");
    run(&mut socket, &chat_id, json!({ "command": "mode", "value": "default" })).await;
    view.follow(&mut socket, &chat_id, |view| view.last()["mode"] == "default").await;
    assert_eq!(view.last()["pending"], json!(["mode"]));
    view.turn(&mut socket, &chat_id, json!({ "type": "chat.send", "chatId": chat_id, "text": SKILL })).await;
    assert_eq!(view.items[2], json!({ "kind": "user", "text": SKILL, "images": 0 }));
    assert_eq!(record(&server, &chat_id)["todos"], json!([{ "text": "Old session task", "status": "pending" }]));
    assert!(record(&server, &chat_id)["context"].is_object());
    assert!(record(&server, &chat_id)["tokens"].is_object());
    view.turn(&mut socket, &chat_id, json!({ "type": "chat.run", "chatId": chat_id, "command": "compact" })).await;
    let cache = json!({ "expires": 1792187053113u64, "then": "probably-warm" });
    assert_eq!(record(&server, &chat_id)["context"], json!({ "used": 14094, "window": 258400, "cache": cache }), "Codex's post-compact estimate reaches the meter");
    let collaboration = |mode| {
        let settings = json!({ "model": "gpt-6-luna", "reasoning_effort": "low", "developer_instructions": null });
        json!({ "mode": mode, "settings": settings })
    };
    let first = "01a14675-2f6f-7231-8ebf-ac1b6988103c";

    let log = received(&server);
    let methods: Vec<&Value> = log.iter().map(|message| &message["method"]).collect();
    assert_eq!(
        methods,
        [
            "initialize",
            "initialized",
            "config/read",
            "thread/start",
            "model/list",
            "skills/list",
            "turn/start",
            "turn/start",
            "thread/compact/start",
        ]
    );
    let params: Vec<&Value> = log.iter().map(|message| &message["params"]).collect();
    assert_eq!(
        params[6],
        &json!({
            "threadId": first,
            "input": [{ "type": "text", "text": OK, "text_elements": [] }],
            "model": "gpt-6-luna",
            "effort": "low",
            "collaborationMode": collaboration("plan"),
        })
    );
    let path = "/home/user/.codex/skills/.system/openai-docs/SKILL.md";
    let skill = json!({ "type": "skill", "name": "openai-docs", "path": path });
    assert_eq!(
        common::without_storage(params[7]),
        json!({
            "threadId": first,
            "input": [{ "type": "text", "text": SKILL, "text_elements": [] }, skill],
            "model": "gpt-6-luna",
            "effort": "low",
            "collaborationMode": collaboration("default"),
            "approvalPolicy": "on-request",
            "approvalsReviewer": "user",
            "sandboxPolicy": { "type": "workspaceWrite" },
        })
    );
    assert_eq!(params[8], &json!({ "threadId": first }));
    close_chat(&mut socket, server.root.path(), &chat_id).await;
    let closed = received(&server).pop().unwrap();
    assert_eq!((&closed["method"], &closed["params"]), (&json!("thread/unsubscribe"), &json!({ "threadId": first })));
}

#[tokio::test]
async fn a_codex_choice_made_while_a_turn_starts_stays_pending_for_the_next_turn() {
    let directory = tempfile::tempdir().unwrap();
    let mut entries = recorded("codex")[..43].to_vec();
    entries.insert(13, json!({ "gate": "starting" }));
    entries.push(json!({ "stdin": { "method": "thread/unsubscribe", "id": 90 } }));
    entries.push(json!({ "stdout": { "id": 90, "result": {} } }));
    let fixture = write_fixture(directory.path(), &entries);
    let env = vec![("STAMPEDE_FAKE_GATES", directory.path().into())];
    let (server, mut socket, chat_id, mut view) = launch_fixture("codex", env, &fixture).await;
    view.follow(&mut socket, &chat_id, |view| view.capabilities["models"][0].is_object()).await;
    run(&mut socket, &chat_id, json!({ "command": "effort", "value": "low" })).await;
    view.follow(&mut socket, &chat_id, |view| view.last()["effort"] == "low").await;
    control(&mut socket, json!({ "type": "chat.send", "chatId": chat_id, "text": OK })).await;
    gate(directory.path(), "starting").await;
    run(&mut socket, &chat_id, json!({ "command": "effort", "value": "high" })).await;
    view.follow(&mut socket, &chat_id, |view| view.last()["effort"] == "high").await;
    fs::remove_file(directory.path().join("starting")).unwrap();
    view.follow(&mut socket, &chat_id, |view| view.statuses.last().is_some_and(|status| status == "done")).await;
    assert_eq!(view.last()["pending"], json!(["effort"]));
    view.turn(&mut socket, &chat_id, json!({ "type": "chat.send", "chatId": chat_id, "text": SKILL })).await;
    assert_eq!(view.last()["effort"], "high");
    assert_eq!(view.last()["pending"], json!([]));
    assert_eq!(received(&server)[6]["params"]["effort"], "low");
    assert_eq!(received(&server)[7]["params"]["effort"], "high");
    assert_eq!(record(&server, &chat_id)["settingChanges"], json!([
        { "after": 0, "setting": "effort", "from": "high", "to": "low" },
        { "after": 2, "setting": "effort", "from": "low", "to": "high" },
    ]));
    close_chat(&mut socket, server.root.path(), &chat_id).await;
}

#[tokio::test]
async fn an_earlier_claude_setting_failure_preserves_a_newer_choice_and_its_pending_mark() {
    let directory = tempfile::tempdir().unwrap();
    let source = recorded("claude-code");
    let mut entries = source[..6].to_vec();
    let first = source[8].clone();
    let mut second = first.clone();
    second["stdin"]["request_id"] = json!("newer");
    second["stdin"]["request"]["settings"]["effortLevel"] = json!("high");
    entries.extend([first.clone(), second]);
    entries.push(json!({ "stdout": { "type": "control_response", "response": {
        "subtype": "error", "request_id": first["stdin"]["request_id"], "error": "Rejected old choice"
    } } }));
    entries.push(json!({ "stdout": { "type": "stream_event", "event": {
        "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": "Old reply processed" }
    } } }));
    entries.push(json!({ "gate": "earlier" }));
    let mut answer = source[9].clone();
    answer["stdout"]["response"]["request_id"] = json!("newer");
    entries.push(answer);
    let fixture = write_fixture(directory.path(), &entries);
    let env = vec![("STAMPEDE_FAKE_GATES", directory.path().into())];
    let (server, mut socket, chat_id, mut view) = launch_fixture("claude-code", env, &fixture).await;
    view.follow(&mut socket, &chat_id, |view| view.setting("effort").is_some()).await;
    for value in ["low", "high"] {
        run(&mut socket, &chat_id, json!({ "command": "effort", "value": value })).await;
        view.follow(&mut socket, &chat_id, |view| view.last()["effort"] == value).await;
    }
    gate(directory.path(), "earlier").await;
    view.follow(&mut socket, &chat_id, |view| !view.items.is_empty()).await;
    assert_eq!(view.last()["effort"], "high");
    assert_eq!(view.last()["pending"], json!(["effort"]));
    fs::remove_file(directory.path().join("earlier")).unwrap();
    view.follow(&mut socket, &chat_id, |view| view.last()["pending"] == json!([])).await;
    assert_eq!(view.last()["effort"], "high");
    close_chat(&mut socket, server.root.path(), &chat_id).await;
}

fn write_fixture(directory: &Path, entries: &[Value]) -> String {
    let path = directory.join("commands.jsonl");
    fs::write(&path, entries.iter().map(Value::to_string).collect::<Vec<_>>().join("\n")).unwrap();
    path.to_str().unwrap().to_owned()
}

async fn gate(directory: &Path, name: &str) {
    timeout(Duration::from_secs(10), async {
        while !directory.join(name).exists() {
            sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("the fake never reached its gate");
}

fn clear_fixture(agent: &str, directory: &Path) -> String {
    let mut entries = recorded(agent);
    let marker = if agent == "claude-code" {
        json!({ "stdout": { "type": "assistant", "message": { "content": [{
            "type": "tool_use", "id": "old-todos", "name": "TodoWrite", "input": { "todos": [
                { "content": "Old session task", "status": "pending", "activeForm": "Old session task" }
            ] }
        }] }, "parent_tool_use_id": null } })
    } else {
        json!({ "stdout": { "method": "turn/plan/updated", "params": {
            "threadId": "01a14675-2f6f-7231-8ebf-ac1b6988103c",
            "plan": [{ "step": "Old session task", "status": "pending" }]
        } } })
    };
    let index = entries.iter().position(|entry| {
        entry["stdout"]["type"] == "result" || entry["stdout"]["method"] == "turn/completed"
    }).unwrap();
    entries.insert(index, marker);
    write_fixture(directory, &entries)
}

async fn launch_fixture(agent: &str, env: Vec<(&'static str, OsString)>, fixture: &str) -> (Server, Socket, String, View) {
    let fixture = fixture.replace('\\', "/");
    let config = format!(
        r#"
[[rig]]
name = "agent"
agent = "{agent}"
command = "{agent}"
env = {{ STAMPEDE_FAKE_FIXTURE = "{fixture}" }}
"#
    );
    launch_config(&config, env).await
}

/// Starts a Server with `config` and attaches to a new Chat on its Rig named "agent".
async fn launch_config(config: &str, env: Vec<(&'static str, OsString)>) -> (Server, Socket, String, View) {
    let server = Server::with_env("chat-commands", config, env).await;
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
    next_control(&mut socket, "hello").await;
    control(&mut socket, json!({ "type": "project.open", "path": "~" })).await;
    let project_id = next_control(&mut socket, "project.opened").await["projectId"].clone();
    control(&mut socket, json!({ "type": "chat.create", "projectId": project_id, "rig": "agent" })).await;
    let mut view = View::default();
    let created = timeout(Duration::from_secs(10), async {
        loop {
            let message = next(&mut socket).await;
            if message["type"] == "chat.created" {
                break message;
            }
            view.absorb(&message);
        }
    });
    let chat_id = created.await.expect("the chat was never created")["chat"]["id"].as_str().unwrap().to_owned();
    control(&mut socket, json!({ "type": "chat.attach", "chatId": chat_id })).await;
    (server, socket, chat_id, view)
}

async fn run(socket: &mut Socket, chat_id: &str, builtin: Value) {
    let mut message = json!({ "type": "chat.run", "chatId": chat_id });
    message.as_object_mut().unwrap().extend(builtin.as_object().unwrap().clone());
    control(socket, message).await;
}

impl View {
    fn last(&self) -> Value {
        self.settings.last().cloned().unwrap_or_default()
    }

    fn setting(&self, name: &str) -> Option<&str> {
        self.settings.last()?[name].as_str()
    }

    async fn turn(&mut self, socket: &mut Socket, chat_id: &str, message: Value) {
        let seen = self.statuses.len();
        control(socket, message).await;
        self.follow(socket, chat_id, |view| view.statuses[seen..] == ["working", "done"]).await;
    }

    async fn follow(&mut self, socket: &mut Socket, chat_id: &str, until: impl Fn(&Self) -> bool) {
        timeout(Duration::from_secs(20), async {
            while !until(self) {
                let message = next(socket).await;
                if message["chatId"] == chat_id {
                    self.absorb(&message);
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("timed out with {:?} {:?} {:?}", self.statuses, self.settings.last(), self.items));
    }

    fn absorb(&mut self, message: &Value) {
        match message["type"].as_str().unwrap() {
            "chat.settings" => {
                let mut settings = message["settings"].clone();
                settings.as_object_mut().unwrap().entry("pending").or_insert(json!([]));
                self.settings.push(settings);
            }
            "chat.capabilities" => self.capabilities = message["capabilities"].clone(),
            "chat.status" => self.statuses.push(message["status"].clone()),
            "chat.request" => self.requests.push(message["request"].clone()),
            "chat.sideQuestions" => self.thread = message["thread"].clone(),
            "chat.items" => self.items = message["items"].as_array().unwrap().clone(),
            "chat.item" => {
                let index = message["index"].as_u64().unwrap() as usize;
                match self.items.get_mut(index) {
                    Some(item) => *item = message["item"].clone(),
                    None => self.items.push(message["item"].clone()),
                }
            }
            _ => {}
        }
    }
}

fn modes(modes: &[[&str; 2]]) -> Value {
    modes.iter().map(|[value, label]| json!({ "value": value, "label": label })).collect()
}

fn recorded(agent: &str) -> Vec<Value> {
    let fixture = format!("tests/fixtures/chats/{agent}/commands.recorded.jsonl");
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(fixture);
    fs::read_to_string(path).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

fn record(server: &Server, chat_id: &str) -> Value {
    serde_json::from_slice(&fs::read(server.root.path().join(format!("data/chats/{chat_id}.json"))).unwrap()).unwrap()
}

fn received(server: &Server) -> Vec<Value> {
    let log = fs::read_to_string(server.root.path().join("home/.codex/fake-daemon/received.jsonl")).unwrap();
    log.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

fn methods(server: &Server) -> Vec<Value> {
    received(server).into_iter().map(|message| message["method"].clone()).collect()
}

async fn restart_chat(server: &mut Server, chat_id: &str) -> (Socket, Value) {
    server.restart().await;
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
    next_control(&mut socket, "hello").await;
    control(&mut socket, json!({ "type": "chat.attach", "chatId": chat_id })).await;
    let items = next_control(&mut socket, "chat.items").await["items"].clone();
    (socket, items)
}

#[tokio::test]
async fn claude_rewind_removes_the_selected_prompt_and_retains_its_parent_chain_entry_after_restart() {
    let fixture = format!("{}/tests/fixtures/chats/claude-code/rewind-middle.synthetic.jsonl", env!("CARGO_MANIFEST_DIR"));
    let (mut server, mut socket, chat_id, mut view) = launch_fixture("claude-code", Vec::new(), &fixture).await;
    view.turn(&mut socket, &chat_id, json!({ "type": "chat.send", "chatId": chat_id, "text": "Keep this" })).await;
    view.turn(&mut socket, &chat_id, json!({ "type": "chat.send", "chatId": chat_id, "text": "Discard this" })).await;
    run(&mut socket, &chat_id, json!({ "command": "rewind", "value": 2 })).await;
    view.follow(&mut socket, &chat_id, |view| view.items.last().is_some_and(|item| item["notice"] == "rewound")).await;
    assert_eq!(view.items.len(), 3);
    assert_eq!(view.items[0]["text"], "Keep this");
    assert_eq!(view.items[1]["text"], "Kept reply");
    assert_eq!(record(&server, &chat_id)["resumeAt"], "kept-tail");
    assert_eq!(fs::read_to_string(server.root.path().join("home/rewind.txt")).unwrap(), "after");
    assert!(common::leftovers(server.root.path()).iter().any(|process| process.contains("--resume-session-at kept-tail")));

    let (mut socket, items) = restart_chat(&mut server, &chat_id).await;
    assert_eq!(items.as_array().unwrap().len(), 2);
    assert_eq!(items[0]["text"], "Keep this");
    assert_eq!(items[1]["text"], "Kept reply");
    close_chat(&mut socket, server.root.path(), &chat_id).await;
}

#[tokio::test]
async fn claude_fork_resumes_a_copy_before_the_message_and_adopts_its_own_session_once_it_sends() {
    let fixture = |name: &str| format!("{}/tests/fixtures/chats/claude-code/{name}.synthetic.jsonl", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
    let config = format!(
        r#"
[[rig]]
name = "agent"
agent = "claude-code"
env = {{ STAMPEDE_FAKE_FIXTURE = "{}" }}

[[rig]]
name = "other"
agent = "claude-code"
model = "opus"
env = {{ STAMPEDE_FAKE_FIXTURE = "{}" }}

[[rig]]
name = "codex"
agent = "codex"
"#,
        fixture("fork"),
        fixture("fork-latest")
    );
    let (server, mut socket, source, mut view) = launch_config(&config, Vec::new()).await;
    view.turn(&mut socket, &source, json!({ "type": "chat.send", "chatId": source, "text": "Keep this" })).await;
    view.turn(&mut socket, &source, json!({ "type": "chat.send", "chatId": source, "text": "Fork here" })).await;
    control(&mut socket, json!({ "type": "chat.fork", "chatId": source, "index": 2 })).await;
    let fork = next_control(&mut socket, "chat.created").await["chat"].clone();
    assert_eq!((&fork["forkedFrom"], &fork["draft"], &fork["resumeAt"]), (&json!(source), &json!("Fork here"), &json!("kept-reply")));
    let id = fork["id"].as_str().unwrap().to_owned();
    let mut forked = View::default();
    control(&mut socket, json!({ "type": "chat.attach", "chatId": id })).await;
    forked.follow(&mut socket, &id, |view| view.items.len() == 2).await;
    assert_eq!((&forked.items[0]["text"], &forked.items[1]["text"]), (&json!("Keep this"), &json!("Kept reply")));

    forked.turn(&mut socket, &id, json!({ "type": "chat.send", "chatId": id, "text": "Fork instead" })).await;
    let saved = record(&server, &id);
    assert_eq!(saved["agentSession"], "forked-session");
    assert!(saved.get("forking").is_none() && saved.get("resumeAt").is_none(), "{saved}");
    assert_eq!(record(&server, &source)["agentSession"], "source-session");
    control(&mut socket, json!({ "type": "chat.close", "chatId": id })).await;

    control(&mut socket, json!({ "type": "chat.fork", "chatId": source, "rig": "codex" })).await;
    assert_eq!(next_control(&mut socket, "chat.fork.error").await["chatId"], json!(source));
    control(&mut socket, json!({ "type": "chat.fork", "chatId": source, "rig": "other", "draft": "Next" })).await;
    let latest = next_control(&mut socket, "chat.created").await["chat"].clone();
    assert_eq!((&latest["rig"], &latest["draft"], &latest["settings"]["model"]), (&json!("other"), &json!("Next"), &json!("opus")));
    assert_eq!(latest["resumeAt"], "source-reply", "{latest}");
    let id = latest["id"].as_str().unwrap().to_owned();
    let mut copied = View::default();
    control(&mut socket, json!({ "type": "chat.attach", "chatId": id })).await;
    copied.follow(&mut socket, &id, |view| view.items.len() == 4).await;
    let texts: Vec<_> = copied.items.iter().map(|item| item["text"].clone()).collect();
    assert_eq!(texts, ["Keep this", "Kept reply", "Fork here", "Source reply"]);
    control(&mut socket, json!({ "type": "chat.close", "chatId": id })).await;
    close_chat(&mut socket, server.root.path(), &source).await;
}

#[tokio::test]
async fn rewind_cuts_the_conversation_without_using_agent_file_checkpoints() {
    for agent in ["claude-code", "codex"] {
        let fixture = format!("{}/tests/fixtures/chats/{agent}/rewind.synthetic.jsonl", env!("CARGO_MANIFEST_DIR"));
        let (mut server, mut socket, chat_id, mut view) = launch_fixture(agent, Vec::new(), &fixture).await;
        view.follow(&mut socket, &chat_id, |view| view.capabilities["rewinds"] == true).await;
        let file = server.root.path().join("home/rewind.txt");
        fs::write(&file, "before").unwrap();
        view.turn(&mut socket, &chat_id, json!({ "type": "chat.send", "chatId": chat_id, "text": "Change the file" })).await;
        if agent == "codex" { fs::write(&file, "after").unwrap(); }
        assert_eq!(fs::read_to_string(&file).unwrap(), "after");
        run(&mut socket, &chat_id, json!({ "command": "rewind", "value": 0 })).await;
        view.follow(&mut socket, &chat_id, |view| view.items.last().is_some_and(|item| item["notice"] == "rewound")).await;
        assert_eq!(view.items.len(), 1);
        assert_eq!(view.items[0]["kind"], "notice");
        assert_eq!(fs::read_to_string(&file).unwrap(), "after");
        assert!(view.items[0]["text"].as_str().unwrap().contains("Files are unchanged"));
        if agent == "claude-code" {
            let path = server.root.path().join("home/.claude/fake-received.jsonl");
            let log: Vec<Value> = fs::read_to_string(path).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
            assert!(!log.iter().any(|message| message["request"]["subtype"] == "rewind_files"));
            let processes = common::leftovers(server.root.path());
            assert!(!processes.iter().any(|process| process.contains("--resume")));
            let items;
            (socket, items) = restart_chat(&mut server, &chat_id).await;
            assert!(items.as_array().unwrap().is_empty(), "{items}");
        } else {
            let reverted = received(&server).into_iter().find(|message| message["method"] == "thread/revert").unwrap();
            assert_eq!(reverted["params"]["threadId"], "01a14644-9d4c-76e3-85ad-597b2ce8db9f");
            assert!(reverted["params"]["beforeTurnId"].is_string());
        }
        close_chat(&mut socket, server.root.path(), &chat_id).await;
    }
}
