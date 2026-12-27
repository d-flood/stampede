use crate::common;

use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use common::{Server, close_chat, control, leftovers, next, next_control};
use serde_json::{Value, json};
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

const COLOR: &str = "9afa077a-3173-4e49-9197-7ed54344b24e";
const GRILL: &str = "4c1f0d2e-5b7a-4e8c-9a3d-2f6b8e1c7a90";
const MODEL: &str = "7e2a9b14-3c5d-4f61-8a07-b9d4c3e2f158";
const THREAD: &str = "01a1466b-fe86-7280-931d-fb5403fa449b";
const EXEC: &str = "01a1466c-11c9-7151-ac0b-539796acb463";

const RIGS: &str = r#"
[[rig]]
name = "codex"
agent = "codex"
command = "codex"
env = { STAMPEDE_FAKE_FIXTURE = "resume", STAMPEDE_FAKE_THREADS = "threads" }

[[rig]]
name = "claude"
agent = "claude-code"
command = "claude"
env = { STAMPEDE_FAKE_FIXTURE = "resume" }

[[rig]]
name = "other claude"
agent = "claude-code"
command = "claude"
env = { STAMPEDE_FAKE_FIXTURE = "simple-turn" }
"#;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[tokio::test]
async fn past_claude_questions_are_recovered_without_duplicating_saved_answers() {
    let (mut server, mut socket, project_id) = start(RIGS, Vec::new()).await;
    let questions = json!([
        { "header": "Color", "question": "Choose a color", "options": [{ "label": "Red", "description": "Warm", "preview": "Red   warm\nBlue  cool" }], "multiSelect": false },
        { "header": "Shapes", "question": "Choose shapes", "options": [{ "label": "Circle, round", "description": "Round" }, { "label": "Square", "description": "Four sides" }], "multiSelect": true }
    ]);
    let result = json!({ "questions": questions, "answers": { "Choose a color": "Red", "Choose shapes": "Circle, round, Square, Triangle" } });
    let entries = [
        json!({ "type": "user", "uuid": "prompt", "parentUuid": null, "message": { "role": "user", "content": "Ask me" } }),
        json!({ "type": "assistant", "uuid": "question", "parentUuid": "prompt", "message": { "role": "assistant", "content": [{ "type": "tool_use", "id": "past-question", "name": "AskUserQuestion", "input": { "questions": questions } }] } }),
        json!({ "type": "assistant", "uuid": "parallel-tool", "parentUuid": "question", "message": { "role": "assistant", "content": [{ "type": "tool_use", "id": "read", "name": "Read", "input": { "file_path": "notes.txt" } }] } }),
        json!({ "type": "user", "uuid": "answer", "parentUuid": "question", "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "past-question", "content": "Answered" }] }, "toolUseResult": result }),
        json!({ "type": "user", "uuid": "parallel-result", "parentUuid": "parallel-tool", "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "read", "content": "Notes" }] } }),
    ];
    fs::write(sessions(&server).join(format!("{COLOR}.jsonl")), entries.iter().map(Value::to_string).collect::<Vec<_>>().join("\n")).unwrap();
    let chat = open(&mut socket, &project_id, "claude-code", COLOR).await;
    let chat_id = chat["id"].as_str().unwrap();
    attach(&mut socket, chat_id).await;
    assert_eq!(turn(&mut socket, chat_id, "Now name a fruit in one word.").await, ["working", "done"]);
    let path = server.root.path().join("data/chats").join(format!("{chat_id}.json"));
    let mut saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let history = saved["answeredQuestions"].as_array().unwrap();
    assert_eq!(history.len(), 1, "old native questions must be available without answering again");
    assert_eq!(history[0]["questions"][0]["options"][0]["preview"], "Red   warm\nBlue  cool");
    assert_eq!(history[0]["answers"], json!([["Red"], ["Circle, round", "Square", "Triangle"]]));
    saved["answeredQuestions"][0].as_object_mut().unwrap().remove("source");
    fs::write(&path, saved.to_string()).unwrap();
    for _ in 0..2 {
        server.restart().await;
        let (mut restored, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
        control(&mut restored, json!({ "type": "hello", "deviceId": "recovered" })).await;
        next_control(&mut restored, "hello").await;
        attach(&mut restored, chat_id).await;
        let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["answeredQuestions"].as_array().unwrap().len(), 1);
        assert_eq!(saved["answeredQuestions"][0]["source"], "past-question");
        socket = restored;
    }
    close_chat(&mut socket, server.root.path(), chat_id).await;
}

#[tokio::test]
async fn both_agents_past_sessions_are_listed_newest_first() {
    let (server, mut socket, project_id) = start(RIGS, Vec::new()).await;
    let elsewhere = server.root.path().join("home/.claude/projects/-tmp-stampede-elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("0d9c4b7e-2f41-4a8e-9b3c-6e5d1a7f8c20.jsonl"), fs::read_to_string(sessions(&server).join(format!("{COLOR}.jsonl"))).unwrap().replace(&json_path(&server.root.path().join("home")), "/tmp/stampede-elsewhere")).unwrap();
    touch(&elsewhere.join("0d9c4b7e-2f41-4a8e-9b3c-6e5d1a7f8c20.jsonl"), 1_792_182_880);

    assert_eq!(
        projected(list(&mut socket, &project_id, |rows| rows.len() == 4).await),
        json!([
            { "agent": "claude-code", "sessionId": GRILL, "title": "/grill the past sessions menu", "updatedAt": 1_792_182_860_000u64 },
            { "agent": "codex", "sessionId": EXEC, "title": "Reply with exactly: ok", "updatedAt": 1_792_182_853_000u64 },
            { "agent": "claude-code", "sessionId": COLOR, "title": "Color naming request", "updatedAt": 1_792_182_850_000u64 },
            { "agent": "codex", "sessionId": THREAD, "title": "Say hi in three words.", "updatedAt": 1_792_182_848_000u64 },
        ])
    );
    assert!(server.root.path().join("home/.codex/fake-daemon/list-received.jsonl").is_file());
    let indexed = search(&mut socket, &project_id, "Crimson", |results| results.len() == 1).await;
    assert_eq!(indexed[0]["excerpt"]["who"], "agent");
    let home = server.root.path().join("home");
    #[cfg(target_os = "linux")]
    let mut watcher = inotify::Inotify::init().unwrap();
    #[cfg(target_os = "linux")]
    watcher.watches().add(sessions(&server).join(format!("{COLOR}.jsonl")), inotify::WatchMask::OPEN).unwrap();
    let hold = home.join(".hold-session-list");
    fs::write(&hold, "").unwrap();
    timeout(Duration::from_secs(10), async {
        while !home.join(".listing-held").exists() {
            // Retry if the current refresh already passed the hold.
            list(&mut socket, &project_id, |rows| rows.len() == 4).await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }).await.expect("no refresh reached the hold");
    let warm = timeout(Duration::from_millis(100), list(&mut socket, &project_id, |rows| rows.len() == 4)).await.expect("warm list waited on an Agent");
    assert_eq!(warm.as_array().unwrap().len(), 4);
    control(&mut socket, json!({ "type": "sessions.search", "searchId": "warm", "projectId": project_id, "query": "Crimson" })).await;
    let warm = timeout(Duration::from_millis(100), async {
        loop {
            let found = next_control(&mut socket, "sessions.found").await;
            if found["searchId"] == "warm" { break found; }
        }
    }).await.expect("warm search waited on an Agent");
    assert_eq!(warm["results"][0]["key"]["sessionId"], COLOR);
    let grill = sessions(&server).join(format!("{GRILL}.jsonl"));
    let content = fs::read_to_string(&grill).unwrap();
    fs::write(&grill, format!("{content}\n{}\n", json!({ "customTitle": "Changed session" }))).unwrap();
    let updated = list(&mut socket, &project_id, |rows| rows.iter().any(|row| row["title"] == "Changed session")).await;
    assert_eq!(updated.as_array().unwrap().len(), 4);
    #[cfg(target_os = "linux")]
    assert!(matches!(watcher.read_events(&mut [0u8; 4096]), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock), "unchanged transcript was opened");
    assert!(list(&mut socket, &json!("not-open"), |rows| rows.is_empty()).await.as_array().unwrap().is_empty());
    fs::remove_file(hold).unwrap();

    let repo = common::init(server.root.path(), "pages");
    common::git(&repo, &["commit", "-q", "--allow-empty", "-m", "Initial commit"]);
    control(&mut socket, json!({ "type": "project.open", "path": repo })).await;
    let parent = next_control(&mut socket, "project.opened").await["projectId"].clone();
    let owner = parent.as_str().unwrap();
    let mut children = Vec::new();
    let transcript = fs::read_to_string(sessions(&server).join(format!("{COLOR}.jsonl"))).unwrap();
    for (branch, ids) in [("left", ["a", "c", "e"]), ("right", ["b", "d", "f"])] {
        let response = reqwest::Client::new().post(format!("http://127.0.0.1:{}/api/projects/{owner}/worktrees", server.port))
            .header("content-type", "application/json").body(json!({ "branch": branch, "from": "HEAD" }).to_string()).send().await.unwrap().error_for_status().unwrap();
        children.push(serde_json::from_str::<Value>(&response.text().await.unwrap()).unwrap()["projectId"].clone());
        let path = stampede::paths::canonicalize(server.root.path().join("data/worktrees/_branches").join(owner).join(branch)).unwrap();
        for id in ids {
            let file = sessions(&server).join(format!("{id}.jsonl"));
            fs::write(&file, transcript.replace(&json_path(&home), &json_path(&path)).replace(COLOR, id)).unwrap();
            touch(&file, 1_792_182_853);
        }
    }
    let rows = list(&mut socket, &parent, |rows| rows.len() == 6).await;
    let hit = search(&mut socket, &children[0], "Color naming", |rows| rows.len() == 7).await;
    assert!(hit.as_array().unwrap()[..3].iter().all(|row| row["project"]["id"] == children[0]));
    assert_eq!(hit.as_array().unwrap().iter().filter(|row| row["project"]["id"] == children[1]).count(), 3);
    let hit = search(&mut socket, &parent, "Color naming", |rows| rows.len() == 7).await;
    assert!(hit.as_array().unwrap()[..6].iter().all(|row| children.contains(&row["project"]["id"])));
    let key = &rows[1]["key"];
    assert_eq!(key["sessionId"], "e");
    control(&mut socket, json!({ "type": "chat.open", "projectId": parent, "key": key })).await;
    let chat = opened(&mut socket).await;
    let archive = rusqlite::Connection::open(server.root.path().join("data/sessions/archive.sqlite")).unwrap();
    for (agent, store) in [("codex", "cloud"), ("claude-code", "z"), ("unknown", "hidden")] {
        archive.execute("INSERT INTO sessions(agent, store, session_id, directory, project, title, updated_at, revision, ended, ended_at)
            VALUES (?, ?, 'd', ?, ?, 'Archived', 1792182853000, '', 'cloud', ?)",
            rusqlite::params![agent, store, repo.to_str().unwrap(), owner, SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis() as i64]).unwrap();
    }
    let mut collected = Vec::new();
    let mut cursor = Value::Null;
    for page in 0..4 {
        let request = format!("page-{page}");
        control(&mut socket, json!({ "type": "sessions.list", "projectId": parent, "requestId": request, "limit": 2, "cursor": cursor })).await;
        let listed = loop {
            let reply = next_control(&mut socket, "sessions.listed").await;
            if reply["requestId"] == request { break reply; }
        };
        let rows = listed["sessions"].as_array().unwrap();
        assert_eq!(rows.len(), if page == 3 { 1 } else { 2 });
        collected.extend(rows.iter().map(|row| json!([row["key"]["agent"], row["key"]["sessionId"], row["ended"]])));
        cursor = listed["next"].clone();
        assert_eq!(cursor.is_null(), page == 3);
    }
    assert_eq!(json!(collected), json!([
        ["codex","d","cloud"], ["claude-code","d","cloud"], ["claude-code","f",null], ["claude-code","d",null],
        ["claude-code","c",null], ["claude-code","b",null], ["claude-code","a",null]
    ]));
    for (child, ids) in children.iter().zip([vec!["c", "a"], vec!["f", "d", "b"]]) {
        let rows = list(&mut socket, child, |_| true).await;
        assert_eq!(rows.as_array().unwrap().iter().map(|row| &row["key"]["sessionId"]).collect::<Vec<_>>(), ids);
    }
    close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await;

}

#[tokio::test]
async fn a_session_listed_in_a_worktree_opens_in_that_worktree() {
    let args = tempfile::tempdir().unwrap();
    let launched = args.path().join("launched.jsonl");
    let (server, mut socket, _) = start(RIGS, vec![("STAMPEDE_FAKE_ARGS", launched.clone().into())]).await;
    let repo = common::init(server.root.path(), "repo");
    common::git(&repo, &["commit", "-q", "--allow-empty", "-m", "Initial commit"]);
    control(&mut socket, json!({ "type": "project.open", "path": repo })).await;
    let parent = next_control(&mut socket, "project.opened").await["projectId"].as_str().unwrap().to_owned();
    let response = reqwest::Client::new().post(format!("http://127.0.0.1:{}/api/projects/{parent}/worktrees", server.port))
        .header("content-type", "application/json").body(json!({ "branch": "history", "from": "HEAD" }).to_string()).send().await.unwrap().error_for_status().unwrap();
    let worktree_id = serde_json::from_str::<Value>(&response.text().await.unwrap()).unwrap()["projectId"].clone();
    let worktree = stampede::paths::canonicalize(server.root.path().join("data/worktrees/_branches").join(&parent).join("history")).unwrap();
    let slug: String = worktree.to_str().unwrap().chars().map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' }).collect();
    let directory = sessions(&server).parent().unwrap().join(slug);
    fs::create_dir_all(&directory).unwrap();
    let session = "b811825f-bf23-4b09-820b-f7e01fdbcbae";
    let transcript = fs::read_to_string(sessions(&server).join(format!("{COLOR}.jsonl"))).unwrap()
        .replace(&json_path(&server.root.path().join("home")), &json_path(&worktree)).replace(COLOR, session);
    let file = directory.join(format!("{session}.jsonl"));
    fs::write(&file, &transcript).unwrap();
    let rows = list(&mut socket, &worktree_id, |rows| rows.len() == 1).await;
    assert_eq!(rows[0]["project"]["id"], worktree_id);
    control(&mut socket, json!({ "type": "chat.open", "projectId": worktree_id, "key": rows[0]["key"] })).await;
    let chat = opened(&mut socket).await;
    assert_eq!((&chat["owner"]["project"], &chat["cwd"], &chat["dormant"]), (&worktree_id, &json!(worktree), &json!(true)));
    close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await;
    control(&mut socket, json!({ "type": "project.close", "projectId": parent })).await;
    control(&mut socket, json!({ "type": "project.open", "path": worktree })).await;
    assert_eq!(next_control(&mut socket, "project.opened").await["projectId"], worktree_id);
    let subdir = repo.join("inside");
    fs::create_dir(&subdir).unwrap();
    fs::write(&file, transcript.replace(&json_path(&worktree), &json_path(&subdir)).replace("Color naming request", "Inside checkout")).unwrap();
    list(&mut socket, &worktree_id, |rows| rows.iter().any(|row| row["title"] == "Inside checkout")).await;
    let chat = open(&mut socket, &worktree_id, "claude-code", session).await;
    assert_eq!(chat["owner"]["project"], worktree_id);
    assert!(chat["snapshotGap"].is_null());
    let id = chat["id"].as_str().unwrap();
    control(&mut socket, json!({ "type": "chat.create", "projectId": worktree_id, "rig": "other claude" })).await;
    let started = opened(&mut socket).await;
    let fresh = started["id"].as_str().unwrap();
    turn(&mut socket, fresh, "Say hello").await;
    let saved: Value = serde_json::from_slice(&fs::read(server.root.path().join(format!("data/chats/{fresh}.json"))).unwrap()).unwrap();
    let native = saved["agentSession"].as_str().unwrap();
    fs::write(directory.join(format!("{native}.jsonl")), transcript.replace(session, native)).unwrap();
    close_chat(&mut socket, server.root.path(), fresh).await;
    common::git(&repo, &["worktree", "remove", "--force", worktree.to_str().unwrap()]);
    common::git(&repo, &["worktree", "add", "-q", worktree.to_str().unwrap(), "history"]);
    control(&mut socket, json!({ "type": "chat.send", "chatId": id, "text": "Check again" })).await;
    let blocked = timeout(Duration::from_secs(10), async {
        loop {
            let changed = next_control(&mut socket, "chats.changed").await;
            if let Some(chat) = changed["chats"].as_array().unwrap().iter().find(|chat| chat["id"] == id && chat["recovery"].is_array()) {
                break chat.clone();
            }
        }
    }).await.unwrap();
    assert_eq!(blocked["draft"], "Check again");
    control(&mut socket, json!({ "type": "chat.recover", "chatId": id, "token": parent, "fork": false })).await;
    next_control(&mut socket, "chat.continue.error").await;
    assert!(!fs::read_to_string(&launched).unwrap_or_default().contains(session));
    let choice = blocked["recovery"].as_array().unwrap().iter().find(|choice| choice["path"] == json!(repo)).unwrap();
    control(&mut socket, json!({ "type": "chat.recover", "chatId": id, "token": choice["token"], "fork": false })).await;
    let resumed = next_control(&mut socket, "chat.relocated").await["chat"].clone();
    assert_eq!((&resumed["owner"]["project"], &resumed["id"], &resumed["draft"]), (&json!(parent), &chat["id"], &blocked["draft"]));
    assert_eq!(turn(&mut socket, id, "Check again").await, ["working", "done"]);
    assert!(fs::read_to_string(&launched).unwrap().contains(session));
    close_chat(&mut socket, server.root.path(), id).await;

    let blocked = open(&mut socket, &json!(parent), "claude-code", native).await;
    assert!(blocked["recovery"].as_array().is_some_and(|options| !options.is_empty()));
    close_chat(&mut socket, server.root.path(), blocked["id"].as_str().unwrap()).await;
    common::git(&repo, &["worktree", "remove", "--force", worktree.to_str().unwrap()]);
    let legacy = "611c03f5-e643-450b-b7ea-22b75bd6b5a1";
    fs::write(directory.join(format!("{legacy}.jsonl")), transcript.replace(session, legacy)).unwrap();
    let missing = open(&mut socket, &json!(parent), "claude-code", legacy).await;
    assert!(missing["recovery"].as_array().unwrap().iter().any(|choice| choice["path"] == json!(repo)));
    control(&mut socket, json!({ "type": "chat.continue", "chatId": missing["id"], "rig": "claude", "text": "Continue" })).await;
    next_control(&mut socket, "chat.continue.error").await;
}

async fn search(socket: &mut Socket, project_id: &Value, query: &str, expected: impl Fn(&[Value]) -> bool) -> Value {
    let id = uuid::Uuid::new_v4().to_string();
    control(socket, json!({ "type": "sessions.search", "searchId": id, "projectId": project_id, "query": query })).await;
    timeout(Duration::from_secs(15), async {
        loop {
            let found = next_control(socket, "sessions.found").await;
            if found["searchId"] == id && expected(found["results"].as_array().unwrap()) { break found["results"].clone(); }
        }
    }).await.unwrap_or_else(|_| panic!("Unexpected search results for {query:?}"))
}

fn write_history(path: &Path, entries: &[Value]) {
    fs::write(path, entries.iter().map(Value::to_string).collect::<Vec<_>>().join("\n") + "\n").unwrap();
}

fn conversation(text: &str) -> Vec<Value> {
    vec![
        json!({ "type": "user", "uuid": "prompt", "parentUuid": null, "message": { "role": "user", "content": "A neutral prompt" } }),
        json!({ "type": "assistant", "uuid": "reply", "parentUuid": "prompt", "message": { "role": "assistant", "id": "reply", "content": [{"type": "text", "text": text}] } }),
    ]
}

#[tokio::test]
async fn indexed_messages_follow_replay() {
    let (server, mut socket, project_id) = start(RIGS, Vec::new()).await;
    let path = sessions(&server).join(format!("{COLOR}.jsonl"));
    let template = include_str!("../src/templates/grill.md").trim_end();
    write_history(&path, &[
        json!({ "type": "user", "uuid": "prompt", "parentUuid": null, "message": { "role": "user", "content": "A neutral prompt" } }),
        json!({ "type": "assistant", "uuid": "abandoned", "parentUuid": "prompt", "message": { "id": "abandoned", "role": "assistant", "content": [{"type": "text", "text": "discardedbranch"}] } }),
        json!({ "type": "assistant", "uuid": "tool", "parentUuid": "prompt", "message": { "id": "tool", "role": "assistant", "content": [{"type": "thinking", "thinking": "privatethought"}, {"type": "tool_use", "name": "Bash", "id": "bash", "input": {"command": "echo test"}}] } }),
        json!({ "type": "user", "uuid": "result", "parentUuid": "tool", "message": { "role": "user", "content": [{"type": "tool_result", "tool_use_id": "bash", "content": "discardedoutput"}] } }),
        json!({ "type": "system", "subtype": "local_command", "uuid": "local", "parentUuid": "result", "content": "<local-command-stdout>localcommandoutput</local-command-stdout>" }),
        json!({ "type": "user", "uuid": "template", "parentUuid": "local", "message": { "role": "user", "content": format!("{template}\n\nTypedonly") } }),
        json!({ "type": "assistant", "uuid": "reply", "parentUuid": "template", "message": { "id": "reply", "role": "assistant", "content": [{"type": "text", "text": "😀 amber quartz."}] } }),
    ]);
    let results = search(&mut socket, &project_id, r#""amber quartz""#, |results| results.len() == 1).await;
    assert_eq!(results[0]["excerpt"], json!({"who": "agent", "text": "😀 amber quartz.", "ranges": [[3, 15]]}));
    assert_eq!(results[0]["matches"], 1);
    assert_eq!(search(&mut socket, &project_id, "amber qua", |results| results.len() == 1).await[0]["key"]["sessionId"], COLOR);
    assert_eq!(search(&mut socket, &project_id, "typedonly", |results| results.len() == 1).await[0]["excerpt"]["text"], "/grill Typedonly");
    for query in ["discardedbranch", "discardedoutput", "privatethought", "localcommandoutput", "relentlessly", r#""quartz amber""#, "(!@#)"] {
        search(&mut socket, &project_id, query, |results| results.is_empty()).await;
    }
}

#[tokio::test]
async fn snapshot_reconciliation_and_archive_survive_restart() {
    let config = format!("{RIGS}\n[storage]\nmin_free_gib = 1000000\n");
    let (mut server, mut socket, project_id) = start(&config, Vec::new()).await;
    fs::write(server.root.path().join("home/.claude/settings.json"), r#"{"cleanupPeriodDays":2}"#).unwrap();
    let young = sessions(&server).join(format!("{COLOR}.jsonl"));
    let aged = sessions(&server).join(format!("{GRILL}.jsonl"));
    write_history(&young, &conversation("youngword"));
    write_history(&aged, &conversation("agedword"));
    touch(&aged, 1_500_000_000);
    list(&mut socket, &project_id, |rows| rows.len() == 4).await;
    let id = "low-space";
    control(&mut socket, json!({ "type": "sessions.search", "searchId": id, "projectId": project_id, "query": "youngword" })).await;
    let paused = next_control(&mut socket, "sessions.found").await;
    assert_eq!(paused["coverage"]["indexed"], 0);
    assert_eq!(paused["results"], json!([]));
    fs::write(server.root.path().join("config.toml"), RIGS).unwrap();
    server.restart().await;
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
    next_control(&mut socket, "hello").await;
    search(&mut socket, &project_id, "youngword", |results| results.len() == 1).await;
    search(&mut socket, &project_id, "agedword", |results| results.len() == 1).await;
    write_history(&young, &conversation("rewrittenword"));
    search(&mut socket, &project_id, "rewrittenword", |results| results.len() == 1).await;
    search(&mut socket, &project_id, "youngword", |results| results.is_empty()).await;
    fs::remove_file(&young).unwrap();
    fs::remove_file(&aged).unwrap();
    search(&mut socket, &project_id, "rewrittenword", |results| results.is_empty()).await;
    search(&mut socket, &project_id, "agedword", |results| results.first().is_some_and(|result| result["ended"] == "aged")).await;
    server.restart().await;
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
    next_control(&mut socket, "hello").await;
    search(&mut socket, &project_id, "agedword", |results| results.first().is_some_and(|result| result["ended"] == "aged")).await;
    server.stop().await;
    fs::remove_file(server.root.path().join("data/sessions/index.sqlite")).unwrap();
    write_history(&young, &conversation("rebuiltword"));
    server.restart().await;
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
    next_control(&mut socket, "hello").await;
    search(&mut socket, &project_id, "rebuiltword", |results| results.len() == 1).await;
    let ended = search(&mut socket, &project_id, "agedword", |results| results.first().is_some_and(|result| result["ended"] == "aged")).await;
    control(&mut socket, json!({ "type": "sessions.dismiss", "key": ended[0]["key"] })).await;
    search(&mut socket, &project_id, "agedword", |results| results.is_empty()).await;
    write_history(&aged, &conversation("backdatedword"));
    touch(&aged, 1_500_000_000);
    search(&mut socket, &project_id, "backdatedword", |results| results.len() == 1).await;
    fs::remove_file(&aged).unwrap();
    search(&mut socket, &project_id, "backdatedword", |results| results.first().is_some_and(|result| result["ended"] == "aged")).await;
    server.stop().await;
    let archive = rusqlite::Connection::open(server.root.path().join("data/sessions/archive.sqlite")).unwrap();
    archive.execute_batch("DROP TABLE checkouts; PRAGMA user_version = 4;").unwrap();
    drop(archive);
    server.restart().await;
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
    next_control(&mut socket, "hello").await;
    let ended = open(&mut socket, &project_id, "claude-code", GRILL).await;
    assert_eq!(ended["ended"], "aged");
    control(&mut socket, json!({ "type": "chat.recover", "chatId": ended["id"], "token": "invalid", "fork": false })).await;
    next_control(&mut socket, "chat.continue.error").await;
    close_chat(&mut socket, server.root.path(), ended["id"].as_str().unwrap()).await;
    server.stop().await;
    let archive = rusqlite::Connection::open(server.root.path().join("data/sessions/archive.sqlite")).unwrap();
    archive.execute("UPDATE sessions SET ended_at = ended_at - 2 * 86400000", []).unwrap();
    drop(archive);
    fs::write(server.root.path().join("config.toml"), format!("{RIGS}\n[storage]\nkeep_ended_days = 1\n")).unwrap();
    server.restart().await;
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
    next_control(&mut socket, "hello").await;
    search(&mut socket, &project_id, "backdatedword", |results| results.is_empty()).await;
}

#[tokio::test]
async fn a_verified_move_survives_rebuilding_until_a_later_tui_move() {
    let (mut server, mut socket, repo, project, chat, external) = crate::chat_move::tour("stay").await;
    let id = chat["id"].as_str().unwrap();
    control(&mut socket, json!({ "type": "chat.send", "chatId": id, "text": "Tour" })).await;
    let moved = next_control(&mut socket, "chat.relocated").await["chat"].clone();
    let nested = &moved["owner"]["project"];
    let session = moved["agentSession"].as_str().unwrap();
    let parent = json!(project);
    while next_control(&mut socket, "chat.status").await["status"] != "done" {}
    close_chat(&mut socket, server.root.path(), id).await;
    list(&mut socket, nested, |rows| rows.len() == 1).await;
    let later = repo.parent().unwrap().join("later");
    common::git(&repo, &["worktree", "add", "-q", "-b", "later", later.to_str().unwrap()]);
    for (seq, cwd) in [(0, &repo), (1000, &later)] {
        server.stop().await;
        common::reboot(server.root.path());
        fs::remove_file(server.root.path().join("data/sessions/index.sqlite")).unwrap();
        let store = json!({
            "sessions": [{ "id": session, "title": "Checkout tour", "time": { "updated": 2_000_000_000_000u64 }, "location": { "directory": cwd } }],
            "messages": { (session): [{ "type": "user", "id": "user", "text": "Tour", "files": [], "time": { "created": 1 } }] },
            "logs": { (session): [{ "type": "session.moved", "created": 1, "durable": { "aggregateID": session, "seq": seq },
                "data": { "sessionID": session, "location": { "directory": cwd } } }] }
        });
        fs::write(server.root.path().join("opencode/store.json"), store.to_string()).unwrap();
        server.restart().await;
        (socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
        control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
        next_control(&mut socket, "hello").await;
        let found = search(&mut socket, nested, "Checkout tour", |rows| rows.len() == 1).await;
        let rows = list(&mut socket, &parent, |rows| rows.len() == 1).await;
        let expected = if seq == 0 { external.join("inside") } else { later.clone() };
        list(&mut socket, nested, |rows| rows.len() == usize::from(seq == 0)).await;
        assert_eq!(found[0]["key"], rows[0]["key"]);
        assert_eq!(found[0]["project"]["id"] == *nested, seq == 0);
        assert_eq!(rows[0]["key"]["sessionId"], session);
        control(&mut socket, json!({ "type": "chat.open", "projectId": parent, "key": rows[0]["key"] })).await;
        let reopened = opened(&mut socket).await;
        assert_eq!(reopened["agent"], "opencode");
        assert_eq!(reopened["cwd"], json!(expected));
        assert_eq!(reopened["recovery"].is_array(), seq == 0);
        control(&mut socket, json!({ "type": "chat.open", "projectId": parent, "key": rows[0]["key"] })).await;
        assert_eq!(opened(&mut socket).await["id"], reopened["id"]);
        if seq == 0 {
            let choice = reopened["recovery"].as_array().unwrap().iter().find(|choice| choice["path"] == json!(external)).unwrap();
            control(&mut socket, json!({ "type": "chat.recover", "chatId": reopened["id"], "token": choice["token"], "fork": true })).await;
            let fork = opened(&mut socket).await;
            assert_eq!((&fork["forkedFrom"], &fork["cwd"]), (&reopened["id"], &json!(external)));
            assert!(fs::read_to_string(fork["continuation"].as_str().unwrap()).unwrap().contains("Tour"));
            close_chat(&mut socket, server.root.path(), fork["id"].as_str().unwrap()).await;
        }
        close_chat(&mut socket, server.root.path(), reopened["id"].as_str().unwrap()).await;
        let closed = list(&mut socket, &reopened["owner"]["project"], |rows| rows.len() == 1).await;
        assert_eq!(closed[0]["key"], rows[0]["key"]);
    }
}

#[tokio::test]
async fn codex_sessions_prefer_names_and_fall_back_to_previews() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("threads.synthetic.json");
    let mut threads: Value = serde_json::from_str(include_str!("fixtures/chats/codex/threads.recorded.json")).unwrap();
    threads[0]["name"] = json!("A named Codex session");
    threads[0].as_object_mut().unwrap().remove("preview");
    threads[1]["name"] = json!(" \n ");
    fs::write(&path, threads.to_string()).unwrap();
    let config = RIGS.replace("STAMPEDE_FAKE_THREADS = \"threads\"", &format!("STAMPEDE_FAKE_THREADS = {:?}", path));
    let (server, mut socket, project_id) = start(&config, Vec::new()).await;
    let listed = list(&mut socket, &project_id, |rows| rows.iter().filter(|row| row["key"]["agent"] == "codex").count() == 2).await;
    let codex: Vec<_> = listed.as_array().unwrap().iter().filter(|session| session["key"]["agent"] == "codex").map(|session| &session["title"]).collect();
    assert_eq!(codex, ["A named Codex session", "Say hi in three words."]);
    let matches = search(&mut socket, &project_id, "friend", |results| results.iter().any(|result| result["key"]["sessionId"] == THREAD)).await;
    let found = matches.as_array().unwrap().iter().find(|result| result["key"]["sessionId"] == THREAD).unwrap();
    assert_eq!(found["excerpt"], json!({ "who": "agent", "text": "Hi there, friend!", "ranges": [[10, 16]] }));
    assert!(!received(&server).iter().any(|message| message["method"] == "thread/resume"));
}

#[tokio::test]
async fn claude_sessions_prefer_native_metadata_in_long_transcripts() {
    let (server, mut socket, project_id) = start(RIGS, Vec::new()).await;
    let path = sessions(&server).join(format!("{COLOR}.jsonl"));
    let prompt = json!({ "type": "user", "message": { "content": "Original prompt" } }).to_string();
    let padding = json!({ "type": "assistant", "message": { "content": "漢".repeat(800_000) } }).to_string();
    for (head, tail, expected) in [
        (json!({ "customTitle": "Manual title in the head" }), json!({ "aiTitle": "Generated title" }), "Manual title in the head"),
        (json!({ "customTitle": "Old title" }), json!({ "customTitle": "Renamed session", "aiTitle": "Generated title" }), "Renamed session"),
        (json!({ "aiTitle": "Old generated title" }), json!({ "customTitle": "  ", "aiTitle": "New generated title" }), "New generated title"),
        (json!({ "aiTitle": "Generated title in the head" }), json!({ "lastPrompt": "Recent prompt" }), "Generated title in the head"),
        (json!({}), json!({ "lastPrompt": "Recent prompt", "summary": "Older summary" }), "Recent prompt"),
        (json!({}), json!({ "summary": "Conversation summary" }), "Conversation summary"),
        (json!({}), json!({ "customTitle": "", "aiTitle": " ", "lastPrompt": "", "summary": "" }), "Original prompt"),
    ] {
        fs::write(&path, format!("{head}\n{prompt}\n{padding}\n{tail}\n")).unwrap();
        let listed = list(&mut socket, &project_id, |rows| rows.iter().any(|row| row["key"]["sessionId"] == COLOR && row["title"] == expected)).await;
        let session = listed.as_array().unwrap().iter().find(|session| session["key"]["sessionId"] == COLOR).unwrap();
        assert_eq!(session["title"], expected);
    }
    fs::write(&path, json!({ "type": "custom-title", "customTitle": "Title without a prompt" }).to_string()).unwrap();
    let listed = list(&mut socket, &project_id, |rows| rows.iter().any(|row| row["key"]["sessionId"] == COLOR && row["title"] == "Title without a prompt")).await;
    let session = listed.as_array().unwrap().iter().find(|session| session["key"]["sessionId"] == COLOR).unwrap();
    assert_eq!(session["title"], "Title without a prompt");
}

#[tokio::test]
async fn a_past_claude_session_opens_dormant_and_resumes_from_a_store_matching_rig() {
    let second = tempfile::tempdir().unwrap();
    let config = RIGS.replace("STAMPEDE_FAKE_FIXTURE = \"simple-turn\"", &format!("STAMPEDE_FAKE_FIXTURE = \"resume\", CLAUDE_CONFIG_DIR = {:?}", second.path()));
    let launched = second.path().join("launched.jsonl");
    let (mut server, mut socket, project_id) = start(&config, vec![("STAMPEDE_FAKE_ARGS", launched.clone().into())]).await;
    let resumes = || fs::read_to_string(&launched).unwrap_or_default().lines()
        .filter(|line| serde_json::from_str::<Vec<String>>(line).unwrap().windows(2).any(|pair| pair == ["--resume", COLOR])).count();
    let home = server.root.path().join("home");
    let worktree = server.root.path().join("data/worktrees/_branches").join(project_id.as_str().unwrap()).join("branch");
    fs::create_dir_all(&worktree).unwrap();
    let worktree = stampede::paths::canonicalize(worktree).unwrap();
    let slug: String = worktree.to_str().unwrap().chars().map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' }).collect();
    let directory = second.path().join("projects").join(slug);
    fs::create_dir_all(&directory).unwrap();
    let transcript = fs::read_to_string(sessions(&server).join(format!("{COLOR}.jsonl"))).unwrap().replace(&json_path(&home), &json_path(&worktree));
    fs::write(directory.join(format!("{COLOR}.jsonl")), transcript).unwrap();
    let second_store = stampede::paths::canonicalize(second.path()).unwrap();
    let rows = list(&mut socket, &project_id, |rows| rows.iter().any(|row| row["key"]["store"] == json!(second_store))).await;
    let key = &rows.as_array().unwrap().iter().find(|row| row["key"]["store"] == json!(second_store)).unwrap()["key"];
    control(&mut socket, json!({ "type": "chat.open", "projectId": project_id, "key": key })).await;
    let other = opened(&mut socket).await;
    assert_eq!(other["rig"], "other claude");
    assert_eq!(other["cwd"], json!(worktree));
    assert_eq!(other["sessionStore"], json!(second_store));
    let other_id = other["id"].as_str().unwrap();
    assert_eq!(turn(&mut socket, other_id, "Now name a fruit in one word.").await, ["working", "done"]);
    assert!(leftovers(server.root.path()).iter().any(|process| process.contains(&format!(" --resume {COLOR}")) || process.contains(&format!(" --resume \"{COLOR}\""))));
    close_chat(&mut socket, server.root.path(), other_id).await;
    fs::remove_file(directory.join(format!("{COLOR}.jsonl"))).unwrap();
    // Wait for the deleted fixture to leave the catalogue before checking the default-store resume.
    let rows = list(&mut socket, &project_id, |rows| rows.iter().all(|row| row["key"]["store"] != json!(second_store)) && rows.iter().any(|row| row["key"]["sessionId"] == COLOR)).await;
    let key = &rows.as_array().unwrap().iter().find(|row| row["key"]["agent"] == "claude-code" && row["key"]["sessionId"] == COLOR).unwrap()["key"];
    let before = resumes();
    control(&mut socket, json!({ "type": "chat.open", "projectId": project_id, "key": key })).await;
    let chat = opened(&mut socket).await;
    let chat_id = chat["id"].as_str().unwrap();
    assert_eq!(chat["rig"], "claude");
    assert_eq!(chat["agentSession"], COLOR);
    assert_eq!(chat["dormant"], true);
    let color = [
        json!({ "kind": "user", "text": "Name a color in one word.", "images": 0 }),
        json!({ "kind": "text", "text": "Crimson", "streaming": false, "phase": "final" }),
    ];
    assert_eq!(attach(&mut socket, chat_id).await, color);
    let listed = list(&mut socket, &project_id, |rows| rows.len() == 3 && rows.iter().all(|row| row["key"]["sessionId"] != COLOR)).await;
    let ids: Vec<&Value> = listed.as_array().unwrap().iter().map(|session| &session["key"]["sessionId"]).collect();
    assert_eq!(ids, [GRILL, EXEC, THREAD]);
    server.restart().await;
    let (restarted, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    socket = restarted;
    control(&mut socket, json!({ "type": "hello", "deviceId": "restarted" })).await;
    next_control(&mut socket, "hello").await;
    assert_eq!(attach(&mut socket, chat_id).await, color);
    let record = server.root.path().join(format!("data/chats/{chat_id}.json"));
    assert_eq!(serde_json::from_slice::<Value>(&fs::read(&record).unwrap()).unwrap()["dormant"], true);
    assert_eq!(resumes(), before, "a Dormant Chat launched its Agent");

    control(&mut socket, json!({ "type": "chat.run", "chatId": chat_id, "command": "model", "value": "haiku" })).await;
    next_control(&mut socket, "chat.settings").await;
    assert_eq!(resumes(), before, "choosing a model launched a Dormant Chat's Agent");
    assert_eq!(turn(&mut socket, chat_id, "Now name a fruit in one word.").await, ["working", "done"]);
    assert_eq!(resumes(), before + 1);
    let launch = fs::read_to_string(&launched).unwrap().lines().map(|line| serde_json::from_str::<Vec<String>>(line).unwrap())
        .filter(|args| args.windows(2).any(|pair| pair == ["--resume", COLOR])).last().unwrap();
    assert!(launch.windows(2).any(|pair| pair == ["--model", "haiku"]), "the resume ignored the chosen model: {launch:?}");
    let context = timeout(Duration::from_secs(10), async {
        loop {
            let chat: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
            if !chat["context"].is_null() { break chat["context"].clone(); }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    let context = context.await.expect("the resumed chat never reported its context");
    assert_eq!((&context["used"], &context["window"]), (&json!(24416), &json!(1000000)));
    let fruit = [
        json!({ "kind": "user", "text": "Now name a fruit in one word.", "images": 0 }),
        json!({ "kind": "text", "text": "Mango", "streaming": false, "phase": "final" }),
    ];
    let resumed = [color, fruit.clone()].concat();
    assert_eq!(attach(&mut socket, chat_id).await, resumed);
    let record: Value =
        serde_json::from_slice(&fs::read(server.root.path().join(format!("data/chats/{chat_id}.json"))).unwrap()).unwrap();
    assert_eq!(record["agentSession"], COLOR);
    assert!(record["agentVersion"].is_string());

    // The turn ends before its reply reaches the session file, which restarting reads.
    let path = sessions(&server).join(format!("{COLOR}.jsonl"));
    timeout(Duration::from_secs(10), async {
        while !fs::read_to_string(&path).unwrap().contains("Mango") { tokio::time::sleep(Duration::from_millis(20)).await; }
    }).await.expect("the reply was never recorded");
    control(&mut socket, json!({ "type": "chat.restart", "chatId": chat_id })).await;
    while !next_control(&mut socket, "chats.changed").await["chats"].as_array().unwrap().iter().any(|chat| chat["id"] == chat_id && chat["dormant"] == true) {}
    assert_eq!(turn(&mut socket, chat_id, "Now name a fruit in one word.").await, ["working", "done"], "a message sent during the restart was lost");
    assert_eq!(resumes(), before + 2);
    assert_eq!(attach(&mut socket, chat_id).await, [resumed, fruit.to_vec()].concat());
    control(&mut socket, json!({ "type": "chat.send", "chatId": chat_id, "text": "Never interrupted." })).await;
    control(&mut socket, json!({ "type": "chat.restart", "chatId": chat_id })).await;
    next_control(&mut socket, "chat.restart.error").await;
    close_chat(&mut socket, server.root.path(), chat_id).await;

    let root = server.root.path();
    let repo = common::init(root, "repo");
    control(&mut socket, json!({ "type": "project.open", "path": repo })).await;
    let repo_id = next_control(&mut socket, "project.opened").await["projectId"].clone();
    common::Cli { data_dir: root.join("data") }.ok(&repo, &["epic", "add", "history", "--title", "History", "--brief", "-"], "# History");
    for (name, path) in [
        ("ticket", root.join("data/worktrees/history/1")),
        ("reviewer", root.join("data/worktrees/history/reviewer-1")),
        ("resolver", root.join("data/worktrees/history/integration")),
        ("branch", root.join("data/worktrees/_branches").join(repo_id.as_str().unwrap()).join("branch")),
    ] {
        let slug: String = path.to_str().unwrap().chars().map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' }).collect();
        let directory = second.path().join("projects").join(slug);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join(format!("{name}.jsonl")), format!("{}\n{}\n", json!({ "type": "queue-operation" }), json!({ "cwd": path, "customTitle": name }))).unwrap();
    }
    let rows = list(&mut socket, &repo_id, |rows| rows.iter().filter(|row| row["key"]["store"] == json!(second_store)).count() == 4).await;
    assert!(rows.as_array().unwrap().iter().all(|row| row["project"] == json!({ "id": repo_id, "path": repo })));
    control(&mut socket, json!({ "type": "project.close", "projectId": repo_id })).await;
    timeout(Duration::from_secs(10), async {
        loop {
            let projects = next_control(&mut socket, "projects.changed").await;
            if projects["projects"].as_array().unwrap().iter().all(|project| project["id"] != repo_id) { break; }
        }
    }).await.unwrap();
    list(&mut socket, &repo_id, |rows| rows.is_empty()).await;
    let databases = root.join("data/sessions");
    for delete in [false, true] {
        server.stop().await;
        let archive = rusqlite::Connection::open(databases.join("archive.sqlite")).unwrap();
        let path: String = archive.query_row("SELECT path FROM projects WHERE id = ?", [repo_id.as_str().unwrap()], |row| row.get(0)).unwrap();
        assert_eq!(path, repo.to_str().unwrap());
        drop(archive);
        let index = databases.join("index.sqlite");
        if delete {
            fs::remove_file(&index).unwrap();
        } else {
            let db = rusqlite::Connection::open(&index).unwrap();
            db.pragma_update(None, "user_version", 99).unwrap();
        }
        server.restart().await;
        timeout(Duration::from_secs(15), async {
            loop {
                if let Ok(db) = rusqlite::Connection::open_with_flags(&index, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) {
                    let count = db.query_row("SELECT count(*) FROM sessions WHERE project = ? AND store = ?", [repo_id.as_str().unwrap(), second_store.to_str().unwrap()], |row| row.get::<_, i64>(0));
                    let version = db.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0));
                    if matches!((count, version), (Ok(4), Ok(3))) { break; }
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.unwrap();
    }
}

#[tokio::test]
async fn chats_take_their_agents_title_and_otherwise_their_first_prompt() {
    let (server, mut socket, project_id) = start(RIGS, Vec::new()).await;
    let path = sessions(&server).join(format!("{COLOR}.jsonl"));
    let session = fs::read_to_string(&path).unwrap() + &json!({ "type": "ai-title", "aiTitle": "Naming colors", "sessionId": COLOR }).to_string();
    fs::write(&path, session + "\n").unwrap();
    let resumed = open(&mut socket, &project_id, "claude-code", COLOR).await;
    let resumed = resumed["id"].as_str().unwrap();
    assert_eq!(turn(&mut socket, resumed, "Now name a fruit in one word.").await, ["working", "done"]);
    titled(&server, resumed, "Naming colors").await;
    close_chat(&mut socket, server.root.path(), resumed).await;

    control(&mut socket, json!({ "type": "chat.create", "projectId": project_id, "rig": "other claude" })).await;
    let chat = next_control(&mut socket, "chat.created").await["chat"].clone();
    let chat_id = chat["id"].as_str().unwrap();
    assert_eq!(turn(&mut socket, chat_id, "Say hi\n  in three words.").await, ["working", "done"]);
    titled(&server, chat_id, "Say hi in three words.").await;
    close_chat(&mut socket, server.root.path(), chat_id).await;
}

#[tokio::test]
async fn a_past_codex_thread_remembers_its_rig_and_setting_changes() {
    let config = format!(r#"{RIGS}
[[rig]]
name = "another codex"
agent = "codex"
model = "gpt-6-luna"
env = {{ STAMPEDE_FAKE_FIXTURE = "resume", STAMPEDE_FAKE_THREADS = "threads" }}
"#);
    let (server, mut socket, project_id) = start(&config, Vec::new()).await;
    let chat = open(&mut socket, &project_id, "codex", THREAD).await;
    let chat_id = chat["id"].as_str().unwrap();
    assert_eq!(chat["rig"], "codex");
    assert_eq!(chat["agentSession"], THREAD);
    let hi = [
        json!({ "kind": "user", "text": "Say hi in three words.", "images": 0 }),
        json!({ "kind": "thinking", "seconds": 0 }),
        json!({ "kind": "text", "text": "Hi there, friend!", "streaming": false, "phase": "final" }),
    ];
    let mut snapshot = hi.clone();
    snapshot[1]["elided"] = json!(true);
    assert_eq!(attach(&mut socket, chat_id).await, snapshot);
    control(&mut socket, json!({ "type": "chat.rig", "chatId": chat_id, "rig": "another codex" })).await;
    let changed = next_control(&mut socket, "chat.settings").await;
    assert_eq!(changed["settingChanges"], json!([{ "after": 3, "setting": "model", "from": null, "to": "gpt-6-luna" }]));

    assert_eq!(turn(&mut socket, chat_id, "Now say bye in two words.").await, ["working", "done"]);
    let bye = [
        json!({ "kind": "user", "text": "Now say bye in two words.", "images": 0 }),
        json!({ "kind": "text", "text": "Bye, friend!", "streaming": false, "phase": "final" }),
    ];
    assert_eq!(attach(&mut socket, chat_id).await, [&hi[..], &bye].concat());
    control(&mut socket, json!({ "type": "chat.run", "chatId": chat_id, "command": "effort", "value": "low" })).await;
    let changed = next_control(&mut socket, "chat.settings").await;
    assert_eq!(changed["settingChanges"], json!([
        { "after": 3, "setting": "model", "from": null, "to": "gpt-6-luna" },
        { "after": 5, "setting": "effort", "from": "high", "to": "low", "pending": true }
    ]));
    close_chat(&mut socket, server.root.path(), chat_id).await;
    let messages: Vec<_> = received(&server).into_iter().filter(|message| message["catalogue"] != true).collect();
    let methods: Vec<Value> = messages.iter().map(|message| message["method"].clone()).collect();
    assert_eq!(methods, [
        "initialize", "initialized", "config/read", "thread/resume", "thread/items/list", "thread/items/list", "thread/turns/list",
        "model/list", "skills/list", "turn/start", "thread/unsubscribe",
    ]);
    assert_eq!(messages[9]["params"]["model"], "gpt-6-luna");
    let instructions = messages[3]["params"]["developerInstructions"].as_str().unwrap();
    assert!(instructions.contains(".stampede/artifacts/"));
    assert_eq!(common::without_storage(&messages[3]["params"]), json!({ "developerInstructions": instructions, "threadId": THREAD, "cwd": stampede::paths::canonicalize(server.root.path().join("home")).unwrap(), "excludeTurns": true, "config": {
        "tools.update_plan": { "enabled": true },
        "tools.experimental_request_user_input": { "enabled": false },
        "mcp_servers.stampede_chat": { "command": env!("CARGO_BIN_EXE_stampede"), "args": ["chat-tools", "--data-dir", server.root.path().join("data"), "--chat-id", chat_id], "tool_timeout_sec": 86400 },
    } }));

    let reopened = open(&mut socket, &project_id, "codex", THREAD).await;
    assert_eq!(reopened["rig"], "another codex");
    assert_eq!(reopened["settings"], changed["settings"]);
    assert_eq!(reopened["settingChanges"], changed["settingChanges"]);
    let reopened_id = reopened["id"].as_str().unwrap();
    assert_eq!(turn(&mut socket, reopened_id, "Now say bye in two words.").await, ["working", "done"]);
    close_chat(&mut socket, server.root.path(), reopened_id).await;
    let turns: Vec<_> = received(&server).into_iter().filter(|message| message["method"] == "turn/start").collect();
    assert_eq!(turns[1]["params"]["model"], "gpt-6-luna");
    assert_eq!(turns[1]["params"]["effort"], "low");
}

#[tokio::test]
async fn a_codex_thread_larger_than_a_websocket_message_limit_opens() {
    let (server, mut socket, project_id) = start(RIGS, vec![("STAMPEDE_FAKE_PADDING", (65 << 20).to_string().into())]).await;
    let chat = open(&mut socket, &project_id, "codex", THREAD).await;
    let chat_id = chat["id"].as_str().unwrap();
    assert_eq!(turn(&mut socket, chat_id, "Now say bye in two words.").await, ["working", "done"]);
    assert_eq!(attach(&mut socket, chat_id).await[2]["text"], "Hi there, friend!");
    close_chat(&mut socket, server.root.path(), chat_id).await;
}

#[tokio::test]
async fn notifications_already_in_a_paged_codex_history_are_shown_once() {
    let mut entries: Vec<Value> = include_str!("fixtures/chats/codex/resume.recorded.jsonl").lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let resumed = entries.iter().position(|entry| entry["stdout"]["result"]["thread"]["turns"][0].is_object()).unwrap();
    let recorded = entries[resumed]["stdout"]["result"]["thread"]["turns"][0].clone();
    let items = recorded["items"].as_array().unwrap().iter().map(|item| {
        json!({ "stdout": { "method": "item/completed", "params": { "threadId": THREAD, "turnId": recorded["id"], "item": item } } })
    });
    let echoes: Vec<Value> = items.chain([json!({ "stdout": { "method": "turn/completed", "params": { "threadId": THREAD, "turn": recorded } } })]).collect();
    entries.splice(resumed + 1..resumed + 1, echoes);
    let scratch = tempfile::tempdir().unwrap();
    let fixture = scratch.path().join("echoes.recorded.jsonl");
    fs::write(&fixture, entries.iter().map(|entry| entry.to_string() + "\n").collect::<String>()).unwrap();

    let (server, mut socket, project_id) = start("", vec![("STAMPEDE_FAKE_FIXTURE", fixture.into()), ("STAMPEDE_FAKE_THREADS", "threads".into())]).await;
    let chat = open(&mut socket, &project_id, "codex", THREAD).await;
    let chat_id = chat["id"].as_str().unwrap();
    assert_eq!(turn(&mut socket, chat_id, "Now say bye in two words.").await, ["working", "done"]);
    assert_eq!(attach(&mut socket, chat_id).await[..3], [
        json!({ "kind": "user", "text": "Say hi in three words.", "images": 0 }),
        json!({ "kind": "thinking", "seconds": 0 }),
        json!({ "kind": "text", "text": "Hi there, friend!", "streaming": false, "phase": "final" }),
    ]);
    close_chat(&mut socket, server.root.path(), chat_id).await;
}

#[tokio::test]
async fn without_a_rig_a_session_opens_with_its_agents_defaults() {
    let (server, mut socket, project_id) = start("", vec![("STAMPEDE_FAKE_FIXTURE", "resume".into()), ("STAMPEDE_FAKE_THREADS", "threads".into())]).await;
    for (agent, session, rig) in [("claude-code", COLOR, "Claude Code"), ("codex", THREAD, "Codex")] {
        let chat = open(&mut socket, &project_id, agent, session).await;
        assert_eq!((&chat["rig"], &chat["agentSession"]), (&json!(rig), &json!(session)));
        assert_eq!(turn(&mut socket, chat["id"].as_str().unwrap(), "Next").await, ["working", "done"]);
        close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await;
    }
}

#[tokio::test]
async fn an_ended_session_continues_in_a_new_chat_with_its_messages_as_context() {
    let config = format!("{RIGS}\n[[rig]]\nname = \"fresh codex\"\nagent = \"codex\"\ncommand = \"codex\"\nenv = {{ STAMPEDE_FAKE_FIXTURE = \"simple-turn\" }}\n");
    let (server, mut socket, project_id) = start(&config, Vec::new()).await;
    fs::write(server.root.path().join("home/.claude/settings.json"), r#"{"cleanupPeriodDays":2}"#).unwrap();
    let path = sessions(&server).join(format!("{GRILL}.jsonl"));
    write_history(&path, &[
        json!({ "type": "user", "uuid": "first", "parentUuid": null, "message": { "role": "user", "content": "First prompt" } }),
        json!({ "type": "assistant", "uuid": "one", "parentUuid": "first", "message": { "role": "assistant", "id": "one", "content": [{"type": "text", "text": "firstreply"}] } }),
        json!({ "type": "user", "uuid": "second", "parentUuid": "one", "message": { "role": "user", "content": "Second prompt" } }),
        json!({ "type": "assistant", "uuid": "two", "parentUuid": "second", "message": { "role": "assistant", "id": "two", "content": [{"type": "text", "text": "secondreply"}] } }),
    ]);
    touch(&path, 1_500_000_000);
    search(&mut socket, &project_id, "secondreply", |results| results.len() == 1).await;
    fs::remove_file(&path).unwrap();
    let ended = search(&mut socket, &project_id, "secondreply", |results| results.first().is_some_and(|result| result["ended"] == "aged")).await;
    control(&mut socket, json!({ "type": "chat.open", "projectId": project_id, "key": ended[0]["key"] })).await;
    let source = next_control(&mut socket, "chat.created").await["chat"].clone();
    let source_id = source["id"].as_str().unwrap();
    let second = attach(&mut socket, source_id).await.iter().position(|item| item["text"] == "Second prompt").unwrap();
    let context = |chat: &Value| fs::read_to_string(chat["continuation"].as_str().unwrap()).unwrap();
    let openings = |server: &Server| -> Vec<String> {
        received(server).iter().filter(|message| message["method"] == "turn/start").map(|message| message["params"]["input"][0]["text"].as_str().unwrap().to_owned()).collect()
    };
    let opening = |chat: &Value, typed: &str| format!("{}\n\n{typed}", include_str!("../src/templates/continued.md").trim_end().replace("{path}", chat["continuation"].as_str().unwrap()));

    control(&mut socket, json!({ "type": "chat.continue", "chatId": source_id, "rig": "fresh codex", "text": "Carry on" })).await;
    let continued = next_control(&mut socket, "chat.created").await["chat"].clone();
    assert_eq!((&continued["rig"], &continued["forkedFrom"], &continued["owner"]["project"]), (&json!("fresh codex"), &source["id"], &project_id));
    assert_eq!(Path::new(continued["continuation"].as_str().unwrap()).file_name().unwrap(), "continued.md");
    let written = context(&continued);
    for said in ["First prompt", "firstreply", "Second prompt", "secondreply"] { assert!(written.contains(said), "{said} missing from {written}"); }
    timeout(Duration::from_secs(15), async { while openings(&server).is_empty() { tokio::time::sleep(Duration::from_millis(50)).await; } }).await.expect("the continued Chat never started a turn");
    assert_eq!(openings(&server), [opening(&continued, "Carry on")]);
    close_chat(&mut socket, server.root.path(), continued["id"].as_str().unwrap()).await;

    control(&mut socket, json!({ "type": "chat.continue", "chatId": source_id, "rig": "fresh codex", "index": second })).await;
    let forked = next_control(&mut socket, "chat.created").await["chat"].clone();
    assert_eq!(forked["draft"], "Second prompt");
    let written = context(&forked);
    assert!(written.contains("firstreply") && !written.contains("Second prompt") && !written.contains("secondreply"), "{written}");
    assert_eq!(openings(&server).len(), 1);
    assert_eq!(turn(&mut socket, forked["id"].as_str().unwrap(), "Second prompt").await, ["working", "done"]);
    assert_eq!(openings(&server).last().unwrap(), &opening(&forked, "Second prompt"));
    for chat in [&forked, &source] { close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await; }
}

/// A server whose home holds the fixture Claude sessions, with a Device on the home Project.
#[tokio::test]
async fn a_long_transcript_sent_in_pages_adds_up_to_the_whole() {
    let (server, mut socket, project_id) = start(RIGS, Vec::new()).await;
    let mut entries: Vec<Value> = Vec::new();
    let mut push = |role: &str, content: Value| {
        let parent = entries.last().map(|entry| entry["uuid"].clone());
        entries.push(json!({ "type": role, "uuid": format!("entry-{}", entries.len()), "parentUuid": parent, "message": { "role": role, "content": content } }));
    };
    for turn in 0..60 {
        push("user", json!(format!("Prompt {turn}")));
        for step in 0..20 {
            if step % 10 == 0 {
                push("assistant", json!([{ "type": "text", "text": format!("Step {step}") }]));
            }
            let id = format!("run-{turn}-{step}");
            push("assistant", json!([{ "type": "tool_use", "id": id, "name": "Bash", "input": { "command": format!("run {id} {}", "x".repeat(1000)) } }]));
            push("user", json!([{ "type": "tool_result", "tool_use_id": id, "content": "ok" }]));
        }
    }
    fs::write(sessions(&server).join(format!("{COLOR}.jsonl")), entries.iter().map(Value::to_string).collect::<Vec<_>>().join("\n")).unwrap();
    let chat = open(&mut socket, &project_id, "claude-code", COLOR).await;
    let chat_id = chat["id"].as_str().unwrap();
    let whole = attach(&mut socket, chat_id).await;

    control(&mut socket, json!({ "type": "chat.attach", "chatId": chat_id, "from": whole.len() * 2 })).await;
    let latest = next_control(&mut socket, "chat.items").await;
    let mut start = latest["start"].as_u64().unwrap() as usize;
    let mut items = latest["items"].as_array().unwrap().clone();
    assert!(start > whole.len() / 2, "the first page has {} of {} items", items.len(), whole.len());
    let prompts: Vec<_> = whole[..start].iter().enumerate().filter(|(_, item)| item["kind"] == "user").map(|(index, item)| json!([index, item])).collect();
    assert_eq!(latest["outline"], json!(prompts));
    // Only a request that continues from the last page is answered.
    control(&mut socket, json!({ "type": "chat.earlier", "chatId": chat_id, "before": start - 1 })).await;
    while start > 0 {
        control(&mut socket, json!({ "type": "chat.earlier", "chatId": chat_id, "before": start })).await;
        let page = next_control(&mut socket, "chat.earlier").await;
        let earlier = page["items"].as_array().unwrap();
        assert!(["user", "text"].contains(&items[0]["kind"].as_str().unwrap()), "a page starts inside a run of activity");
        assert_eq!(page["start"].as_u64().unwrap() as usize + earlier.len(), start);
        start -= earlier.len();
        items.splice(0..0, earlier.iter().cloned());
    }
    assert!(items == whole, "the pages differ from the whole transcript");

    control(&mut socket, json!({ "type": "chat.attach", "chatId": chat_id, "from": whole.len() / 2 })).await;
    let start = next_control(&mut socket, "chat.items").await["start"].as_u64().unwrap() as usize;
    assert!((1..=whole.len() / 2).contains(&start), "the first page starts at {start} of {} items", whole.len());
}

async fn start(config: &str, env: Vec<(&'static str, OsString)>) -> (Server, Socket, Value) {

    let server = Server::with_env("chat", config, env).await;
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/chats/claude-code/sessions");
    let sessions = sessions(&server);
    fs::create_dir_all(&sessions).unwrap();
    for (session, seconds) in [(COLOR, 1_792_182_850), (GRILL, 1_792_182_860), (MODEL, 1_792_182_870)] {
        let name = format!("{session}.jsonl");
        fs::write(sessions.join(&name), fs::read_to_string(fixtures.join(&name)).unwrap().replace("/tmp/stampede-chat", &json_path(&server.root.path().join("home")))).unwrap();
        touch(&sessions.join(&name), seconds);
    }
    fs::create_dir(sessions.join(COLOR)).unwrap();

    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
    next_control(&mut socket, "hello").await;
    control(&mut socket, json!({ "type": "project.open", "path": "~" })).await;
    let project_id = next_control(&mut socket, "project.opened").await["projectId"].clone();
    (server, socket, project_id)
}

/// Where Claude keeps the sessions of the home Project.
fn sessions(server: &Server) -> PathBuf {
    let home = stampede::paths::canonicalize(server.root.path().join("home")).unwrap();
    let name: String = home.to_str().unwrap().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    server.root.path().join("home/.claude/projects").join(name)
}

fn json_path(path: &Path) -> String {
    let path = stampede::paths::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let json = json!(path).to_string();
    json[1..json.len()-1].to_owned()
}

fn touch(path: &Path, seconds: u64) {
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)).unwrap();
}

fn projected(rows: Value) -> Value {
    json!(rows.as_array().unwrap().iter().map(|row| json!({
        "agent": row["key"]["agent"], "sessionId": row["key"]["sessionId"], "title": row["title"], "updatedAt": row["updatedAt"],
    })).collect::<Vec<_>>())
}

async fn list(socket: &mut Socket, project_id: &Value, expected: impl Fn(&[Value]) -> bool) -> Value {
    let id = uuid::Uuid::new_v4().to_string();
    control(socket, json!({ "type": "sessions.list", "projectId": project_id, "requestId": id })).await;
    let mut last = Value::Null;
    timeout(Duration::from_secs(15), async {
        loop {
            let listed = next_control(socket, "sessions.listed").await;
            if listed["requestId"] != id { continue; }
            assert_eq!(listed["projectId"], *project_id);
            if expected(listed["sessions"].as_array().unwrap()) { break listed["sessions"].clone(); }
            last = listed;
        }
    }).await.unwrap_or_else(|_| panic!("Unexpected Sessions for {project_id}, last response: {last}"))
}

/// Opens a listed Session as a Dormant Chat.
pub(super) async fn open(socket: &mut Socket, project_id: &Value, agent: &str, session: &str) -> Value {
    let listed = list(socket, project_id, |rows| rows.iter().any(|row| row["key"]["agent"] == agent && row["key"]["sessionId"] == session)).await;
    let key = &listed.as_array().unwrap().iter().find(|row| row["key"]["agent"] == agent && row["key"]["sessionId"] == session).unwrap()["key"];
    control(socket, json!({ "type": "chat.open", "projectId": project_id, "key": key })).await;
    let chat = opened(socket).await;
    assert_eq!(chat["agent"], agent);
    chat
}

/// The opened Chat; outlasts the ten seconds Sessions may wait for a current snapshot before opening.
async fn opened(socket: &mut Socket) -> Value {
    timeout(Duration::from_secs(20), async {
        loop {
            let message = next(socket).await;
            match message["type"].as_str() {
                Some("chat.created") => break message["chat"].clone(),
                Some("chat.open.error") => panic!("cannot open the Session: {}", message["error"]),
                _ => {}
            }
        }
    }).await.expect("the chat was never created")
}

async fn attach(socket: &mut Socket, chat_id: &str) -> Vec<Value> {
    control(socket, json!({ "type": "chat.attach", "chatId": chat_id })).await;
    next_control(socket, "chat.items").await["items"].as_array().unwrap().clone()
}

/// Sends `text` and gathers the Chat's statuses until it is done again.
async fn turn(socket: &mut Socket, chat_id: &str, text: &str) -> Vec<Value> {
    control(socket, json!({ "type": "chat.send", "chatId": chat_id, "text": text })).await;
    let mut statuses = Vec::new();
    timeout(Duration::from_secs(20), async {
        while statuses.last().is_none_or(|status| status != "done") {
            let message = next(socket).await;
            if message["type"] == "chat.status" && message["chatId"] == chat_id {
                statuses.push(message["status"].clone());
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the turn never ended: {statuses:?}"));
    statuses
}

async fn titled(server: &Server, chat_id: &str, title: &str) {
    let record = server.root.path().join(format!("data/chats/{chat_id}.json"));
    let titled = timeout(Duration::from_secs(10), async {
        while serde_json::from_slice::<Value>(&fs::read(&record).unwrap()).unwrap()["title"] != title {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    titled.await.unwrap_or_else(|_| panic!("the chat was never titled {title:?}"));
}

/// What the fake daemon was sent, in order.
fn received(server: &Server) -> Vec<Value> {
    let log = match fs::read_to_string(server.root.path().join("home/.codex/fake-daemon/received.jsonl")) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        result => result.unwrap(),
    };
    log.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}
