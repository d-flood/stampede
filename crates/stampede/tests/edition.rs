use crate::common;

use std::{fs, process::Stdio, time::Duration};

use common::{Server, View, control, next_control, shell_command, shell_prompt};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::{io::AsyncWriteExt, net::TcpStream, process::Command, time::{sleep, timeout}};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn connect(port: u16) -> (Socket, Value) {
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{port}/ws")).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "test" })).await;
    let hello = next_control(&mut socket, "hello").await;
    (socket, hello)
}

async fn call_tool(server: &Server, chat: &Value, name: &str, arguments: Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_stampede"))
        .arg("chat-tools").arg("--data-dir").arg(server.root.path().join("data"))
        .arg("--chat-id").arg(chat["id"].as_str().unwrap())
        .stdin(Stdio::piped()).stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
    child.stdin.take().unwrap().write_all(format!("{}\n", json!({
        "id": 1, "method": "tools/call", "params": { "name": name, "arguments": arguments },
    })).as_bytes()).await.unwrap();
    let output = timeout(Duration::from_secs(10), child.wait_with_output()).await.unwrap().unwrap();
    assert!(output.status.success());
    serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].clone()
}

async fn next_text(socket: &mut Socket) -> Value {
    timeout(Duration::from_secs(5), async {
        loop {
            match socket.next().await.unwrap().unwrap() {
                Message::Text(text) => return serde_json::from_str(&text).unwrap(),
                _ => continue,
            }
        }
    }).await.unwrap()
}

#[tokio::test]
async fn work_edition_opens_and_stages_terminals_while_refusing_other_developer_tools() {
    let config = format!(
        "edition = \"work\"\n[[rig]]\nname = \"source\"\nagent = \"{}\"\n",
        shell_command("claude-code", "antigravity"),
    );
    // An installation that served Devices before Work offered Terminals.
    let mut server = Server::with_prepared_root("edition-work-", vec![
        ("STAMPEDE_FAKE_FIXTURE", "simple-turn".into()),
    ], |root| {
        fs::write(root.join("config.toml"), config).unwrap();
        fs::create_dir_all(root.join("data/devices")).unwrap();
    }).await;
    let client = reqwest::Client::new();
    let base = format!("http://127.0.0.1:{}", server.port);

    // Hello offers Terminals without promoting them, and announces them.
    let (mut socket, hello) = connect(server.port).await;
    assert_eq!(hello["host"]["edition"], "work");
    assert_eq!(hello["host"]["tools"], json!(["terminals"]));
    assert_eq!(hello["host"]["launchers"], json!([]));
    assert_eq!(hello["terminalNotice"], true);
    assert_eq!(hello["terminals"], json!([]));

    control(&mut socket, json!({ "type": "project.open", "path": "~" })).await;
    let project_id = next_control(&mut socket, "project.opened").await["projectId"].as_str().unwrap().to_owned();

    // A user can open and type in a Terminal in both a Project and the Drawer.
    let mut opened = Vec::new();
    for owner in [json!({ "projectId": project_id }), json!({ "owner": "drawer" })] {
        let mut request = owner.clone();
        request["type"] = json!("terminal.create");
        control(&mut socket, request).await;
        let terminal = next_control(&mut socket, "terminal.created").await["terminal"].clone();
        assert_eq!(terminal["owner"], if owner["owner"] == "drawer" { json!("drawer") } else { json!({ "project": project_id }) });
        let mut view = View::open(server.port, "observer", terminal["id"].as_str()).await;
        view.settle(shell_prompt).await;
        view.send("echo typed-$(echo here)\r").await;
        view.settle(|text| text.contains("typed-here")).await;
        opened.push(terminal["id"].as_str().unwrap().to_owned());
    }

    // Dev-browser and LSP routes and messages are refused.
    let browser = client.post(format!("{base}/api/browser"))
        .header("content-type", "application/json")
        .body(json!({ "url": "http://127.0.0.1:3000" }).to_string())
        .send().await.unwrap();
    assert_eq!(browser.status(), 403);
    let lsp_log = client.get(format!("{base}/api/lsp/log?projectId={project_id}&language=typescript")).send().await.unwrap();
    assert_eq!(lsp_log.status(), 403);

    // Drain any initial startup broadcasts before asserting LSP messages stay silent.
    control(&mut socket, json!({ "type": "ping" })).await;
    next_control(&mut socket, "pong").await;

    let channel = format!("lsp:{project_id}:typescript");
    control(&mut socket, json!({ "type": "lsp.switch", "projectId": project_id, "on": true })).await;
    control(&mut socket, json!({ "type": "lsp.open", "channel": channel })).await;
    control(&mut socket, json!({ "type": "lsp", "channel": channel, "message": "{}" })).await;
    control(&mut socket, json!({ "type": "lsp.close", "channel": channel })).await;
    control(&mut socket, json!({ "type": "ping" })).await;
    loop {
        let message = next_text(&mut socket).await;
        let kind = message["type"].as_str().unwrap();
        assert!(!kind.starts_with("lsp"), "Work Host sent {message}");
        if kind == "pong" { break; }
    }

    // A fake Agent's staged command still produces a working Terminal on a Work Host.
    control(&mut socket, json!({ "type": "chat.create", "projectId": project_id, "rig": "source" })).await;
    let chat = next_control(&mut socket, "chat.created").await["chat"].clone();
    let command = shell_command("printf 'staged\\n' > result\n", "Set-Content result 'staged'\n");
    let staged = call_tool(&server, &chat, "stage_command", json!({ "command": command })).await;
    assert_eq!(staged["isError"], false, "{staged}");
    let terminal_id = staged["structuredContent"]["terminal_id"].as_str().unwrap().to_owned();
    let refused = call_tool(&server, &chat, "read_terminal", json!({ "terminal_id": opened[0] })).await;
    assert_eq!(refused["isError"], true, "{refused}");

    // Edition changes apply to the running Host.
    let current = client.get(format!("{base}/api/edition")).send().await.unwrap();
    assert_eq!(current.status(), 200);
    assert_eq!(serde_json::from_str::<Value>(&current.text().await.unwrap()).unwrap(), "work");

    let bad = client.put(format!("{base}/api/edition"))
        .header("content-type", "application/json")
        .body(json!("unknown").to_string())
        .send().await.unwrap();
    assert_eq!(bad.status(), 422);

    // Dismissing the announcement on one Device hides it on every Device.
    let (mut observer, _) = connect(server.port).await;
    control(&mut observer, json!({ "type": "terminal.notice.acknowledge" })).await;
    for device in [&mut socket, &mut observer] {
        assert_eq!(next_control(device, "terminal.notice").await["due"], false);
    }

    let updated = client.put(format!("{base}/api/edition"))
        .header("content-type", "application/json")
        .body(json!("stampede").to_string())
        .send().await.unwrap();
    assert_eq!(updated.status(), 200);
    assert_eq!(serde_json::from_str::<Value>(&updated.text().await.unwrap()).unwrap(), "stampede");
    assert!(fs::read_to_string(server.root.path().join("config.toml")).unwrap().contains("edition = \"stampede\""));

    for device in [&mut socket, &mut observer] {
        let changed = next_control(device, "host.changed").await;
        assert_eq!(changed["host"]["edition"], "stampede");
        assert_eq!(changed["host"]["tools"], json!(["terminals", "language-servers", "dev-browser"]));
        assert_eq!(changed["host"]["launchers"], json!(["terminals"]));
    }
    let (mut fresh, hello) = connect(server.port).await;
    assert_eq!(hello["host"]["edition"], "stampede");
    assert_eq!(hello["host"]["tools"], json!(["terminals", "language-servers", "dev-browser"]));
    let lsp_log = client.get(format!("{base}/api/lsp/log?projectId={project_id}&language=typescript")).send().await.unwrap();
    assert_eq!(lsp_log.status(), 200);

    let updated = client.put(format!("{base}/api/edition"))
        .header("content-type", "application/json")
        .body(json!("work").to_string())
        .send().await.unwrap();
    assert_eq!(updated.status(), 200);
    for device in [&mut socket, &mut observer, &mut fresh] {
        let changed = next_control(device, "host.changed").await;
        assert_eq!(changed["host"]["edition"], "work");
        assert_eq!(changed["host"]["tools"], json!(["terminals"]));
        assert_eq!(changed["host"]["launchers"], json!([]));
    }

    // Neither switching Edition nor restarting submits the staged command, ends a Terminal or repeats the announcement.
    server.restart().await;
    let (mut socket, hello) = connect(server.port).await;
    assert_eq!(hello["terminalNotice"], false);
    let listed = |id: &str| hello["terminals"].as_array().unwrap().iter().find(|terminal| terminal["id"] == id).unwrap();
    for id in &opened { assert_eq!(listed(id)["state"], "live"); }
    assert_eq!(listed(&terminal_id)["pending"], command);
    let result = server.root.path().join("home/result");
    assert!(!result.exists());

    let mut view = View::open(server.port, "observer", Some(&terminal_id)).await;
    view.settle(shell_prompt).await;
    drop(view);
    let reviewed = shell_command("printf 'ok\\n' > result\r", "Set-Content -LiteralPath result -Value ok\r");
    control(&mut socket, json!({ "type": "terminal.submit", "terminalId": terminal_id, "text": reviewed })).await;
    timeout(Duration::from_secs(5), async {
        while fs::read_to_string(&result).unwrap_or_default().trim_end() != "ok" {
            sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();
    for id in opened.iter().chain([&terminal_id]) {
        control(&mut socket, json!({ "type": "terminal.close", "terminalId": id })).await;
    }
}
