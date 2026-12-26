use std::{fs, process::Command, time::Duration};
#[cfg(unix)]
use std::{os::unix::fs::PermissionsExt, path::Path};

use serde_json::{Value, json};
use tempfile::TempDir;
#[cfg(unix)]
use tokio::time::sleep;
use tokio::time::timeout;
use tokio_tungstenite::connect_async;

#[cfg(unix)]
use crate::common::chat_turn;
use crate::common::{Server, control, next, next_control};

async fn toolkit(server: &Server) -> Vec<Value> {
    let response = reqwest::get(format!("http://127.0.0.1:{}/api/toolkit", server.port)).await.unwrap();
    serde_json::from_str(&response.text().await.unwrap()).unwrap()
}

/// The Toolkit once no Agent is being set up or updated.
#[cfg(unix)]
async fn settled(server: &Server) -> Vec<Value> {
    timeout(Duration::from_secs(30), async {
        loop {
            let agents = toolkit(server).await;
            if agents.iter().all(|agent| agent["work"]["phase"].is_null()) { return agents; }
            sleep(Duration::from_millis(50)).await;
        }
    }).await.expect("Agent setup never finished")
}

#[tokio::test]
async fn toolkit_reports_agents_installed_only_when_on_the_path() {
    let defaults = || vec![("COPILOT_CLI_PATH", "copilot".into()), ("AGY_CLI_PATH", "agy".into())];
    let present = Server::with_env("toolkit-present-", "", defaults()).await;
    let agents = toolkit(&present).await;
    assert_eq!(agents.len(), 5, "{agents:?}");
    assert!(agents.iter().all(|agent| agent["installed"] == true), "{agents:?}");

    let empty = TempDir::new().unwrap();
    let missing = Server::with_env("toolkit-missing-", "", [defaults(), vec![("PATH", empty.path().into())]].concat()).await;
    let agents = toolkit(&missing).await;
    assert_eq!(agents.len(), 5, "{agents:?}");
    assert!(agents.iter().all(|agent| agent["installed"] == false), "{agents:?}");
}

#[tokio::test]
async fn sign_in_terminal_closes_once_the_agent_reports_signed_in() {
    let server = Server::start("toolkit-sign-in-").await;
    let codex = server.root.path().join("home/.codex");
    fs::create_dir_all(&codex).unwrap();
    fs::write(codex.join("fake-signed-out"), "").unwrap();
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "test" })).await;
    next_control(&mut socket, "hello").await;
    control(&mut socket, json!({ "type": "project.open", "path": "~" })).await;
    let project_id = next_control(&mut socket, "project.opened").await["projectId"].clone();

    control(&mut socket, json!({ "type": "setup.signin", "agent": "codex", "projectId": project_id })).await;
    let terminal = next_control(&mut socket, "terminal.created").await["terminal"].clone();
    assert_eq!(terminal["label"], "Sign in to Codex");
    let mut closed = false;
    let mut signed_in = false;
    timeout(Duration::from_secs(45), async {
        while !closed || !signed_in {
            let message = next(&mut socket).await;
            match message["type"].as_str() {
                Some("terminals.changed") if message["projectId"] == project_id => {
                    closed = !message["terminals"].as_array().unwrap().iter().any(|other| other["id"] == terminal["id"]);
                }
                Some("toolkit.changed") => {
                    let codex = message["agents"].as_array().unwrap().iter().find(|agent| agent["agent"] == "codex").unwrap();
                    assert_eq!(codex["signedIn"], true, "{message}");
                    signed_in = true;
                }
                _ => {}
            }
        }
    }).await.unwrap_or_else(|_| panic!("Terminal closed: {closed}, Toolkit signed in: {signed_in}"));
}

#[cfg(unix)]
#[tokio::test]
async fn work_installs_and_updates_agents_before_sign_in_without_a_project() {
    let bin = TempDir::new().unwrap();
    let agy = bin.path().join("agy");
    fs::write(&agy, r#"#!/bin/sh
case "$*" in
    --version) if test -f "$HOME/updated"; then echo 1.5.30; else echo 1.5.27; fi ;;
    update) echo update >> "$HOME/steps"; if test -f "$HOME/retry"; then : > "$HOME/updated"; fi ;;
    "login --status") test -f "$HOME/signed-in" ;;
    login) test -f "$HOME/updated" && test ! -f "$HOME/cancel" || exit 1; echo login >> "$HOME/steps"; : > "$HOME/signed-in" ;;
    *) exit 1 ;;
esac
"#).unwrap();
    fs::set_permissions(&agy, fs::Permissions::from_mode(0o755)).unwrap();
    let server = Server::with_env("work-setup-", "edition = \"work\"\nupdate_check = false\n", vec![
        ("PATH", bin.path().into()), ("AGY_CLI_PATH", "agy".into())
    ]).await;
    let url = format!("http://127.0.0.1:{}/api/toolkit", server.port);
    let agents = toolkit(&server).await;
    assert_eq!(agents.len(), 3);
    assert_eq!(agents.iter().find(|a| a["agent"] == "antigravity").unwrap()["work"]["required"], true);
    let request = |body: Value| reqwest::Client::new().post(&url).header("Content-Type", "application/json").body(body.to_string()).send();
    let refused = request(json!({"action": "connect", "agent": "copilot"})).await.unwrap();
    assert_eq!(refused.status(), 400);
    request(json!({"action": "update", "agents": ["codex", "antigravity"]})).await.unwrap().error_for_status().unwrap();
    let entries = settled(&server).await;
    assert!(entries.iter().find(|a| a["agent"] == "antigravity").unwrap()["work"]["error"].is_string());
    assert!(entries.iter().find(|a| a["agent"] == "codex").unwrap()["work"]["error"].is_null());
    fs::write(server.root.path().join("home/retry"), "").unwrap();
    for _ in 0..2 {
        request(json!({"action": "connect", "agent": "antigravity"})).await.unwrap().error_for_status().unwrap();
        let entries = settled(&server).await;
        let google = entries.iter().find(|a| a["agent"] == "antigravity").unwrap();
        assert_eq!(google["signedIn"], true, "{google}");
        assert_eq!(google["work"]["required"], false);
        assert_eq!(google["work"]["configured"], true);
    }
    assert_eq!(fs::read_to_string(server.root.path().join("home/steps")).unwrap(), "update\nupdate\nlogin\n");

    let home = server.root.path().join("home");
    fs::remove_file(home.join("signed-in")).unwrap();
    fs::write(home.join("cancel"), "").unwrap();
    request(json!({"action": "connect", "agent": "antigravity"})).await.unwrap().error_for_status().unwrap();
    let entries = settled(&server).await;
    let google = entries.iter().find(|a| a["agent"] == "antigravity").unwrap();
    assert_eq!(google["signedIn"], false);
    assert!(google["work"]["error"].is_string());
    fs::write(home.join("signed-in"), "").unwrap();
    let entries = toolkit(&server).await;
    let google = entries.iter().find(|a| a["agent"] == "antigravity").unwrap();
    assert_eq!(google["signedIn"], true);
    assert!(google["work"]["error"].is_null());

    fake(&home, "claude", 0);
    std::os::unix::fs::symlink("/bin/bash", bin.path().join("bash")).unwrap();
    let curl = bin.path().join("curl");
    fs::write(&curl, r#"#!/bin/sh
echo '/bin/mkdir -p "$HOME/.local/bin" && /bin/mv "$HOME/claude" "$HOME/.local/bin/"'
"#).unwrap();
    fs::set_permissions(curl, fs::Permissions::from_mode(0o755)).unwrap();
    request(json!({"action": "connect", "agent": "claude-code"})).await.unwrap().error_for_status().unwrap();
    let entries = settled(&server).await;
    let claude = entries.iter().find(|a| a["agent"] == "claude-code").unwrap();
    assert_eq!(claude["signedIn"], true, "{claude}");
    assert!(!fs::read_to_string(home.join(".local/bin/calls")).unwrap().contains("auth login"));
}

#[cfg(unix)]
#[tokio::test]
async fn stampede_updates_any_agent_without_requiring_it() {
    let bin = TempDir::new().unwrap();
    for (name, script) in [
        ("agy", r#"#!/bin/sh
case "$*" in
    --version) if test -f "$HOME/updated"; then echo 1.5.30; else echo 1.5.27; fi ;;
    update) while ! test -f "$HOME/finish"; do /bin/sleep 0.05; done; : > "$HOME/updated" ;;
    *) exit 1 ;;
esac
"#),
        ("copilot", "#!/bin/sh\ntest \"$*\" = --version && echo 'GitHub Copilot CLI 1.0.121.'\n"),
    ] {
        fs::write(bin.path().join(name), script).unwrap();
        fs::set_permissions(bin.path().join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
    let gates = TempDir::new().unwrap();
    let fakes = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake");
    let path = std::env::join_paths(std::iter::once(fakes).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))).unwrap();
    let config = format!("update_check = false\n[[rig]]\nname = \"claude\"\nagent = \"claude-code\"\nenv = {{ PATH = {path:?}, STAMPEDE_FAKE_FIXTURE = \"long-turn\", STAMPEDE_FAKE_GATES = {:?} }}\n", gates.path());
    let server = Server::with_env("agent-updates-", &config, vec![
        ("PATH", bin.path().into()), ("AGY_CLI_PATH", "agy".into()), ("COPILOT_CLI_PATH", "copilot".into())
    ]).await;
    let find = |agents: &[Value], agent: &str| agents.iter().find(|a| a["agent"] == agent).unwrap()["work"].clone();
    let agents = toolkit(&server).await;
    assert_eq!(agents.len(), 5);
    assert_eq!(find(&agents, "copilot")["version"], "1.0.121");
    assert_eq!(find(&agents, "antigravity")["update"], "1.5.28");
    assert_eq!(find(&agents, "antigravity")["required"], false);
    let url = format!("http://127.0.0.1:{}/api/toolkit", server.port);
    let request = |body: Value| reqwest::Client::new().post(&url).header("Content-Type", "application/json").body(body.to_string()).send();

    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "test" })).await;
    control(&mut socket, json!({ "type": "project.open", "path": "~" })).await;
    let project_id = next_control(&mut socket, "project.opened").await["projectId"].clone();
    control(&mut socket, json!({ "type": "chat.create", "projectId": project_id, "rig": "claude" })).await;
    let chat = next_control(&mut socket, "chat.created").await["chat"].clone();
    chat_turn(&mut socket, chat["id"].as_str().unwrap(), &chat["status"], "Say hello in exactly three words.").await;
    control(&mut socket, json!({ "type": "chat.send", "chatId": chat["id"], "text": "Count from 1 to 40 in words, one per line, then say Done. No tools." })).await;
    while next_control(&mut socket, "chat.status").await["status"] != "working" {}
    request(json!({"action": "update", "agents": ["antigravity"]})).await.unwrap().error_for_status().unwrap();
    timeout(Duration::from_secs(20), async {
        while find(&toolkit(&server).await, "antigravity")["phase"] != "updating" { sleep(Duration::from_millis(50)).await; }
    }).await.expect("the Agent update waited for a Chat with another Agent");
    let response = request(json!({"action": "update", "agents": ["copilot"]})).await.unwrap();
    let entries: Vec<Value> = serde_json::from_str(&response.text().await.unwrap()).unwrap();
    assert_eq!((&find(&entries, "antigravity")["phase"], &find(&entries, "copilot")["phase"]), (&json!("updating"), &json!("queued")));
    fs::write(server.root.path().join("home/finish"), "").unwrap();
    let entries = settled(&server).await;
    let google = find(&entries, "antigravity");
    assert_eq!(google["version"], "1.5.30", "{google}");
    assert!(google["update"].is_null() && google["error"].is_null(), "{google}");
}

#[cfg(unix)]
#[tokio::test]
async fn agy_code_sign_in_diagnostics_account_switch_and_drawer_escape_hatch() {
    let bin = TempDir::new().unwrap();
    let agy = bin.path().join("agy");
    fs::write(&agy, r#"#!/bin/sh
case "$*" in
    --version) echo 1.6.4 ;;
    "login --status")
        if test -f "$HOME/account"; then
            IFS= read -r who < "$HOME/account"
            printf 'Signed in as %s (Google OAuth).\n' "$who"
            exit 0
        fi
        echo "Error: not signed in; run 'agy login' to sign in" >&2
        exit 1
        ;;
    "login --no-browser")
        echo "Open this URL in a browser to sign in with Google:"
        echo "  https://accounts.google.com/o/oauth2/auth?redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&state=test"
        echo "Paste the authorization code (or full callback URL) and press Enter:"
        IFS= read -r code || { echo "Error: login cancelled: no authorization code was entered" >&2; exit 1; }
        case "$code" in
            alice-code) echo "alice@example.com" > "$HOME/account"; exit 0 ;;
            bob-code) echo "bob@example.com" > "$HOME/account"; exit 0 ;;
            *) echo "Error: token exchange failed: invalid_grant" >&2; exit 1 ;;
        esac
        ;;
    logout)
        echo logout >> "$HOME/ops"
        /bin/rm -f "$HOME/account"
        exit 0
        ;;
    "")
        /bin/sleep 0.5
        exit 0
        ;;
    *) exit 1 ;;
esac
"#).unwrap();
    fs::set_permissions(&agy, fs::Permissions::from_mode(0o755)).unwrap();
    let server = Server::with_env("agy-auth-", "edition = \"work\"\nupdate_check = false\n", vec![
        ("PATH", bin.path().into()), ("AGY_CLI_PATH", "agy".into())
    ]).await;
    let url = format!("http://127.0.0.1:{}/api/toolkit", server.port);
    let post = |body: Value| reqwest::Client::new().post(&url).header("Content-Type", "application/json").body(body.to_string()).send();

    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "test" })).await;
    next_control(&mut socket, "hello").await;

    // 1. Failing code surfaces real stderr summary and errorDetail instead of a generic string.
    post(json!({"action": "signIn", "agent": "antigravity", "remote": true, "mode": "code"})).await.unwrap().error_for_status().unwrap();
    timeout(Duration::from_secs(10), async {
        loop {
            let msg = next_control(&mut socket, "toolkit.changed").await;
            let google = msg["agents"].as_array().unwrap().iter().find(|a| a["agent"] == "antigravity").unwrap();
            if google["work"]["auth"]["kind"] == "pasteCode" {
                assert!(google["work"]["auth"]["url"].as_str().unwrap().contains("accounts.google.com"));
                break;
            }
        }
    }).await.expect("expected pasteCode auth prompt");
    post(json!({"action": "submitCode", "agent": "antigravity", "code": "bad-code"})).await.unwrap().error_for_status().unwrap();
    let entries = settled(&server).await;
    let google = entries.iter().find(|a| a["agent"] == "antigravity").unwrap();
    assert_eq!(google["signedIn"], false, "{google}");
    assert!(google["work"]["error"].as_str().unwrap().contains("invalid_grant"), "{google}");
    assert!(google["work"]["errorDetail"].as_str().unwrap().contains("token exchange failed"), "{google}");

    // 2. Valid code completes terminal-free sign-in and surfaces parsed account identity.
    post(json!({"action": "signIn", "agent": "antigravity", "remote": true, "mode": "code"})).await.unwrap().error_for_status().unwrap();
    timeout(Duration::from_secs(10), async {
        loop {
            let agents = toolkit(&server).await;
            if agents.iter().find(|a| a["agent"] == "antigravity").unwrap()["work"]["auth"]["kind"] == "pasteCode" { break; }
            sleep(Duration::from_millis(30)).await;
        }
    }).await.expect("expected pasteCode prompt for alice");
    post(json!({"action": "submitCode", "agent": "antigravity", "code": "alice-code"})).await.unwrap().error_for_status().unwrap();
    let entries = settled(&server).await;
    let google = entries.iter().find(|a| a["agent"] == "antigravity").unwrap();
    assert_eq!(google["signedIn"], true, "{google}");
    assert_eq!(google["account"]["identity"], "alice@example.com", "{google}");
    assert_eq!(google["account"]["detail"], "Google", "{google}");

    // 3. Switch account logs out and signs into the second account without a Terminal.
    post(json!({"action": "switchAccount", "agent": "antigravity", "remote": true, "mode": "code"})).await.unwrap().error_for_status().unwrap();
    timeout(Duration::from_secs(10), async {
        loop {
            let agents = toolkit(&server).await;
            if agents.iter().find(|a| a["agent"] == "antigravity").unwrap()["work"]["auth"]["kind"] == "pasteCode" { break; }
            sleep(Duration::from_millis(30)).await;
        }
    }).await.expect("expected pasteCode prompt for bob");

    // An install runs while that sign-in waits, says what it is doing, and ends its whole process tree when cancelled.
    std::os::unix::fs::symlink("/bin/bash", bin.path().join("bash")).unwrap();
    let curl = bin.path().join("curl");
    fs::write(&curl, "#!/bin/sh\necho 'echo Downloading Claude Code; /bin/sleep 3; : > \"$HOME/outlived\"'\n").unwrap();
    fs::set_permissions(&curl, fs::Permissions::from_mode(0o755)).unwrap();
    post(json!({"action": "connect", "agent": "claude-code"})).await.unwrap().error_for_status().unwrap();
    let progress = |agents: &[Value]| agents.iter().find(|a| a["agent"] == "claude-code").unwrap()["work"].clone();
    timeout(Duration::from_secs(10), async {
        while progress(&toolkit(&server).await)["progress"] != "Downloading Claude Code" { sleep(Duration::from_millis(30)).await; }
    }).await.expect("the install waited for another Agent's sign-in or hid its progress");
    post(json!({"action": "cancel", "agent": "claude-code"})).await.unwrap().error_for_status().unwrap();
    let agents = timeout(Duration::from_secs(10), async {
        loop {
            let agents = toolkit(&server).await;
            if progress(&agents)["phase"].is_null() { return agents; }
            sleep(Duration::from_millis(30)).await;
        }
    }).await.expect("Cancel did not end the install");
    assert!(progress(&agents)["error"].is_null(), "{agents:?}");
    assert_eq!(agents.iter().find(|a| a["agent"] == "antigravity").unwrap()["work"]["auth"]["kind"], "pasteCode");
    sleep(Duration::from_secs(4)).await;
    assert!(!server.root.path().join("home/outlived").exists());

    post(json!({"action": "submitCode", "agent": "antigravity", "code": "bob-code"})).await.unwrap().error_for_status().unwrap();
    let entries = settled(&server).await;
    let google = entries.iter().find(|a| a["agent"] == "antigravity").unwrap();
    assert_eq!(google["account"]["identity"], "bob@example.com", "{google}");

    // 4. Sign out clears the account cleanly.
    post(json!({"action": "signOut", "agent": "antigravity"})).await.unwrap().error_for_status().unwrap();
    let entries = settled(&server).await;
    let google = entries.iter().find(|a| a["agent"] == "antigravity").unwrap();
    assert_eq!(google["signedIn"], false, "{google}");
    assert!(google["account"].is_null(), "{google}");

    // 5. Escape hatch to Terminal works on Stampede Work even with no open Project (opens in Drawer).
    control(&mut socket, json!({ "type": "setup.terminal", "agent": "antigravity" })).await;
    let terminal = timeout(Duration::from_secs(10), next_control(&mut socket, "terminal.created")).await.expect("expected Drawer terminal")["terminal"].clone();
    assert_eq!(terminal["owner"], "drawer", "{terminal}");
    assert_eq!(terminal["label"], "Google Antigravity account", "{terminal}");
}

#[cfg(unix)]
fn fake(bin: &Path, name: &str, status: u8) {
    let path = bin.join(name);
    fs::write(&path, format!("#!/bin/sh\necho \"{name} $*\" >> \"${{0%/*}}/calls\"\nexit {status}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn install_survives_refused_linger_and_tailscale() {
    let home = TempDir::new().unwrap();
    let bin = home.path().join("bin");
    fs::create_dir(&bin).unwrap();
    #[cfg(not(target_os = "macos"))]
    {
        fake(&bin, "systemctl", 0);
        fake(&bin, "loginctl", 1);
    }
    #[cfg(target_os = "macos")]
    {
        let launchctl = bin.join("launchctl");
        fs::write(
            &launchctl,
            "#!/bin/sh\nif [ \"$1\" = print ]; then exit 113; fi\necho \"launchctl $*\" >> \"${0%/*}/calls\"\nexit 0\n",
        ).unwrap();
        fs::set_permissions(&launchctl, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fake(&bin, "tailscale", 1);
    let output = Command::new(env!("CARGO_BIN_EXE_stampede"))
        .args(["install", "--unit-name", "stampede-install-test", "--port", "4999", "--https-port", "8443"])
        .env("HOME", home.path())
        .env("USER", "stampede-install-test")
        .env("PATH", &bin)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(stderr.contains("run: sudo tailscale set --operator=stampede-install-test && tailscale serve --bg --https=8443 http://127.0.0.1:4999"), "{stderr}");

    #[cfg(not(target_os = "macos"))]
    {
        assert!(stderr.contains("run: sudo loginctl enable-linger stampede-install-test"), "{stderr}");
        let unit = fs::read_to_string(home.path().join(".config/systemd/user/stampede-install-test.service")).unwrap();
        assert!(unit.contains("\nHttpsPort=8443\nAddedLinger=no\n"), "{unit}");
        assert_eq!(fs::read_to_string(bin.join("calls")).unwrap(), [
            "loginctl enable-linger stampede-install-test",
            "systemctl --user daemon-reload",
            "systemctl --user enable --now stampede-install-test",
            "tailscale serve --bg --https=8443 http://127.0.0.1:4999",
            "",
        ].join("\n"));
    }
    #[cfg(target_os = "macos")]
    {
        let plist_path = home.path().join("Library/LaunchAgents/io.github.d-flood.stampede-install-test.plist");
        let plist = fs::read_to_string(&plist_path).unwrap();
        assert!(plist.contains("<key>HttpsPort</key>\n        <integer>8443</integer>"), "{plist}");
        assert!(plist.contains("<key>AbandonProcessGroup</key>\n    <true/>"), "{plist}");
        let domain = format!("gui/{}", nix::unistd::Uid::current());
        assert_eq!(fs::read_to_string(bin.join("calls")).unwrap(), [
            format!("launchctl bootstrap {domain} {}", plist_path.display()),
            "tailscale serve --bg --https=8443 http://127.0.0.1:4999".to_owned(),
            String::new(),
        ].join("\n"));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn tray_requires_a_local_desktop_and_never_blocks_service_installation() {
    let home = TempDir::new().unwrap();
    let bin = home.path().join("bin");
    fs::create_dir(&bin).unwrap();
    fake(&bin, "systemctl", 0);
    fake(&bin, "loginctl", 0);
    let config = home.path().join(".config");
    let login = config.join("autostart/stampede.desktop");
    let watcher = bin.join("busctl");
    fs::write(&watcher, "#!/bin/sh\necho org.kde.StatusNotifierWatcher\n").unwrap();
    fs::set_permissions(&watcher, fs::Permissions::from_mode(0o755)).unwrap();
    let install = |extra: &[&str], session: &[(&str, &str)]| {
        let output = Command::new(env!("CARGO_BIN_EXE_stampede"))
            .env_clear().env("HOME", home.path()).env("USER", "stampede-test")
            .env("PATH", &bin).env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .envs(session.iter().copied()).args(["install", "--local-only"]).args(extra).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert!(config.join("systemd/user/stampede.service").is_file());
    };
    install(&[], &[]);
    assert!(!login.exists());
    for remote in ["SSH_CONNECTION", "WSL_INTEROP"] {
        install(&[], &[("DISPLAY", ":1"), (remote, "1")]);
        assert!(!login.exists());
    }
    let desktop = [("WAYLAND_DISPLAY", "wayland-0")];
    install(&["--work"], &desktop);
    if fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default().to_ascii_lowercase().contains("microsoft") {
        assert!(!login.exists());
        return;
    }
    assert!(fs::read_to_string(&login).unwrap().contains(" tray --login"));
    install(&["--no-tray"], &desktop);
    assert!(!login.exists());
    assert!(fs::read_to_string(config.join("stampede/config.toml")).unwrap().contains("work"));
    fs::remove_file(watcher).unwrap();
    install(&[], &desktop);
    assert!(!login.exists());
}

#[cfg(unix)]
#[test]
fn uninstall_preserves_data_unless_purged() {
    let home = TempDir::new().unwrap();
    let bin = home.path().join("bin");
    let data = home.path().join("custom data");
    let config = home.path().join(".config/stampede");
    fs::create_dir(&bin).unwrap();
    fs::create_dir(&data).unwrap();
    fs::create_dir_all(&config).unwrap();
    fs::write(data.join("session"), "data").unwrap();
    fs::write(config.join("config.toml"), "config").unwrap();
    #[cfg(not(target_os = "macos"))]
    {
        fake(&bin, "systemctl", 0);
        fake(&bin, "loginctl", 0);
    }
    #[cfg(target_os = "macos")]
    {
        let launchctl = bin.join("launchctl");
        fs::write(&launchctl, "#!/bin/sh\nif [ \"$1\" = print ]; then exit 113; fi\nexit 0\n").unwrap();
        fs::set_permissions(&launchctl, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let stampede = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_stampede"))
            .args(args)
            .env("HOME", home.path())
            .env("USER", "stampede-install-test")
            .env("PATH", &bin)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        output
    };

    let install = ["install", "--data-dir", data.to_str().unwrap()];
    let output = stampede(&install);
    assert!(String::from_utf8_lossy(&output.stdout).contains("install Tailscale"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("sudo tailscale"));
    stampede(&["uninstall"]);
    assert_eq!(fs::read_to_string(data.join("session")).unwrap(), "data");
    assert_eq!(fs::read_to_string(config.join("config.toml")).unwrap(), "config");

    stampede(&install);
    stampede(&["uninstall", "--purge"]);
    assert!(!data.exists());
    assert!(!config.exists());
    assert!(Path::new(env!("CARGO_BIN_EXE_stampede")).exists());

    let legacy = home.path().join("legacy $data 100%");
    let default = home.path().join(".local/share/stampede");
    fs::create_dir(&legacy).unwrap();
    fs::create_dir_all(&default).unwrap();
    fs::write(default.join("session"), "data").unwrap();
    #[cfg(not(target_os = "macos"))]
    {
        let escaped = legacy.to_str().unwrap().replace('$', "$$").replace('%', "%%");
        fs::write(home.path().join(".config/systemd/user/stampede.service"), format!(
            "[Service]\nExecStart=\"/usr/bin/stampede\" serve --port 4580 --data-dir \"{escaped}\"\n\n[X-Stampede]\nPort=4580\nHttpsPort=0\nAddedLinger=no\n"
        )).unwrap();
    }
    #[cfg(target_os = "macos")]
    {
        let agents = home.path().join("Library/LaunchAgents");
        fs::create_dir_all(&agents).unwrap();
        fs::write(agents.join("io.github.d-flood.stampede.plist"), format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
             <key>ProgramArguments</key><array><string>/usr/bin/stampede</string><string>serve</string><string>--port</string><string>4580</string><string>--data-dir</string><string>{}</string></array>\
             <key>X-Stampede</key><dict><key>Port</key><integer>4580</integer><key>HttpsPort</key><integer>0</integer></dict>\
             </dict></plist>\n",
            legacy.display()
        )).unwrap();
    }
    stampede(&["uninstall", "--purge"]);
    assert!(!legacy.exists());
    assert_eq!(fs::read_to_string(default.join("session")).unwrap(), "data");
}

#[cfg(windows)]
#[test]
fn install_registers_a_login_task_and_uninstall_removes_it() {
    let root = TempDir::new().unwrap();
    let bin = root.path().join("bin");
    fs::create_dir(&bin).unwrap();
    for program in ["schtasks", "tailscale"] {
        super::common::fake_program(&bin, program);
    }
    let data = root.path().join("data & work");
    let config = root.path().join("custom & config.toml");
    fs::create_dir(&data).unwrap();
    fs::write(&config, "").unwrap();
    let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))).unwrap();
    let stampede = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_stampede"))
            .args(args)
            .args(["--unit-name", "stampede-install-test"])
            .env("USERPROFILE", root.path())
            .env("APPDATA", root.path().join("appdata"))
            .env("LOCALAPPDATA", root.path().join("local"))
            .env("STAMPEDE_FAKE_TASK_ROOT", root.path())
            .env("STAMPEDE_FAKE_TAILSCALE_ROOT", root.path())
            .env("PATH", &path)
            .output().unwrap();
        assert!(output.status.success() || (args == ["status"] && output.status.code() == Some(3)), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap()
    };
    let occupied = std::net::TcpListener::bind(("127.0.0.1", 4580)).unwrap();
    let output = stampede(&["install", "--data-dir", data.to_str().unwrap(), "--config", config.to_str().unwrap()]);
    assert!(output.contains("Using port ") && !output.contains("Local: http://127.0.0.1:4580"), "{output}");
    assert!(output.contains("Using HTTPS port 8444 instead of 8443"), "{output}");
    assert!(output.contains("Tailnet: https://host.example.ts.net:8444"), "{output}");
    let bytes = fs::read(root.path().join("task.xml")).unwrap();
    assert_eq!(bytes[..2], [0xFF, 0xFE], "schtasks reads only UTF-16 task XML");
    let xml = String::from_utf16(&bytes[2..].chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect::<Vec<_>>()).unwrap();
    for setting in ["<LogonTrigger>", "<LogonType>InteractiveToken</LogonType>", "<RunLevel>LeastPrivilege</RunLevel>",
        "<RestartOnFailure>", "<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>", "<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>",
        "<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>", "<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>"] {
        assert!(xml.contains(setting), "{setting} missing: {xml}");
    }
    assert!(!xml.contains("PATH="), "{xml}");
    let marker = xml.split_once("X-Stampede:").unwrap().1.split_once("</Description>").unwrap().0;
    use base64ct::{Base64, Encoding};
    let metadata: serde_json::Value = serde_json::from_slice(&Base64::decode_vec(marker).unwrap()).unwrap();
    assert_eq!(metadata["data_dir"], data.to_str().unwrap());
    assert_eq!(metadata["config"], config.to_str().unwrap());
    assert_eq!(metadata["https_port"], 8444);
    assert_eq!(metadata["program"], env!("CARGO_BIN_EXE_stampede"));
    let local = format!("Local: http://127.0.0.1:{}", metadata["port"]);
    assert!(output.contains(&local), "{output}");
    // Read the installed settings rather than the installer process's arguments.
    assert!(stampede(&["status"]).contains(&local));
    stampede(&["stop"]);
    stampede(&["start"]);
    stampede(&["uninstall"]);
    assert!(!root.path().join("task.xml").exists());
    assert!(!root.path().join("serve.json").exists());
    assert!(data.exists());
    assert!(config.exists());
    drop(occupied);
}
