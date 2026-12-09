use crate::common;

use std::{collections::BTreeSet, fs, path::Path, time::Duration};

use common::{Server, chat_turn, control, next_control};
use serde_json::{Value, json};
use tokio::time::{sleep, timeout};
use tokio_tungstenite::connect_async;

const CONFIG: &str = r#"
[[rig]]
name = "claude"
agent = "claude-code"
command = "claude"
env = { STAMPEDE_FAKE_FIXTURE = "snapshot" }
"#;

/// Runs one turn of a Chat in the Project at `path`, whose Agent writes files without an edit tool, and returns the Project's id.
async fn turn(server: &Server, path: &Path) -> String {
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
    next_control(&mut socket, "hello").await;
    control(&mut socket, json!({ "type": "project.open", "path": path })).await;
    let project_id = next_control(&mut socket, "project.opened").await["projectId"].as_str().unwrap().to_owned();
    control(&mut socket, json!({ "type": "chat.create", "projectId": project_id, "rig": "claude" })).await;
    let chat = next_control(&mut socket, "chat.created").await["chat"].clone();
    let chat_id = chat["id"].as_str().unwrap();
    control(&mut socket, json!({ "type": "chat.attach", "chatId": chat_id })).await;
    next_control(&mut socket, "chat.items").await;
    let (_, items) = chat_turn(&mut socket, chat_id, &chat["status"], "Tidy the budget.").await;
    assert!(!items.iter().any(|item| item["kind"] == "edit"), "{items:?}");
    project_id
}

async fn snapshots(server: &Server, project_id: &str, path: &str, count: usize) -> Vec<Value> {
    let url = format!("http://127.0.0.1:{}/api/projects/{project_id}/snapshots?path={path}", server.port);
    timeout(Duration::from_secs(10), async {
        loop {
            let listed: Vec<Value> = serde_json::from_str(&reqwest::get(&url).await.unwrap().text().await.unwrap()).unwrap();
            if listed.len() >= count { break listed; }
            sleep(Duration::from_millis(50)).await;
        }
    }).await.unwrap_or_else(|_| panic!("{path} never had {count} Snapshots"))
}

async fn restore(server: &Server, project_id: &str, snapshot: &Value, path: &str) {
    let response = reqwest::Client::new()
        .post(format!("http://127.0.0.1:{}/api/projects/{project_id}/snapshots/{}/restore", server.port, snapshot["id"]))
        .header("content-type", "application/json")
        .body(json!({ "path": path }).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 204, "{}", response.text().await.unwrap());
}

fn entries(root: &Path, dir: &Path, found: &mut BTreeSet<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        found.insert(path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"));
        if path.is_dir() { entries(root, &path, found); }
    }
}

#[tokio::test]
async fn a_file_a_script_overwrote_during_a_turn_restores_to_its_content_before_the_turn() {
    let server = Server::with_config("snapshots-restore", CONFIG).await;
    let project = server.root.path().join("project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("budget.csv"), "original\n").unwrap();
    let project_id = turn(&server, &project).await;
    assert_eq!(fs::read_to_string(project.join("budget.csv")).unwrap(), "rewritten by a script\n");

    let listed = snapshots(&server, &project_id, "budget.csv", 2).await;
    assert_eq!(listed.iter().map(|snapshot| (snapshot["phase"].clone(), snapshot["state"].clone())).collect::<Vec<_>>(), [(json!("after"), json!("content")), (json!("before"), json!("content"))]);
    restore(&server, &project_id, &listed[1], "budget.csv").await;
    assert_eq!(fs::read_to_string(project.join("budget.csv")).unwrap(), "original\n");

    let listed = snapshots(&server, &project_id, "budget.csv", 3).await;
    assert_eq!((&listed[0]["phase"], &listed[0]["chat"]), (&json!("before"), &Value::Null));
    restore(&server, &project_id, &listed[0], "budget.csv").await;
    assert_eq!(fs::read_to_string(project.join("budget.csv")).unwrap(), "rewritten by a script\n");
}

#[tokio::test]
async fn a_turn_leaves_nothing_of_stampede_in_the_project_and_copies_no_file_over_the_cap() {
    let server = Server::with_config("snapshots-outside", CONFIG).await;
    let project = server.root.path().join("project");
    fs::create_dir_all(project.join("receipts")).unwrap();
    fs::write(project.join("budget.csv"), "original\n").unwrap();
    fs::write(project.join("receipts/march.txt"), "taxi\n").unwrap();
    fs::File::create(project.join("recording.mov")).unwrap().set_len(60 * 1024 * 1024).unwrap();
    let mut before = BTreeSet::new();
    entries(&project, &project, &mut before);
    let project_id = turn(&server, &project).await;

    let store = server.root.path().join("data/snapshots").join(&project_id);
    let after = store.join("00000002.json");
    timeout(Duration::from_secs(10), async { while !after.exists() { sleep(Duration::from_millis(50)).await; } }).await.expect("no after Snapshot");
    let mut found = BTreeSet::new();
    entries(&project, &project, &mut found);
    before.insert("summary.md".to_owned());
    assert_eq!(found, before);

    let read = |name: &str| serde_json::from_slice::<Value>(&fs::read(store.join(name)).unwrap()).unwrap();
    let files = |snapshot: &Value| snapshot["files"].as_array().unwrap().iter().map(|file| (file["path"].as_str().unwrap().to_owned(), file["state"].as_str().unwrap().to_owned())).collect::<Vec<_>>();
    let (first, second) = (read("00000001.json"), read("00000002.json"));
    assert_eq!((&first["phase"], &second["phase"]), (&json!("before"), &json!("after")));
    assert_eq!(files(&first), [("budget.csv".into(), "content".into()), ("receipts/march.txt".into(), "content".into()), ("recording.mov".into(), "skipped".into())]);
    assert_eq!(first["files"][2]["reason"], "too-large");
    assert_eq!(files(&second), [("budget.csv".into(), "content".into()), ("summary.md".into(), "content".into())]);
    let mut kept = BTreeSet::new();
    entries(&store, &store.join("contents"), &mut kept);
    let copied: u64 = kept.iter().map(|path| fs::metadata(store.join(path)).unwrap()).filter(fs::Metadata::is_file).map(|metadata| metadata.len()).sum();
    assert!(copied < 1024, "the store holds {copied} bytes: {kept:?}");
}
