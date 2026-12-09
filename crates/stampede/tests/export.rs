use crate::common::{Server, control, next_control};

use std::{fs, path::Path};
use serde_json::{Value, json};
use tokio_tungstenite::connect_async;

async fn open(server: &Server) -> String {
    let root = server.root.path().join("project");
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("docs/notes.md"), "# Notes\n").unwrap();
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "export" })).await;
    next_control(&mut socket, "hello").await;
    control(&mut socket, json!({ "type": "project.open", "path": root })).await;
    let opened = next_control(&mut socket, "project.opened").await;
    format!("http://127.0.0.1:{}/api/projects/{}/export", server.port, opened["projectId"].as_str().unwrap())
}

async fn export(api: &str) -> (u16, Value) {
    let response = reqwest::Client::new().post(api)
        .header("content-type", "application/json")
        .body(json!({ "path": "docs/notes.md", "format": "docx", "theme": "unknown" }).to_string())
        .send().await.unwrap();
    let status = response.status().as_u16();
    let body = response.text().await.unwrap();
    (status, serde_json::from_str(&body).unwrap_or_else(|_| panic!("{status}: {body}")))
}

#[tokio::test]
async fn missing_converter_offers_installation_without_creating_a_file() {
    let server = Server::start("export-missing-").await;
    let api = open(&server).await;
    assert_eq!(export(&api).await, (202, json!({ "needs": "converter" })));
    assert_eq!(fs::read_dir(server.root.path().join("project/docs")).unwrap().count(), 1);
}

#[tokio::test]
async fn export_uses_reference_document_and_source_folder_without_overwriting() {
    let server = Server::with_prepared_root("export-installed-", Vec::new(), |root| {
        let pins: toml::Value = toml::from_str(include_str!("../converters.toml")).unwrap();
        let dir = root.join("data/converters/pandoc").join(pins["pandoc"]["version"].as_str().unwrap());
        fs::create_dir_all(&dir).unwrap();
        #[cfg(unix)]
        fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake/pandoc"), dir.join("pandoc")).unwrap();
        #[cfg(windows)]
        crate::common::fake_program(&dir, "pandoc");
    }).await;
    let api = open(&server).await;
    let folder = server.root.path().join("project/docs");
    assert_eq!(export(&api).await, (200, json!({ "path": "docs/notes.docx" })));
    let first = folder.join("notes.docx");
    assert_eq!(fs::canonicalize(Path::new(&fs::read_to_string(&first).unwrap())).unwrap(), fs::canonicalize(&folder).unwrap());
    fs::write(&first, "First export").unwrap();
    assert_eq!(export(&api).await, (200, json!({ "path": "docs/notes-2.docx" })));
    assert!(folder.join("notes-2.docx").is_file());
    assert_eq!(fs::read_to_string(first).unwrap(), "First export");
}
