use crate::common;

use std::{fs, net::TcpListener, process::Stdio, time::Duration};

use common::{View, control, next_control, close_chat, shell_command, shell_prompt};
use serde_json::{Value, json};
use tokio_tungstenite::connect_async;
use tokio::{net::TcpStream, time::{Instant, sleep, timeout}};

#[tokio::test]
async fn replacing_the_running_executable_does_not_prevent_new_terminals() {
    let root = tempfile::tempdir().unwrap();
    let executable = root.path().join(shell_command("stampede", "stampede.exe"));
    let replacement = root.path().join(shell_command("replacement", "replacement.exe"));
    fs::copy(env!("CARGO_BIN_EXE_stampede"), &executable).unwrap();
    fs::copy(&executable, &replacement).unwrap();
    #[cfg(windows)]
    for name in ["conpty.dll", "OpenConsole.exe"] {
        let source = std::path::Path::new(env!("CARGO_BIN_EXE_stampede")).parent().unwrap().join(name);
        fs::copy(source, root.path().join(name)).unwrap();
    }
    let home = root.path().join("home");
    fs::create_dir(&home).unwrap();
    let config = root.path().join("config.toml");
    fs::write(&config, "[[rig]]\nname = 'Antigravity'\nagent = 'antigravity'\nenv = { STAMPEDE_FAKE_FIXTURE = 'simple-turn' }\n").unwrap();
    let log = root.path().join("server.log");
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut server = common::command(&executable, root.path())
        .args(["serve", "--port", &port.to_string(), "--data-dir"])
        .arg(root.path().join("data"))
        .arg("--config")
        .arg(config)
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
    before.settle(shell_prompt).await;
    before.send("exit\r").await;
    #[cfg(windows)]
    fs::rename(&executable, root.path().join("previous.exe")).unwrap();
    fs::rename(replacement, &executable).unwrap();

    let mut after = timeout(Duration::from_secs(5), View::open(port, "after", None))
        .await
        .unwrap_or_else(|_| panic!("terminal creation stalled:\n{}", fs::read_to_string(&log).unwrap()));
    after.settle(shell_prompt).await;
    after.send(shell_command("printf 'created-after-rebuild\\n'\r", "Write-Output created-after-rebuild\r")).await;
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
