use crate::common::{Server, control, init, next_control};

use std::{fs, path::Path, time::Duration};

use serde_json::{Value, json};
use tokio::time::timeout;
use tokio_tungstenite::connect_async;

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
