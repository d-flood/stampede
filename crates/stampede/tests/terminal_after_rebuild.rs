use crate::common;

use std::{fs, net::TcpListener, process::Stdio, time::Duration};

use common::{View, control, next_control, close_chat};
use serde_json::{Value, json};
use tokio_tungstenite::connect_async;
use tokio::{net::TcpStream, process::Command, time::{Instant, sleep, timeout}};

#[tokio::test]
async fn replacing_the_running_executable_does_not_prevent_new_terminals() {
    let root = tempfile::tempdir().unwrap();
    let executable = root.path().join("stampede");
    let replacement = root.path().join("replacement");
    fs::copy(env!("CARGO_BIN_EXE_stampede"), &executable).unwrap();
    fs::copy(&executable, &replacement).unwrap();
    let home = root.path().join("home");
    fs::create_dir(&home).unwrap();
    let config = root.path().join("config.toml");
    fs::write(&config, format!("[[rig]]\nname = 'Antigravity'\nagent = 'antigravity'\nenv = {{ AGY_CLI_PATH = '{}/tests/fake/agy', STAMPEDE_FAKE_FIXTURE = 'simple-turn' }}\n", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let log = root.path().join("server.log");
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut server = Command::new(&executable)
        .args(["serve", "--port", &port.to_string(), "--data-dir"])
        .arg(root.path().join("data"))
        .arg("--config")
        .arg(config)
        .env("HOME", &home)
        .env("STAMPEDE_TEST_ROOT", root.path())
        .env("PATH", format!("{}/tests/fake:{}", env!("CARGO_MANIFEST_DIR"), std::env::var("PATH").unwrap()))
        .env_remove("CODEX_HOME")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("COPILOT_HOME")
        .env("SHELL", "/bin/bash")
        .env("STAMPEDE_RELEASES_URL", "http://127.0.0.1:9/")
        .stdout(Stdio::null())
        .stderr(fs::File::create(&log).unwrap())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(("127.0.0.1", port)).await.is_err() {
        assert!(Instant::now() < deadline, "the server never listened");
        sleep(Duration::from_millis(50)).await;
    }

    let mut before = View::open(port, "before", None).await;
    before.settle(|text| text.contains('$')).await;
    before.send("exit\r").await;
    fs::rename(replacement, &executable).unwrap();

    let mut after = timeout(Duration::from_secs(5), View::open(port, "after", None))
        .await
        .unwrap_or_else(|_| panic!("terminal creation stalled:\n{}", fs::read_to_string(&log).unwrap()));
    after.settle(|text| text.contains('$')).await;
    after.send("printf 'created-after-rebuild\\n'\r").await;
    after.settle(|text| text.contains("\ncreated-after-rebuild\n")).await;
    after.send("exit\r").await;

    let terminals = root.path().join("data/terminals");
    let deadline = Instant::now() + Duration::from_secs(5);
    while fs::read_dir(&terminals).unwrap().next().is_some() {
        assert!(Instant::now() < deadline, "terminal holders did not exit");
        sleep(Duration::from_millis(50)).await;
    }
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{port}/ws")).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "chat" })).await;
    next_control(&mut socket, "hello").await;
    control(&mut socket, json!({ "type": "project.open", "path": "~" })).await;
    let project = next_control(&mut socket, "project.opened").await["projectId"].clone();
    control(&mut socket, json!({ "type": "chat.create", "projectId": project, "rig": "Antigravity" })).await;
    let chat = next_control(&mut socket, "chat.created").await["chat"]["id"].as_str().unwrap().to_owned();
    let received = root.path().join("agy/received.jsonl");
    let deadline = Instant::now() + Duration::from_secs(10);
    let command = loop {
        if let Some(command) = fs::read_to_string(&received).unwrap_or_default().lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|message| message["method"] == "session/new")
            .and_then(|message| message["params"]["mcpServers"][0]["command"].as_str().map(str::to_owned)) {
            break command;
        }
        assert!(Instant::now() < deadline, "Agent did not receive MCP configuration");
        sleep(Duration::from_millis(50)).await;
    };
    close_chat(&mut socket, root.path(), &chat).await;
    assert!(std::path::Path::new(&command).is_file(), "chat-tools command does not exist: {command}");
    server.kill().await.unwrap();
}
