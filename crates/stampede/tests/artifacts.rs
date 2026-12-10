use crate::common;

use std::{fs, path::Path, time::{Duration, UNIX_EPOCH}};

use common::{Server, control, next_control};
use serde_json::{Value, json};
use tokio_tungstenite::connect_async;

async fn project(server: &Server, root: &Path) -> String {
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "artifacts" })).await;
    next_control(&mut socket, "hello").await;
    control(&mut socket, json!({ "type": "project.open", "path": root })).await;
    let opened = next_control(&mut socket, "project.opened").await;
    format!("http://127.0.0.1:{}/api/projects/{}", server.port, opened["projectId"].as_str().unwrap())
}

fn artifact(root: &Path, name: &str, html: &str, modified: u64) {
    let dir = root.join("Artifacts").join(name);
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
    let url = format!("{api}/artifacts");
    let listed = get(&url).await;
    assert_eq!(listed, [
        json!({ "name": "second", "path": "Artifacts/second", "title": "Newer title", "modified": 2000000, "saved": false }),
        json!({ "name": "first", "path": "Artifacts/first", "title": "First & Second", "modified": 1000000, "saved": false }),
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
    assert!(get(&format!("{api}/tree")).await.iter().any(|item| item["name"] == "Artifacts" && item["dir"] == true));
}

#[tokio::test]
async fn renaming_an_artifact_moves_its_state_without_overwriting() {
    let server = Server::start("artifacts-rename-").await;
    let root = server.root.path().join("project");
    artifact(&root, "first", "<title>First</title>", 1000);
    artifact(&root, "second", "<title>Second</title>", 2000);
    let dir = root.join("Artifacts");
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
            assert_eq!(serde_json::from_slice::<Value>(&response.bytes().await.unwrap()).unwrap(), json!({ "path": "Artifacts/renamed" }));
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
