use crate::common;

use std::fs;

use common::{Server, View, control, next_control, shell_command, shell_prompt};
use serde_json::{Value, json};
use tokio_tungstenite::connect_async;

#[tokio::test]
async fn a_manually_started_tui_stays_an_ordinary_terminal_across_server_restart() {
    let config = format!("{}[[rig]]\nname = 'Claude'\nagent = 'claude-code'\nenv = {{ RIG_ONLY = 'present' }}\n", shell_command("shell = ['/bin/sh']\n", ""));
    let mut server = Server::with_config("unmanaged", &config).await;
    let mut view = View::open(server.port, "device", None).await;
    view.settle(shell_prompt).await;
    #[cfg(unix)]
    assert_eq!(view.label, "sh — ~");
    view.send(shell_command("sh -c 'printf \"manual-tui:%s:%s\\n\" \"${RIG_ONLY-unset}\" \"${STAMPEDE_HOOK_URL-unset}\"; read -r _'\r",
        "cmd.exe /d /c 'if not defined RIG_ONLY if not defined STAMPEDE_HOOK_URL echo manual-tui:unset:unset& pause >nul'\r")).await;
    view.settle(|text| text.lines().any(|line| line.trim_end() == "manual-tui:unset:unset")).await;

    server.restart().await;
    let mut restored = View::open(server.port, "device", Some(&view.terminal_id)).await;
    restored.settle(|text| text.lines().any(|line| line.trim_end() == "manual-tui:unset:unset")).await;
    let record: Value = serde_json::from_slice(&fs::read(server.root.path().join(format!("data/terminals/{}.json", view.terminal_id))).unwrap()).unwrap();
    for field in ["rig", "agent", "status", "agent_session", "viewed_since_done"] {
        assert!(record.get(field).is_none(), "{field}: {record}");
    }

    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "observer" })).await;
    let hello = next_control(&mut socket, "hello").await;
    let terminal = hello["terminals"].as_array().unwrap().iter().find(|terminal| terminal["id"] == view.terminal_id).unwrap();
    assert!(terminal.get("agent").is_none());
    assert!(terminal.get("status").is_none());
    assert_eq!(next_control(&mut socket, "attention.changed").await["items"], json!([]));

    restored.send("\r").await;
    restored.settle(|text| if cfg!(windows) { shell_prompt(text) } else { text.trim_end().ends_with('$') }).await;
    restored.send(shell_command("printf 'returned-to-shell\\n'\r", "Write-Output returned-to-shell\r")).await;
    restored.settle(|text| text.lines().any(|line| line == "returned-to-shell")).await;
    restored.send("exit\r").await;
}
