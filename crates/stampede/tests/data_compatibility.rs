use crate::common::{Server, close_chat, control, git, init, next_control};

use std::{fs, path::Path, process::Command, time::{Duration, SystemTime}};

use serde_json::{Value, json};
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

#[tokio::test]
async fn reads_a_host_from_before_the_first_release() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/hosts/pre-release");
    let server = Server::with_prepared_root("pre-release-", vec![], |root| {
        let repo = init(root, "project");
        fs::create_dir_all(root.join("data/epics")).unwrap();
        fs::copy(fixture.join("config.toml"), root.join("config.toml")).unwrap();
        let encoded = |path: &Path| {
            let json = serde_json::to_string(path).unwrap();
            json[1..json.len()-1].to_owned()
        };
        for file in ["data/projects.json", "data/epics/example.jsonl"] {
            let content = fs::read_to_string(fixture.join(file)).unwrap();
            fs::write(root.join(file), content.replace("PROJECT_PATH/.git", &encoded(&repo.join(".git"))).replace("PROJECT_PATH", &encoded(&repo))).unwrap();
        }
    }).await;

    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "projects.list" })).await;
    let listed = timeout(Duration::from_secs(10), next_control(&mut socket, "projects.changed")).await.unwrap();
    assert_eq!(listed["projects"], json!([{ "id": "0123456789ab", "path": stampede::paths::canonicalize(server.root.path().join("project")).unwrap() }]));

    control(&mut socket, json!({ "type": "epics.subscribe", "projectId": "0123456789ab" })).await;
    let listed = timeout(Duration::from_secs(10), next_control(&mut socket, "epics.changed")).await.unwrap();
    let epic = &listed["epics"][0];
    assert_eq!(epic["slug"], "example");
    assert_eq!(epic["tickets"][0]["notes"], json!([{ "author": "user", "text": "Example Note", "at": 1710000000003u64 }]));
    assert_eq!(epic["run"]["paused"], json!({ "reason": "user" }));

    let response = reqwest::get(format!("http://127.0.0.1:{}/api/rigs", server.port)).await.unwrap().error_for_status().unwrap();
    let rigs: Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
    assert_eq!(rigs, json!([{ "name": "Example Rig", "agent": "codex" }]));
}

#[tokio::test]
async fn a_direct_update_keeps_identity_history_and_cloud_records() {
    const HOST: &str = "fedcba9876543210fedcba9876543210";
    let record = json!([{ "id": "stampede-fedcba98-a1b2c3", "service": "sprite", "parent": "feedfacecafe", "branch": "topic/cloud", "existing": false,
        "project": "c0ffeec0ffee", "path": "/home/sprite/project", "setup": "ready", "tip": "0123456789abcdef0123456789abcdef01234567", "in_sync": false }]).to_string();
    let config = "fly_organization = \"legacy-org\"\n[[rig]]\nname = \"claude\"\nagent = \"claude-code\"\ncommand = \"claude\"\nenv = { STAMPEDE_FAKE_FIXTURE = \"simple-turn\" }\n";
    let mut server = Server::with_prepared_root("direct-update-", vec![], |root| {
        fs::write(root.join("config.toml"), config).unwrap();
        fs::create_dir_all(root.join("data")).unwrap();
        fs::write(root.join("data/host-id"), HOST).unwrap();
        fs::write(root.join("data/cloud-hosts.json"), &record).unwrap();
        let repo = init(root, "project");
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "Initial commit"]);
        git(&repo, &["branch", "rescued"]);
        for dir in ["notes", "notes.state"] { fs::create_dir_all(repo.join(".stampede/artifacts").join(dir)).unwrap(); }
        fs::write(repo.join(".stampede/artifacts/notes/index.html"), "<title>Notes</title>").unwrap();
        fs::write(repo.join(".stampede/artifacts/notes.state/Stampede-fedcba.json"), "{}").unwrap();
        fs::create_dir_all(root.join("home/.claude/projects/-legacy")).unwrap();
        fs::write(root.join("home/.claude/settings.json"), r#"{"cleanupPeriodDays":2}"#).unwrap();
    }).await;
    let root = server.root.path().to_owned();
    let repo = stampede::paths::canonicalize(root.join("project")).unwrap();
    let refs = || Command::new("git").arg("-C").arg(&repo).arg("for-each-ref").output().unwrap().stdout;
    let local_refs = refs();
    let transcript = root.join("home/.claude/projects/-legacy/a7e1c2d4-0b3f-4e5a-9c6d-8f7e1a2b3c4d.jsonl");
    fs::write(&transcript, [
        json!({ "type": "user", "uuid": "prompt", "parentUuid": null, "cwd": repo, "message": { "role": "user", "content": "Where is the walrus?" } }),
        json!({ "type": "assistant", "uuid": "reply", "parentUuid": "prompt", "cwd": repo, "message": { "role": "assistant", "id": "reply", "content": [{ "type": "text", "text": "The walrus sleeps." }] } }),
    ].map(|entry| entry.to_string()).join("\n") + "\n").unwrap();
    fs::File::options().write(true).open(&transcript).unwrap().set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_500_000_000)).unwrap();

    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
    next_control(&mut socket, "hello").await;
    control(&mut socket, json!({ "type": "project.open", "path": repo })).await;
    let project = next_control(&mut socket, "project.opened").await["projectId"].clone();
    search(&mut socket, &project, |results| results.len() == 1).await;
    fs::remove_file(&transcript).unwrap();
    search(&mut socket, &project, |results| results.first().is_some_and(|result| result["ended"] == "aged")).await;
    server.stop().await;
    let archive = rusqlite::Connection::open(root.join("data/sessions/archive.sqlite")).unwrap();
    assert_eq!(archive.execute("UPDATE sessions SET ended = 'cloud'", []).unwrap(), 1);
    drop(archive);

    for _ in 0..2 {
        fs::remove_file(root.join("data/sessions/index.sqlite")).unwrap();
        server.restart().await;
        let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
        control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
        next_control(&mut socket, "hello").await;
        let found = search(&mut socket, &project, |results| results.first().is_some_and(|result| result["ended"] == "cloud")).await;
        control(&mut socket, json!({ "type": "chat.open", "projectId": project, "key": found[0]["key"] })).await;
        let ended = next_control(&mut socket, "chat.created").await["chat"].clone();
        assert_eq!(ended["ended"], "cloud");
        control(&mut socket, json!({ "type": "chat.attach", "chatId": ended["id"] })).await;
        assert!(next_control(&mut socket, "chat.items").await["items"].as_array().unwrap().iter().any(|item| item["text"] == "Where is the walrus?"));
        control(&mut socket, json!({ "type": "chat.fork", "chatId": ended["id"] })).await;
        next_control(&mut socket, "chat.fork.error").await;
        control(&mut socket, json!({ "type": "chat.continue", "chatId": ended["id"], "rig": "claude", "text": "Carry on" })).await;
        let continued = next_control(&mut socket, "chat.created").await["chat"].clone();
        assert_eq!(continued["forkedFrom"], ended["id"]);
        assert!(fs::read_to_string(continued["continuation"].as_str().unwrap()).unwrap().contains("The walrus sleeps."));
        for chat in [&continued, &ended] { close_chat(&mut socket, &root, chat["id"].as_str().unwrap()).await; }
        let artifacts = reqwest::get(format!("http://127.0.0.1:{}/api/projects/{}/artifacts", server.port, project.as_str().unwrap())).await.unwrap().bytes().await.unwrap();
        let artifacts: Value = serde_json::from_slice(&artifacts).unwrap();
        assert_eq!((&artifacts[0]["path"], &artifacts[0]["saved"]), (&json!(".stampede/artifacts/notes"), &json!(true)));
        assert_eq!(fs::read_to_string(root.join("data/host-id")).unwrap(), HOST);
        assert_eq!(refs(), local_refs);
        assert_eq!(fs::read_to_string(root.join("data/cloud-hosts.json")).unwrap(), record);
    }

    server.stop().await;
    assert_eq!(serde_json::to_value(stampede::cloud_records::read(&root.join("data"), &root.join("config.toml"))).unwrap(), json!({
        "organization": { "state": "found", "value": "legacy-org" },
        "hosts": { "state": "found", "value": [{ "id": "stampede-fedcba98-a1b2c3", "service": "sprite", "parent": "feedfacecafe", "project": "c0ffeec0ffee",
            "branch": "topic/cloud", "path": "/home/sprite/project", "tip": "0123456789abcdef0123456789abcdef01234567", "inSync": false }] },
    }));
}

async fn search(socket: &mut WebSocketStream<MaybeTlsStream<TcpStream>>, project: &Value, expected: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    timeout(Duration::from_secs(15), async {
        loop {
            control(socket, json!({ "type": "sessions.search", "searchId": "walrus", "projectId": project, "query": "walrus" })).await;
            let found = next_control(socket, "sessions.found").await;
            if expected(found["results"].as_array().unwrap()) { break found["results"].as_array().unwrap().clone(); }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }).await.expect("unexpected search results")
}
