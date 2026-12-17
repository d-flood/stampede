use crate::common;

use std::{collections::BTreeSet, fs, path::Path, time::Duration};

use common::{Server, chat_turn, control, git, next_control};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{net::TcpStream, time::{sleep, timeout}};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

const CONFIG: &str = r#"
[[rig]]
name = "claude"
agent = "claude-code"
command = "claude"
env = { STAMPEDE_FAKE_FIXTURE = "snapshot" }
"#;

async fn turn(server: &Server, path: &Path) -> (Socket, String, String, Option<Value>) {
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
    (socket, project_id, chat_id.to_owned(), items.into_iter().find(|item| item["kind"] == "notice"))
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

async fn restore(server: &Server, project_id: &str, snapshot: &Value, path: Option<&str>, status: u16) {
    let response = reqwest::Client::new()
        .post(format!("http://127.0.0.1:{}/api/projects/{project_id}/snapshots/{}/restore", server.port, snapshot["id"]))
        .header("content-type", "application/json")
        .body(json!({ "path": path }).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), status, "{}", response.text().await.unwrap());
}

fn entries(root: &Path, dir: &Path, found: &mut BTreeSet<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        found.insert(path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"));
        if path.is_dir() { entries(root, &path, found); }
    }
}

async fn restore_script_edit(server: &Server, project: &Path, project_id: &str, chat_id: &str) {
    assert_eq!(fs::read_to_string(project.join("budget.csv")).unwrap(), "rewritten by a script\n");

    let listed = snapshots(server, project_id, "budget.csv", 2).await;
    let url = format!("http://127.0.0.1:{}/api/projects/{project_id}/files", server.port);
    let files: Vec<Value> = serde_json::from_str(&reqwest::get(&url).await.unwrap().text().await.unwrap()).unwrap();
    let changer = |path: &str| files.iter().find(|file| file["path"] == path).unwrap_or_else(|| panic!("{path} is not listed: {files:?}")).get("chat").map(|chat| chat["id"].clone());
    assert_eq!((changer("budget.csv"), changer("receipts/march.txt")), (Some(json!(chat_id)), None));
    assert_eq!(listed.iter().map(|snapshot| (snapshot["phase"].clone(), snapshot["state"].clone())).collect::<Vec<_>>(), [(json!("after"), json!("content")), (json!("before"), json!("content"))]);
    restore(server, project_id, &listed[1], Some("budget.csv"), 204).await;
    assert_eq!(fs::read_to_string(project.join("budget.csv")).unwrap(), "original\n");

    let listed = snapshots(server, project_id, "budget.csv", 3).await;
    assert_eq!((&listed[0]["phase"], &listed[0]["chat"]), (&json!("before"), &Value::Null));
    restore(server, project_id, &listed[0], Some("budget.csv"), 204).await;
    assert_eq!(fs::read_to_string(project.join("budget.csv")).unwrap(), "rewritten by a script\n");

    fs::OpenOptions::new().write(true).open(project.join("budget.csv")).unwrap().set_len(60 * 1024 * 1024).unwrap();
    restore(server, project_id, &listed[1], Some("budget.csv"), 409).await;
    assert_eq!(fs::metadata(project.join("budget.csv")).unwrap().len(), 60 * 1024 * 1024);
}

async fn protection(server: &Server, id: &str) -> Value {
    let url = format!("http://127.0.0.1:{}/api/projects/{id}/snapshots/status?details=true", server.port);
    serde_json::from_str(&reqwest::get(url).await.unwrap().text().await.unwrap()).unwrap()
}

#[tokio::test]
async fn git_supplies_committed_bytes_while_local_changes_share_the_copy_budget() {
    let server = Server::with_config("snapshot-git", &format!("{CONFIG}\n[storage]\nsnapshot_max_mib = 1\n")).await;
    let project = common::init(server.root.path(), "project");
    let original = vec![42; 2 * 1024 * 1024];
    fs::write(project.join("budget.csv"), &original).unwrap();
    fs::write(project.join("staged.txt"), "old").unwrap();
    fs::write(project.join("dirty.txt"), "old").unwrap();
    git(&project, &["add", "."]);
    git(&project, &["commit", "-qm", "Original"]);
    fs::write(project.join("staged.txt"), "staged").unwrap();
    git(&project, &["add", "staged.txt"]);
    fs::write(project.join("dirty.txt"), "dirty").unwrap();
    fs::write(project.join("untracked.txt"), "new").unwrap();
    fs::write(project.join("a.bin"), vec![1; 800 * 1024]).unwrap();
    fs::write(project.join("z.bin"), vec![2; 500 * 1024]).unwrap();
    fs::File::create(project.join("summary.md")).unwrap().set_len(1024 * 1024).unwrap();
    let (_, id, _, notice) = turn(&server, &project).await;
    assert_eq!(notice, None);
    let listed = snapshots(&server, &id, "budget.csv", 2).await;
    let status = protection(&server, &id).await;
    assert_eq!(status["files"], json!([
        {"path":"a.bin","reason":"budget"}, {"path":"summary.md","reason":"before-turn"}
    ]));
    let dir = server.root.path().join("data/snapshots").join(&id);
    let manifest: Value = serde_json::from_slice(&fs::read(dir.join("00000001.json")).unwrap()).unwrap();
    let find = |path| manifest["files"].as_array().unwrap().iter().find(|f| f["path"] == path).unwrap();
    assert_eq!(find("budget.csv")["state"], "git");
    for path in ["staged.txt", "dirty.txt", "untracked.txt", "z.bin"] {
        let file = find(path);
        let hash = file["hash"].as_str().unwrap();
        assert_eq!(fs::read(dir.join("contents").join(&hash[..2]).join(hash)).unwrap(), fs::read(project.join(path)).unwrap());
    }
    git(&project, &["add", "budget.csv"]);
    git(&project, &["commit", "-qm", "Changed"]);
    restore(&server, &id, &listed[1], None, 204).await;
    assert_eq!(fs::read_to_string(project.join("summary.md")).unwrap(), "# Summary\n");
    restore(&server, &id, &listed[0], Some("budget.csv"), 409).await;
    assert_eq!(fs::read(project.join("budget.csv")).unwrap(), original);
}

#[tokio::test]
async fn skipping_a_snapshot_leaves_no_copies_and_warns_the_project() {
    for (limit, reason) in [("min_free_gib = 1000000", "disk space"), ("snapshot_history_max_mib = 0", "storage budget")] {
        let server = Server::with_config("snapshot-limit", &format!("{CONFIG}\n[storage]\n{limit}\n")).await;
        let project = server.root.path().join("project");
        fs::create_dir(&project).unwrap();
        for name in ["a.bin", "b.bin"] {
            fs::File::create(project.join(name)).unwrap().set_len(600 * 1024).unwrap();
        }
        let (_, id, _, notice) = turn(&server, &project).await;
        assert!(!server.root.path().join("data/snapshots").join(&id).exists());
        assert_eq!(notice, None);
        let status = protection(&server, &id).await;
        assert!(status["error"].as_str().unwrap().contains(reason), "{status}");
        assert_eq!(fs::read_to_string(project.join("budget.csv")).unwrap(), "rewritten by a script\n");
    }
}

#[tokio::test]
async fn cleanup_expires_closed_projects_and_reclaims_history_across_projects() {
    let mut server = Server::with_prepared_root("snapshot-history", vec![], |root| {
        fs::write(root.join("config.toml"), format!("{CONFIG}\n[storage]\nsnapshot_history_max_mib = 1\n")).unwrap();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
        for (project, at) in [("aaaaaaaaaaaa", 1), ("bbbbbbbbbbbb", now)] {
            let dir = root.join("data/snapshots").join(project);
            let hash = "ab".repeat(32);
            fs::create_dir_all(dir.join("contents/ab")).unwrap();
            fs::write(dir.join("contents/ab").join(&hash), vec![1; 384 * 1024]).unwrap();
            let snapshot = json!({ "id": 1, "project": project, "at": at, "phase": "before", "files": [
                {"path": "old", "state": "content", "hash": hash, "size": 384 * 1024, "modified": 1}
            ] });
            fs::write(dir.join("00000001.json"), snapshot.to_string()).unwrap();
        }
    }).await;
    let root = server.root.path();
    let history = root.join("data/snapshots");
    let old = history.join("aaaaaaaaaaaa");
    let recent = history.join("bbbbbbbbbbbb");
    let copy = Path::new("contents/ab").join("ab".repeat(32));
    timeout(Duration::from_secs(10), async {
        while old.join(&copy).exists() { sleep(Duration::from_millis(20)).await; }
    }).await.unwrap();
    assert!(!old.join("00000001.json").exists());
    assert!(recent.join(&copy).exists());

    let project = root.join("project");
    fs::create_dir(&project).unwrap();
    let original = vec![2; 720 * 1024];
    fs::write(project.join("budget.csv"), &original).unwrap();
    fs::write(project.join("duplicate.csv"), &original).unwrap();
    let (_, id, _, notice) = turn(&server, &project).await;
    assert_eq!(notice, None);
    let listed = snapshots(&server, &id, "budget.csv", 2).await;
    assert!(!recent.join(&copy).exists());
    restore(&server, &id, &listed[1], Some("budget.csv"), 204).await;
    assert_eq!(fs::read(project.join("budget.csv")).unwrap(), original);

    server.stop().await;
    let dir = history.join(&id);
    for name in ["00000001.json", "00000002.json"] {
        let path = dir.join(name);
        let mut snapshot: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        snapshot["at"] = json!(1);
        fs::write(path, snapshot.to_string()).unwrap();
    }
    server.restart().await;
    timeout(Duration::from_secs(10), async {
        while dir.join("00000001.json").exists() { sleep(Duration::from_millis(20)).await; }
    }).await.unwrap();
    fs::write(project.join("duplicate.csv"), "new").unwrap();
    let extra = project.join("extra.bin");
    fs::write(&extra, vec![3; 512 * 1024]).unwrap();
    restore(&server, &id, &listed[0], Some("duplicate.csv"), 507).await;
    assert_eq!(fs::read(project.join("duplicate.csv")).unwrap(), b"new");
    fs::remove_file(extra).unwrap();
    restore(&server, &id, &listed[0], Some("duplicate.csv"), 204).await;
    assert_eq!(fs::read(project.join("duplicate.csv")).unwrap(), original);
}

#[tokio::test]
async fn a_failed_snapshot_discards_new_copies_but_keeps_shared_ones() {
    check_rollback(false).await;
    check_rollback(true).await;
}

async fn check_rollback(fail_worker: bool) {
    let server = Server::with_config("snapshot-rollback", CONFIG).await;
    let project = server.root.path().join("project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("budget.csv"), "original\n").unwrap();
    let (mut socket, id, chat, _) = turn(&server, &project).await;
    let listed = snapshots(&server, &id, "budget.csv", 2).await;
    let store = server.root.path().join("data/snapshots").join(&id);
    let copies = || {
        let mut paths = BTreeSet::new();
        entries(&store, &store.join("contents"), &mut paths);
        paths.retain(|path| store.join(path).is_file());
        paths
    };
    let before = copies();
    fs::write(project.join("shared.csv"), "original\n").unwrap();
    let manifest = store.join("00000003.json");
    let last = "block this content";
    let shard = store.join("contents").join(format!("{:02x}", Sha256::digest(last)[0]));
    if fail_worker {
        for i in 0..64 {
            fs::write(project.join(format!("{i}.csv")), i.to_string()).unwrap();
        }
        fs::write(project.join("last.csv"), last).unwrap();
        fs::write(&shard, "").unwrap();
    } else {
        fs::write(project.join("new.csv"), "unique\n").unwrap();
        fs::create_dir(&manifest).unwrap();
    }
    control(&mut socket, json!({ "type": "chat.send", "chatId": chat, "text": "Add notes." })).await;
    timeout(Duration::from_secs(10), async {
        while next_control(&mut socket, "chat.status").await["status"] != "working" {}
        while next_control(&mut socket, "chat.status").await["status"] != "done" {}
    }).await.unwrap();
    assert!(protection(&server, &id).await["error"].is_string());
    if fail_worker { fs::remove_file(shard).unwrap(); } else { fs::remove_dir(manifest).unwrap(); }
    assert_eq!(copies(), before);
    restore(&server, &id, &listed[1], Some("budget.csv"), 204).await;
    assert_eq!(fs::read_to_string(project.join("budget.csv")).unwrap(), "original\n");
}

#[tokio::test]
async fn a_project_containing_the_home_directory_does_not_snapshot_the_entire_account() {
    let server = Server::with_config("snapshots-home", CONFIG).await;
    for project in [server.root.path().join("home"), server.root.path().to_owned()] {
        fs::write(project.join("budget.csv"), "original\n").unwrap();
        let (_, project_id, _, _) = turn(&server, &project).await;
        assert_eq!(fs::read_to_string(project.join("budget.csv")).unwrap(), "rewritten by a script\n");
        assert!(!server.root.path().join("data/snapshots").join(&project_id).exists());
        restore(&server, &project_id, &json!({ "id": 1 }), Some("budget.csv"), 409).await;
    }
}

#[tokio::test]
async fn restoring_the_project_to_before_a_turn_undoes_later_turns_and_can_itself_be_undone() {
    let server = Server::with_config("snapshots-project", &format!("{CONFIG}\n[storage]\nsnapshot_max_mib = 1\n")).await;
    let project = server.root.path().join("home/project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("budget.csv"), "original\n").unwrap();
    let (mut socket, project_id, chat_id, _) = turn(&server, &project).await;
    snapshots(&server, &project_id, "budget.csv", 2).await;
    control(&mut socket, json!({ "type": "chat.send", "chatId": chat_id, "text": "Add notes." })).await;
    let listed = snapshots(&server, &project_id, "budget.csv", 3).await;
    assert_eq!(fs::read_to_string(project.join("notes.md")).unwrap(), "# Notes\n");
    fs::write(project.join("mine.txt"), "mine\n").unwrap();

    let extra = project.join("extra.bin");
    fs::File::create(&extra).unwrap().set_len(1024 * 1024).unwrap();
    restore(&server, &project_id, &listed[2], None, 204).await;
    assert_eq!(fs::read_to_string(project.join("budget.csv")).unwrap(), "original\n");
    assert!(!project.join("notes.md").exists() && !project.join("summary.md").exists());
    assert_eq!(fs::read_to_string(project.join("mine.txt")).unwrap(), "mine\n");

    let listed = snapshots(&server, &project_id, "budget.csv", 5).await;
    let undo = listed.iter().find(|snapshot| snapshot["phase"] == "before" && snapshot["chat"].is_null()).unwrap();
    assert_eq!(protection(&server, &project_id).await["files"], json!([{"path":"extra.bin","reason":"budget"}]));
    restore(&server, &project_id, undo, None, 204).await;
    assert_eq!(fs::read_to_string(project.join("budget.csv")).unwrap(), "rewritten again\n");
    assert_eq!(fs::read_to_string(project.join("notes.md")).unwrap(), "# Notes\n");
}

#[tokio::test]
async fn a_turn_restores_script_edits_and_lists_oversize_files_in_the_project() {
    let server = Server::with_config("snapshots-outside", CONFIG).await;
    let project = server.root.path().join("project");
    fs::create_dir_all(project.join("receipts")).unwrap();
    fs::write(project.join("budget.csv"), "original\n").unwrap();
    fs::write(project.join("receipts/march.txt"), "taxi\n").unwrap();
    fs::File::create(project.join("recording.mov")).unwrap().set_len(60 * 1024 * 1024).unwrap();
    fs::File::create(project.join("archive.zip")).unwrap().set_len(60 * 1024 * 1024).unwrap();
    let mut before = BTreeSet::new();
    entries(&project, &project, &mut before);
    let (_, project_id, chat_id, notice) = turn(&server, &project).await;
    assert_eq!(notice, None);
    snapshots(&server, &project_id, "budget.csv", 2).await;
    assert_eq!(protection(&server, &project_id).await["files"], json!([
        {"path":"archive.zip","reason":"too-large"}, {"path":"recording.mov","reason":"too-large"}
    ]));

    let store = server.root.path().join("data/snapshots").join(&project_id);
    let mut found = BTreeSet::new();
    entries(&project, &project, &mut found);
    before.insert("summary.md".to_owned());
    assert_eq!(found, before);

    let read = |name: &str| serde_json::from_slice::<Value>(&fs::read(store.join(name)).unwrap()).unwrap();
    let files = |snapshot: &Value| snapshot["files"].as_array().unwrap().iter().map(|file| (file["path"].as_str().unwrap().to_owned(), file["state"].as_str().unwrap().to_owned())).collect::<Vec<_>>();
    let (first, second) = (read("00000001.json"), read("00000002.json"));
    assert_eq!((&first["phase"], &second["phase"]), (&json!("before"), &json!("after")));
    assert_eq!(files(&first), [("archive.zip".into(), "skipped".into()), ("budget.csv".into(), "content".into()), ("receipts/march.txt".into(), "content".into()), ("recording.mov".into(), "skipped".into())]);
    assert_eq!(first["files"][3]["reason"], "too-large");
    assert_eq!(files(&second), [("budget.csv".into(), "content".into()), ("recording.mov".into(), "skipped".into()), ("summary.md".into(), "content".into())]);
    let mut kept = BTreeSet::new();
    entries(&store, &store.join("contents"), &mut kept);
    let copied: u64 = kept.iter().map(|path| fs::metadata(store.join(path)).unwrap()).filter(fs::Metadata::is_file).map(|metadata| metadata.len()).sum();
    assert!(copied < 1024, "the store holds {copied} bytes: {kept:?}");

    restore_script_edit(&server, &project, &project_id, &chat_id).await;
}

#[tokio::test]
async fn a_turn_ends_its_snapshot_pair_in_the_checkout_that_began_it() {
    let (mut server, mut socket, repo, project, chat, external) = crate::chat_move::tour("snapshot-move").await;
    control(&mut socket, json!({ "type": "chat.send", "chatId": chat["id"], "text": "Tour" })).await;
    let destination = timeout(Duration::from_secs(15), async {
        for _ in 0..2 { next_control(&mut socket, "chat.relocated").await; }
        next_control(&mut socket, "chat.relocated").await["chat"]["owner"]["project"].as_str().unwrap().to_owned()
    }).await.unwrap();
    assert_ne!(project, destination);
    let staged = crate::chat_move::stage(&server, &repo, chat["id"].as_str().unwrap());
    assert_eq!(staged["structuredContent"]["cwd"], json!(external), "{staged}");
    fs::write(repo.join("tracked.txt"), "changed").unwrap();
    fs::write(external.join("tracked.txt"), "outside").unwrap();
    fs::write(server.root.path().join("opencode/finish"), "").unwrap();
    let pair = snapshots(&server, &project, "tracked.txt", 2).await;
    assert_eq!((&pair[0]["phase"], &pair[1]["phase"]), (&json!("after"), &json!("before")));
    let turns = format!("http://127.0.0.1:{}/api/projects/{destination}/snapshots/turns?chat={}", server.port, chat["id"].as_str().unwrap());
    assert_eq!(reqwest::get(turns).await.unwrap().text().await.unwrap(), "[]");
    restore(&server, &project, &pair[1], Some("tracked.txt"), 204).await;
    assert_eq!(fs::read_to_string(external.join("tracked.txt")).unwrap(), "outside");
    server.restart().await;
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "reconnected" })).await;
    let hello = next_control(&mut socket, "hello").await;
    let reopened = &hello["chats"][0];
    assert_eq!(hello["chats"].as_array().unwrap().len(), 1);
    assert_eq!((&reopened["id"], &reopened["created"]), (&chat["id"], &chat["created"]));
    assert_eq!((&reopened["owner"]["project"], &reopened["cwd"]), (&json!(destination), &json!(external)));
}
