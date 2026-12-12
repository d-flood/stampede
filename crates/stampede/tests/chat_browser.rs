use crate::common;

use std::{
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use common::{Server, control, next_control, shell_command};
use serde_json::{Value, json};
use tokio::{
    io::AsyncWriteExt,
    net::TcpStream,
    process::Command,
    time::{Instant, sleep, timeout},
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

const STORE_ID: &str = "mfnicocicmmlkpjnaffgihfjhdgjkdjg";
const PROFILE_KEY: &str = "11111111-1111-4111-8111-111111111111";

fn test_path(bin: &Path) -> OsString {
    #[cfg(unix)]
    let fake = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fake");
    #[cfg(windows)]
    let fake = PathBuf::new();
    let existing = env::var_os("PATH").unwrap_or_default();
    let mut paths = vec![bin.to_owned()];
    if !fake.as_os_str().is_empty() {
        paths.push(fake);
    }
    paths.extend(env::split_paths(&existing));
    env::join_paths(paths).unwrap()
}

fn write_fake_browse(bin: &Path, log: &Path) {
    let script = format!(
        r#"import json, sys
from pathlib import Path

log = Path({log:?})
args = sys.argv[1:]

if args[:2] == ['pair', '--list']:
    print('chrome-stampede  Google Chrome on stampede')
    print('  profile    {PROFILE_KEY}')
    print('  paired     just now')
    print('  last seen  just now')
    sys.exit(0)

if args[:1] == ['pair']:
    print('Pairing code: ABCD-EFGH')
    print('Open Extensions -> browse -> Options, enter ABCD-EFGH, then click Connect.')
    sys.exit(0)

if args[:1] == ['mcp']:
    for raw in sys.stdin:
        raw = raw.strip()
        if not raw:
            continue
        req = json.loads(raw)
        method = req.get('method')
        req_id = req.get('id')
        if req_id is None:
            continue
        if method == 'initialize':
            result = {{
                'protocolVersion': '2025-11-25',
                'capabilities': {{'tools': {{}}}},
                'serverInfo': {{'name': 'browse', 'version': '0.1.0'}},
            }}
        elif method == 'tools/list':
            result = {{
                'tools': [{{
                    'name': 'visit',
                    'description': 'Visit a page in the Stampede browser.',
                    'inputSchema': {{
                        'type': 'object',
                        'properties': {{'url': {{'type': 'string'}}, 'wait': {{'type': 'boolean'}}}},
                        'required': ['url'],
                    }},
                }}],
            }}
        elif method == 'tools/call' and req['params']['name'] == 'tabs':
            tabs = {{'tabs': [{{'tab': 1, 'url': 'https://app.example.com/report', 'title': 'Report'}}]}}
            result = {{'content': [{{'type': 'text', 'text': json.dumps(tabs)}}], 'isError': False}}
        elif method == 'tools/call':
            params = req.get('params', {{}})
            with log.open('a', encoding='utf-8') as f:
                f.write(json.dumps({{'args': args, 'name': params.get('name'), 'arguments': params.get('arguments')}}) + '\n')
            result = {{
                'content': [{{'type': 'text', 'text': json.dumps({{'ok': True, 'received': params.get('arguments')}})}}],
                'isError': False,
            }}
        else:
            result = {{}}
        sys.stdout.write(json.dumps({{'jsonrpc': '2.0', 'id': req_id, 'result': result}}) + '\n')
        sys.stdout.flush()
    sys.exit(0)

sys.exit(1)
"#,
        log = log.to_string_lossy(),
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = bin.join("browse");
        fs::write(&path, format!("#!/usr/bin/env python3\n{script}")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    #[cfg(windows)]
    {
        let py = bin.join("browse.py");
        fs::write(&py, script).unwrap();
        fs::write(bin.join("browse.cmd"), "@python \"%~dp0browse.py\" %*\r\n").unwrap();
    }
}

fn write_fake_browser(bin: &Path, log: &Path) {
    let script = format!(
        r#"import json, sys
from pathlib import Path
Path({log:?}).write_text(json.dumps(sys.argv[1:]), encoding='utf-8')
"#,
        log = log.to_string_lossy(),
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = bin.join("google-chrome");
        fs::write(&path, format!("#!/usr/bin/env python3\n{script}")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    #[cfg(windows)]
    {
        let py = bin.join("chrome.py");
        fs::write(&py, script).unwrap();
        fs::write(bin.join("chrome.cmd"), "@python \"%~dp0chrome.py\" %*\r\n").unwrap();
    }
}

fn seed_paired_profile(data_dir: &Path) {
    let default = data_dir.join("browser/profile/Default");
    fs::create_dir_all(default.join("Local Extension Settings").join(STORE_ID)).unwrap();
    fs::write(
        default.join("Preferences"),
        json!({ "extensions": { "settings": { STORE_ID: { "disable_reasons": [] } } } }).to_string(),
    )
    .unwrap();
    fs::write(
        default.join("Local Extension Settings").join(STORE_ID).join("000001.log"),
        format!("\u{1}agentRelayProfile{{\"id\":\"{PROFILE_KEY}\"}}"),
    )
    .unwrap();
}

async fn connect(port: u16) -> Socket {
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{port}/ws")).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "test" })).await;
    next_control(&mut socket, "hello").await;
    socket
}

async fn attach(socket: &mut Socket, chat: &str) {
    control(socket, json!({ "type": "chat.attach", "chatId": chat })).await;
    next_control(socket, "chat.items").await;
}

async fn create(socket: &mut Socket, owner: Value) -> String {
    let mut message = json!({ "type": "chat.create", "rig": "with-browser" });
    message.as_object_mut().unwrap().extend(owner.as_object().unwrap().clone());
    control(socket, message).await;
    let chat = next_control(socket, "chat.created").await["chat"]["id"].as_str().unwrap().to_owned();
    attach(socket, &chat).await;
    chat
}

async fn call(server: &Server, bin: &Path, chat_id: &str, name: &str, arguments: Value) -> tokio::process::Child {
    let mut child = Command::new(env!("CARGO_BIN_EXE_stampede"))
        .arg("chat-tools")
        .arg("--data-dir")
        .arg(server.root.path().join("data"))
        .arg("--chat-id")
        .arg(chat_id)
        .env("PATH", test_path(bin))
        .env("HOME", server.root.path().join("home"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let request = json!({ "id": 1, "method": "tools/call", "params": { "name": name, "arguments": arguments } });
    child.stdin.take().unwrap().write_all(format!("{request}\n").as_bytes()).await.unwrap();
    child
}

async fn result(child: tokio::process::Child) -> Value {
    let output = timeout(Duration::from_secs(15), child.wait_with_output()).await.unwrap().unwrap();
    serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].clone()
}

async fn answer(socket: &mut Socket, chat: &str, request: &Value, answer: Value) {
    control(socket, json!({ "type": "chat.answer", "chatId": chat, "requestId": request["id"], "answer": answer })).await;
}

fn forwarded(log: &Path) -> Vec<String> {
    fs::read_to_string(log).unwrap_or_default().lines().map(|line| serde_json::from_str::<Value>(line).unwrap()["name"].as_str().unwrap().to_owned()).collect()
}

/// A Server with a paired fake Browse, connected and with its home folder open as a Project.
async fn browsing() -> (tempfile::TempDir, PathBuf, Server, Socket, Value) {
    let scratch = tempfile::tempdir().unwrap();
    let bin = scratch.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    write_fake_browse(&bin, &scratch.path().join("browse-calls.jsonl"));
    write_fake_browser(&bin, &scratch.path().join("browser-args.json"));
    let config = format!("[[rig]]\nname = \"with-browser\"\nagent = \"{}\"\n", shell_command("claude-code", "antigravity"));
    let server = Server::with_prepared_root(
        "chat-browser-access-",
        vec![("PATH", test_path(&bin)), ("STAMPEDE_FAKE_FIXTURE", "simple-turn".into())],
        |root| {
            fs::write(root.join("config.toml"), &config).unwrap();
            seed_paired_profile(&root.join("data"));
        },
    )
    .await;
    let mut socket = connect(server.port).await;
    control(&mut socket, json!({ "type": "project.open", "path": "~" })).await;
    let project = next_control(&mut socket, "project.opened").await["projectId"].clone();
    (scratch, bin, server, socket, project)
}

async fn mcp_exchange(server: &Server, bin: &Path, chat_id: &str, requests: &[Value]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_stampede"))
        .arg("chat-tools")
        .arg("--data-dir")
        .arg(server.root.path().join("data"))
        .arg("--chat-id")
        .arg(chat_id)
        .env("PATH", test_path(bin))
        .env("HOME", server.root.path().join("home"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for request in requests {
        stdin.write_all(format!("{request}\n").as_bytes()).await.unwrap();
    }
    drop(stdin);
    let output = timeout(Duration::from_secs(15), child.wait_with_output()).await.unwrap().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[tokio::test]
async fn prefixed_browser_tools_are_listed_and_forwarded_with_their_arguments() {
    let scratch = tempfile::tempdir().unwrap();
    let bin = scratch.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let browse_log = scratch.path().join("browse-calls.jsonl");
    let browser_log = scratch.path().join("browser-args.json");
    write_fake_browse(&bin, &browse_log);
    write_fake_browser(&bin, &browser_log);

    let agent = shell_command("claude-code", "antigravity");
    let config = format!(
        "[[rig]]\nname = \"with-browser\"\nagent = \"{agent}\"\n\n[[rig]]\nname = \"no-browser\"\nagent = \"{agent}\"\ndisabled_tools = [\"browser\"]\n"
    );
    let server = Server::with_prepared_root(
        "chat-browser-",
        vec![
            ("PATH", test_path(&bin)),
            ("STAMPEDE_FAKE_FIXTURE", "simple-turn".into()),
        ],
        |root| {
            fs::write(root.join("config.toml"), &config).unwrap();
            seed_paired_profile(&root.join("data"));
        },
    )
    .await;

    let mut socket = connect(server.port).await;
    control(&mut socket, json!({ "type": "project.open", "path": "~" })).await;
    let project = next_control(&mut socket, "project.opened").await["projectId"].clone();

    control(&mut socket, json!({ "type": "chat.create", "projectId": project, "rig": "with-browser" })).await;
    let chat = next_control(&mut socket, "chat.created").await["chat"]["id"].as_str().unwrap().to_owned();

    let args = json!({ "tab": 1, "wait": true });
    let responses = mcp_exchange(
        &server,
        &bin,
        &chat,
        &[
            json!({ "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-11-25" } }),
            json!({ "id": 2, "method": "tools/list" }),
        ],
    )
    .await;
    attach(&mut socket, &chat).await;
    let visit = call(&server, &bin, &chat, "browser_visit", args.clone()).await;
    let request = next_control(&mut socket, "chat.request").await["request"].clone();
    answer(&mut socket, &chat, &request, json!({ "allow": true, "grant": "act" })).await;
    let visited = result(visit).await;

    assert!(responses[0]["result"]["instructions"].as_str().unwrap().contains("browser_*"));
    let names: Vec<_> = responses[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"browser_visit"), "expected browser_visit in {names:?}");
    assert_eq!(visited["isError"], false, "{visited}");

    let recorded: Value = serde_json::from_str(fs::read_to_string(&browse_log).unwrap().trim()).unwrap();
    assert_eq!(recorded["name"], "visit");
    assert_eq!(recorded["arguments"], args);

    // A Rig that disables `browser` does not see or run browser_ tools.
    control(&mut socket, json!({ "type": "chat.create", "projectId": project, "rig": "no-browser" })).await;
    let disabled_chat = next_control(&mut socket, "chat.created").await["chat"]["id"].as_str().unwrap().to_owned();
    let disabled = mcp_exchange(
        &server,
        &bin,
        &disabled_chat,
        &[
            json!({ "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-11-25" } }),
            json!({ "id": 2, "method": "tools/list" }),
            json!({ "id": 3, "method": "tools/call", "params": { "name": "browser_visit", "arguments": args } }),
        ],
    )
    .await;
    assert!(!disabled[0]["result"]["instructions"].as_str().unwrap().contains("browser_*"));
    let disabled_names: Vec<_> = disabled[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert!(!disabled_names.contains(&"browser_visit"), "{disabled_names:?}");
    assert_eq!(disabled[2]["result"]["isError"], true);
}

#[tokio::test]
async fn opening_stampede_browser_uses_profile_under_host_data_dir() {
    let scratch = tempfile::tempdir().unwrap();
    let bin = scratch.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let browser_log = scratch.path().join("browser-args.json");
    write_fake_browser(&bin, &browser_log);

    write_fake_browse(&bin, &scratch.path().join("browse.log"));
    let server = Server::with_env("chat-browser-open-", "", vec![("PATH", test_path(&bin)), ("OPENCODE_BROWSER_PORT", "19991".into())]).await;
    let client = reqwest::Client::new();
    let response = client
        .post(format!("http://127.0.0.1:{}/api/stampede-browser/open", server.port))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200, "{}", response.text().await.unwrap());
    let body: Value = serde_json::from_slice(&response.bytes().await.unwrap()).unwrap();
    assert_eq!(body["browserOpened"], true);

    async fn launch_args(path: &Path) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(bytes) = fs::read(path)
                && let Ok(args) = serde_json::from_slice(&bytes)
            {
                return args;
            }
            assert!(Instant::now() < deadline, "fake browser was never launched");
            sleep(Duration::from_millis(25)).await;
        }
    }
    let launched = launch_args(&browser_log).await;
    let expected = std::path::absolute(server.root.path().join("data/browser/profile")).unwrap();
    let user_data_flag = format!("--user-data-dir={}", expected.display());
    assert!(
        launched.iter().any(|arg| arg == &user_data_flag),
        "expected {user_data_flag} in {launched:?}"
    );

    fs::remove_file(&browser_log).unwrap();
    fs::create_dir_all(expected.join("Default/Local Extension Settings").join(STORE_ID)).unwrap();
    let pair = client.post(format!("http://127.0.0.1:{}/api/stampede-browser/pair", server.port)).send().await.unwrap();
    let body: Value = serde_json::from_slice(&pair.bytes().await.unwrap()).unwrap();
    assert_eq!(body["code"], "ABCD-EFGH");
    assert_eq!(body["opened"], true);
    let args = launch_args(&browser_log).await;
    assert!(args.contains(&user_data_flag));
    assert!(args.contains(&format!("chrome-extension://{STORE_ID}/welcome.html#code=ABCDEFGH&port=19991")));
}

#[tokio::test]
async fn a_website_is_forwarded_only_once_allowed_for_every_chat_of_its_project() {
    let (scratch, bin, server, mut socket, project) = browsing().await;
    let log = scratch.path().join("browse-calls.jsonl");
    let first = create(&mut socket, json!({ "projectId": project })).await;

    let navigate = call(&server, &bin, &first, "browser_navigate", json!({ "url": "https://www.example.com/" })).await;
    let request = next_control(&mut socket, "chat.request").await["request"].clone();
    assert_eq!((&request["kind"], &request["website"], &request["level"]), (&json!("website"), &json!("example.com"), &json!("read")));
    assert!(forwarded(&log).is_empty());
    answer(&mut socket, &first, &request, json!({ "allow": true, "grant": "read" })).await;
    assert_eq!(result(navigate).await["isError"], false);
    assert_eq!(forwarded(&log), ["navigate"]);

    let next_month = create(&mut socket, json!({ "projectId": project })).await;
    let navigate = call(&server, &bin, &next_month, "browser_navigate", json!({ "url": "https://app.example.com/report" })).await;
    assert_eq!(result(navigate).await["isError"], false);
    assert_eq!(forwarded(&log), ["navigate", "navigate"]);
    assert!(server.root.path().join("data/website-access.json").is_file());
}

#[tokio::test]
async fn a_read_grant_still_asks_before_acting_and_not_now_forwards_nothing() {
    let (scratch, bin, server, mut socket, project) = browsing().await;
    let log = scratch.path().join("browse-calls.jsonl");
    let chat = create(&mut socket, json!({ "projectId": project })).await;
    let navigate = call(&server, &bin, &chat, "browser_navigate", json!({ "url": "https://example.com/" })).await;
    let request = next_control(&mut socket, "chat.request").await["request"].clone();
    answer(&mut socket, &chat, &request, json!({ "allow": true, "grant": "read" })).await;
    assert_eq!(result(navigate).await["isError"], false);

    let click = call(&server, &bin, &chat, "browser_click", json!({ "tab": 1, "ref": "e12", "url": "https://example.com/" })).await;
    let request = next_control(&mut socket, "chat.request").await["request"].clone();
    assert_eq!((&request["website"], &request["level"]), (&json!("app.example.com"), &json!("act")));
    answer(&mut socket, &chat, &request, json!({ "allow": false })).await;
    let refused = result(click).await;
    assert_eq!(refused["isError"], false);
    assert!(refused["content"][0]["text"].as_str().unwrap().contains("did not allow Agents in this Project to act on app.example.com"), "{refused}");
    let host = call(&server, &bin, &chat, "browser_navigate", json!({ "url": format!("http://localhost:{}/", server.port) })).await;
    assert_eq!(result(host).await["isError"], true);
    assert_eq!(forwarded(&log), ["navigate"]);
}

#[tokio::test]
async fn a_drawer_chats_grant_is_its_own() {
    let (scratch, bin, server, mut socket, _) = browsing().await;
    let log = scratch.path().join("browse-calls.jsonl");
    let first = create(&mut socket, json!({ "owner": "drawer" })).await;
    let navigate = call(&server, &bin, &first, "browser_navigate", json!({ "url": "https://example.com/" })).await;
    let request = next_control(&mut socket, "chat.request").await["request"].clone();
    assert_eq!(request["drawer"], true);
    answer(&mut socket, &first, &request, json!({ "allow": true, "grant": "act" })).await;
    assert_eq!(result(navigate).await["isError"], false);

    let other = create(&mut socket, json!({ "owner": "drawer" })).await;
    let navigate = call(&server, &bin, &other, "browser_navigate", json!({ "url": "https://example.com/" })).await;
    let message = next_control(&mut socket, "chat.request").await;
    assert_eq!((&message["chatId"], &message["request"]["website"]), (&json!(other), &json!("example.com")));
    drop(navigate);
    assert_eq!(forwarded(&log), ["navigate"]);
}

#[cfg(unix)]
#[tokio::test]
async fn setup_installs_only_browse_once() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let scratch = tempfile::tempdir().unwrap();
    let bin = scratch.path();
    symlink("/bin/sh", bin.join("sh")).unwrap();
    symlink("/bin/bash", bin.join("bash")).unwrap();
    let curl = bin.join("curl");
    fs::write(&curl, r#"#!/bin/sh
/bin/cat <<'SCRIPT'
echo "$@" >> "$HOME/installs"
/bin/ln -s /bin/sh "$XDG_BIN_HOME/browse"
SCRIPT
"#).unwrap();
    fs::set_permissions(&curl, fs::Permissions::from_mode(0o755)).unwrap();
    let server = Server::with_env("chat-browser-install-", "", vec![
        ("PATH", bin.into()), ("XDG_BIN_HOME", bin.into()), ("OPENCODE_BROWSER_HOME", "".into())
    ]).await;
    let client = reqwest::Client::new();
    for _ in 0..2 {
        let setup = client.post(format!("http://127.0.0.1:{}/api/stampede-browser/setup", server.port)).send().await.unwrap();
        assert_eq!(setup.status(), 200, "{}", setup.text().await.unwrap());
        let body: Value = serde_json::from_slice(&setup.bytes().await.unwrap()).unwrap();
        assert_eq!(body["browseInstalled"], true);
    }
    assert_eq!(fs::read_to_string(server.root.path().join("home/installs")).unwrap(), "--no-setup\n");
}
