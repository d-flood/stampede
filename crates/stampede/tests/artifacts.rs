use crate::common;

use std::{fs, path::Path, time::{Duration, UNIX_EPOCH}};

use common::{Server, chat_turn, close_chat, control, next_control, watching};
use serde_json::{Value, json};
use tokio::{net::TcpStream, time::{sleep, timeout}};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn project(server: &Server, root: &Path) -> String {
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "artifacts" })).await;
    next_control(&mut socket, "hello").await;
    control(&mut socket, json!({ "type": "project.open", "path": root })).await;
    let opened = next_control(&mut socket, "project.opened").await;
    format!("http://127.0.0.1:{}/api/projects/{}", server.port, opened["projectId"].as_str().unwrap())
}

fn artifact(root: &Path, name: &str, html: &str, modified: u64) {
    let dir = root.join(".stampede/artifacts").join(name);
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("index.html");
    fs::write(&file, html).unwrap();
    fs::OpenOptions::new().write(true).open(file).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(modified)).unwrap();
}

async fn get(url: &str) -> Vec<Value> {
    let response = reqwest::get(url).await.unwrap();
    assert_eq!(response.status(), 200);
    serde_json::from_slice(&response.bytes().await.unwrap()).unwrap()
}

#[tokio::test]
async fn artifacts_are_listed_separately_in_plain_projects_with_new_ones_first() {
    let server = Server::start("artifacts-order-").await;
    let root = server.root.path().join("project");
    artifact(&root, "first", "<title>First &amp;  Second</title>", 1000);
    artifact(&root, "second", "<TITLE> Newer\n title </TITLE>", 2000);
    artifact(&root, "ignored.state", "<title>Not an artifact</title>", 3000);
    let api = project(&server, &root).await;
    for query in ["", "?includeIgnored=1"] {
        assert!(get(&format!("{api}/tree{query}")).await.is_empty());
    }
    fs::create_dir(root.join("ordinary")).unwrap();
    fs::write(root.join("ordinary/index.html"), "<title>Ordinary page</title>").unwrap();
    let origin = format!("http://127.0.0.1:{}", server.port);
    let response = reqwest::Client::new().post(format!("{origin}/api/artifacts"))
        .header("origin", &origin).header("content-type", "application/json")
        .body(json!({ "projectId": api.rsplit('/').next().unwrap(), "path": "ordinary" }).to_string())
        .send().await.unwrap();
    assert_eq!(response.status(), 403);
    let url = format!("{api}/artifacts");
    let listed = get(&url).await;
    assert_eq!(listed, [
        json!({ "name": "second", "path": ".stampede/artifacts/second", "title": "Newer title", "modified": 2000000, "saved": false }),
        json!({ "name": "first", "path": ".stampede/artifacts/first", "title": "First & Second", "modified": 1000000, "saved": false }),
    ]);
    let client = reqwest::Client::new();
    let response = client.put(format!("{url}/order")).header("content-type", "application/json")
        .body(json!({ "order": ["first", "second", "missing"] }).to_string()).send().await.unwrap();
    assert_eq!(response.status(), 204);
    artifact(&root, "third", "<title>Third</title>", 4000);
    let listed = get(&url).await;
    assert_eq!(listed.iter().map(|item| item["name"].as_str().unwrap()).collect::<Vec<_>>(), ["third", "first", "second"]);

    let repo = common::init(server.root.path(), "repo");
    artifact(&repo, "first", "<title>First</title>", 1000);
    let api = project(&server, &repo).await;
    assert!(get(&format!("{api}/tree")).await.iter().any(|item| item["name"] == ".stampede" && item["dir"] == true));
}

#[tokio::test]
async fn renaming_an_artifact_moves_its_state_without_overwriting() {
    let server = Server::start("artifacts-rename-").await;
    let root = server.root.path().join("project");
    artifact(&root, "first", "<title>First</title>", 1000);
    artifact(&root, "second", "<title>Second</title>", 2000);
    let dir = root.join(".stampede/artifacts");
    fs::create_dir(dir.join("first.state")).unwrap();
    fs::write(dir.join("first.state/viewer.json"), "{}").unwrap();
    let api = project(&server, &root).await;
    let client = reqwest::Client::new();
    let url = format!("{api}/artifacts/rename");
    for (to, status) in [("second", 409), ("renamed", 200)] {
        let response = client.post(&url).header("content-type", "application/json")
            .body(json!({ "name": "first", "to": to }).to_string()).send().await.unwrap();
        assert_eq!(response.status(), status);
        if status == 200 {
            assert_eq!(serde_json::from_slice::<Value>(&response.bytes().await.unwrap()).unwrap(), json!({ "path": ".stampede/artifacts/renamed" }));
        } else {
            assert!(dir.join("first.state/viewer.json").is_file());
            assert_eq!(fs::read_to_string(dir.join("second/index.html")).unwrap(), "<title>Second</title>");
        }
    }
    assert!(!dir.join("first").exists());
    assert!(!dir.join("first.state").exists());
    assert_eq!(fs::read_to_string(dir.join("renamed/index.html")).unwrap(), "<title>First</title>");
    assert_eq!(fs::read_to_string(dir.join("renamed.state/viewer.json")).unwrap(), "{}");
}

#[tokio::test]
async fn keeping_an_earlier_canvas_copies_it_into_artifacts_without_replacing_one_or_following_a_symlink() {
    let server = Server::start("artifacts-keep-").await;
    let root = server.root.path().join("project");
    fs::create_dir_all(&root).unwrap();
    let api = project(&server, &root).await;
    let canvas = server.root.path().join("data/canvases/0123abcd");
    fs::create_dir_all(&canvas).unwrap();
    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{}/api/canvases/0123abcd/page.html/keep", server.port);
    for (html, path) in [("<p>First</p>", ".stampede/artifacts/page"), ("<p>Edited</p>", ".stampede/artifacts/page-2")] {
        fs::write(canvas.join("page.html"), html).unwrap();
        let response = client.post(&url).header("content-type", "application/json")
            .body(json!({ "projectId": api.rsplit('/').next().unwrap() }).to_string()).send().await.unwrap();
        assert!(response.status().is_success());
        assert_eq!(serde_json::from_slice::<Value>(&response.bytes().await.unwrap()).unwrap(), json!({ "path": path }));
        assert_eq!(fs::read_to_string(root.join(path).join("index.html")).unwrap(), html);
    }
    assert_eq!(fs::read_to_string(root.join(".stampede/artifacts/page/index.html")).unwrap(), "<p>First</p>");
    assert_eq!(fs::read_to_string(canvas.join("page.html")).unwrap(), "<p>Edited</p>");

    #[cfg(unix)]
    {
        let outside = server.root.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::remove_dir_all(root.join(".stampede")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join(".stampede")).unwrap();
        let response = client.post(&url).header("content-type", "application/json")
            .body(json!({ "projectId": api.rsplit('/').next().unwrap() }).to_string()).send().await.unwrap();
        assert_eq!(response.status(), 403);
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    }
}

/// The artifacts once the first is credited to `chat`.
async fn credited(api: &str, chat: &str) -> Vec<Value> {
    timeout(Duration::from_secs(10), async {
        loop {
            let listed = get(&format!("{api}/artifacts")).await;
            if listed.first().is_some_and(|artifact| artifact["chat"]["id"] == chat) { break listed; }
            sleep(Duration::from_millis(50)).await;
        }
    }).await.expect("the artifact was never credited to its Chat")
}

/// Every path the watcher reports in `project` until it reports `path`.
async fn reported(socket: &mut Socket, project: &str, path: &str) -> Vec<String> {
    let mut reported = Vec::new();
    timeout(Duration::from_secs(10), async {
        while !reported.iter().any(|listed| listed == path) {
            let changed = next_control(socket, "fs.changed").await;
            if changed["projectId"] != project { continue; }
            reported.extend(changed["paths"].as_array().unwrap().iter().map(|path| path.as_str().unwrap().to_owned()));
        }
    }).await.unwrap_or_else(|_| panic!("the watcher never reported {path}, only {reported:?}"));
    reported
}

#[tokio::test]
async fn artifacts_a_repository_ignores_are_still_watched_listed_and_credited_to_their_chat() {
    let config = "[[rig]]\nname = \"claude\"\nagent = \"claude-code\"\ncommand = \"claude\"\nenv = { STAMPEDE_FAKE_FIXTURE = \"artifact\" }\n[storage]\nsnapshot_max_mib = 1\n";
    let server = Server::with_config("artifacts-ignored-", config).await;
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "artifacts" })).await;
    next_control(&mut socket, "hello").await;
    for (name, ignored) in [("listed", ".stampede/artifacts\n"), ("wholesale", ".stampede/\n")] {
        let repo = common::init(server.root.path(), name);
        fs::write(repo.join(".gitignore"), ignored).unwrap();
        // Fits the Snapshot size limit only once the turn shrinks the quiz.
        artifact(&repo, "untouched", "<title>Untouched</title>", 500);
        fs::write(repo.join(".stampede/artifacts/untouched/capture.jpg"), vec![1; 800 * 1024]).unwrap();
        control(&mut socket, json!({ "type": "project.open", "path": repo })).await;
        let project_id = next_control(&mut socket, "project.opened").await["projectId"].as_str().unwrap().to_owned();
        watching(&mut socket, &repo).await;

        artifact(&repo, "quiz", &format!("<title>Draft</title>{}", " ".repeat(500 * 1024)), 1000);
        reported(&mut socket, &project_id, ".stampede/artifacts/quiz/index.html").await;
        fs::write(repo.join(".stampede/notes.txt"), "notes").unwrap();
        fs::write(repo.join(".stampede/artifacts/quiz/app.js"), "").unwrap();
        let paths = reported(&mut socket, &project_id, ".stampede/artifacts/quiz/app.js").await;
        assert_eq!(paths.iter().any(|path| path == ".stampede/notes.txt"), name == "listed", "{name}: {paths:?}");

        control(&mut socket, json!({ "type": "chat.create", "projectId": project_id, "rig": "claude" })).await;
        let chat = next_control(&mut socket, "chat.created").await["chat"].clone();
        let chat_id = chat["id"].as_str().unwrap().to_owned();
        control(&mut socket, json!({ "type": "chat.attach", "chatId": chat_id })).await;
        next_control(&mut socket, "chat.items").await;
        chat_turn(&mut socket, &chat_id, &chat["status"], "Make a quiz.").await;

        let api = format!("http://127.0.0.1:{}/api/projects/{project_id}", server.port);
        let listed = credited(&api, &chat_id).await;
        assert_eq!((&listed[0]["title"], &listed[0]["chat"]["session"]["sessionId"]), (&json!("Quiz"), &json!("artifact-session")));
        assert_eq!((&listed[1]["title"], &listed[1]["chat"]), (&json!("Untouched"), &Value::Null));
        let turns = get(&format!("{api}/snapshots/turns?chat={chat_id}")).await;
        assert_eq!(turns.iter().map(|turn| turn["made"].clone()).collect::<Vec<_>>(), [json!([{ "name": "quiz", "path": ".stampede/artifacts/quiz", "title": "Quiz" }])]);

        close_chat(&mut socket, server.root.path(), &chat_id).await;
        assert_eq!(credited(&api, &chat_id).await[0]["chat"]["session"]["sessionId"], "artifact-session");
    }
}
