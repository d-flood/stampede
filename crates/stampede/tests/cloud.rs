use std::{env, fs, path::PathBuf, time::Duration};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

use serde_json::{Value, json};
use stampede::cloud::{GIT_SSH, Organization};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::{TcpListener, TcpStream}, process::Command, time::{sleep, timeout}};
#[cfg(unix)]
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::common::{Server, git, init};

#[tokio::test]
async fn ssh_seam() {
    if env::var_os("STAMPEDE_CLOUD_TEST").is_none() {
        let server = Server::start("cloud-").await;
        let url = format!("http://127.0.0.1:{}/api/cloud", server.port);
        let status = || async { serde_json::from_str::<Value>(&reqwest::get(&url).await.unwrap().text().await.unwrap()).unwrap() };
        let choose = |slug: &str| reqwest::Client::new().put(format!("{url}/organization")).header("content-type", "application/json").body(json!(slug).to_string()).send();
        assert_eq!(status().await, json!({"access": "unset", "claudeToken": false}));
        assert_eq!(choose("-oProxyCommand=true").await.unwrap().status(), 400);
        assert_eq!(status().await["access"], "unset");
        let refused = choose("test-org").await.unwrap().text().await.unwrap();
        assert_eq!(serde_json::from_str::<Value>(&refused).unwrap(), json!({"access": "refused", "organization": "test-org", "reason": "Connection to sprites.dev closed by remote host.", "claudeToken": false}));
        fs::write(server.root.path().join("sprite.json"), r#"{"organization":"test-org"}"#).unwrap();
        assert_eq!(status().await, json!({"access": "ready", "organization": "test-org", "claudeToken": false}));

        // Isolate PATH and HOME from the other integration tests running concurrently.
        let result = Command::new(env::current_exe().unwrap())
            .args(["--exact", "cloud::ssh_seam", "--nocapture"])
            .env("STAMPEDE_CLOUD_TEST", "1")
            .env("STAMPEDE_TEST_ROOT", server.root.path())
            .env("HOME", server.root.path().join("home"))
            .env("PATH", format!("{}/tests/fake:{}", env!("CARGO_MANIFEST_DIR"), env::var("PATH").unwrap()))
            .status().await.unwrap();
        assert!(result.success());
        return;
    }

    let root = PathBuf::from(env::var_os("STAMPEDE_TEST_ROOT").unwrap());
    let name = "stampede-test";
    let organization = Organization::new("test-org");
    let sprite = organization.sprite(name);
    assert!(organization.gone(name).await);
    organization.create(name).await.unwrap();
    let listed = organization.list().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, name);
    assert!(!listed[0].created.is_empty());
    assert!(!organization.gone(name).await);

    let input = vec![0, 255, 128, 10].repeat(1024 * 1024);
    let output = sprite.exec(&["sh", "-c", "cat; printf '%s' \"$1\"; exit 7", "sh", "it's \"quoted\" $HOME"], Some(&input)).await.unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert_eq!(output.stdout, [input.as_slice(), b"it's \"quoted\" $HOME"].concat());

    let output = sprite.exec(&["sh", "-c", "printf '%s' \"$HOME\""], None).await.unwrap();
    let home = String::from_utf8(output.stdout).unwrap();
    let home = PathBuf::from(home);
    assert_eq!(home, root.join("sprites").join(name).join("home"));
    let local = root.join("payload");
    fs::write(&local, b"pushed").unwrap();
    let remote = home.join("payload");
    sprite.push(&local, remote.to_str().unwrap()).await.unwrap();
    assert_eq!(sprite.exec(&["cat", remote.to_str().unwrap()], None).await.unwrap().stdout, b"pushed");

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let remote_port = listener.local_addr().unwrap().port();
    let echo = tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            socket.read_to_end(&mut bytes).await.unwrap();
            if bytes.is_empty() { continue; }
            socket.write_all(&bytes).await.unwrap();
            break;
        }
    });
    let forward = sprite.forward(remote_port).await.unwrap();
    let port = forward.port;
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    socket.write_all(b"round trip").await.unwrap();
    socket.shutdown().await.unwrap();
    let mut bytes = Vec::new();
    timeout(Duration::from_secs(5), socket.read_to_end(&mut bytes)).await.unwrap().unwrap();
    assert_eq!(bytes, b"round trip");
    echo.await.unwrap();
    drop(forward);
    timeout(Duration::from_secs(5), async {
        while TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();

    let worktree = home.join("bare repo");
    let bare = worktree.join(".git");
    let bare = bare.to_str().unwrap();
    let output = sprite.exec(&["git", "init", "--bare", bare], None).await.unwrap();
    assert!(output.status.success());
    let repo = init(&root, "repo");
    git(&repo, &["commit", "--allow-empty", "-m", "Initial commit"]);
    git(&repo, &["-c", GIT_SSH, "push", &sprite.git_remote(worktree.to_str().unwrap()), "HEAD:refs/heads/main"]);
    let output = sprite.exec(&["git", "--git-dir", bare, "rev-parse", "refs/heads/main"], None).await.unwrap();
    assert!(output.status.success());
    let tip = Command::new("git").arg("-C").arg(&repo).args(["rev-parse", "HEAD"]).output().await.unwrap();
    assert_eq!(output.stdout, tip.stdout);

    organization.destroy(name).await.unwrap();
    assert!(organization.list().await.unwrap().is_empty());
    assert!(!home.exists());
}

/// Runs a control-plane command as another computer would.
async fn fly(root: &std::path::Path, line: &str) -> std::process::Output {
    Command::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake/ssh")).env("STAMPEDE_TEST_ROOT", root).args(["test-org@sprites.dev", line]).output().await.unwrap()
}

#[tokio::test]
#[cfg(unix)]
async fn a_cloud_worktree_is_created_and_served_on_its_own_host() {
    use crate::common::{View, chat_turn, control, next_control};
    use tokio_tungstenite::connect_async;

    let rigs = "fly_organization = 'test-org'\n\n[[rig]]\nname = 'Claude Code'\nagent = 'claude-code'\nmode = 'auto'\n\n[[rig]]\nname = 'Codex'\nagent = 'codex'\nmode = 'approve-for-me'\n\n[[rig]]\nname = 'OpenCode'\nagent = 'opencode'\n";
    let mut server = Server::with_env("cloud-worktree-", rigs, vec![("STAMPEDE_FAKE_FIXTURE", "simple-turn".into())]).await;
    let root = server.root.path().to_owned();
    fs::write(root.join("sprite.json"), r#"{"organization":"test-org"}"#).unwrap();
    let repo = init(&root, "repo with spaces");
    git(&repo, &["config", "user.name", "Cloud Author"]);
    git(&repo, &["config", "user.email", "cloud@example.invalid"]);
    git(&repo, &["commit", "--allow-empty", "-m", "Without a Cloud Setup"]);
    let setup = |run: &str| {
        fs::create_dir_all(repo.join(".stampede")).unwrap();
        fs::write(repo.join(".stampede/cloud-setup.toml"), format!("carry = [\".env\", \"absent.toml\"]\nrun = {run:?}\n")).unwrap();
        git(&repo, &["add", ".stampede"]);
        git(&repo, &["commit", "-m", "Cloud Setup"]);
    };
    git(&repo, &["switch", "-c", "broken"]);
    setup("test -e fixed || exit 3");
    git(&repo, &["switch", "-"]);
    fs::write(repo.join("committed"), "at the starting commit").unwrap();
    fs::write(repo.join(".gitignore"), ".env\nmarker\nfixed\n").unwrap();
    git(&repo, &["add", "committed", ".gitignore"]);
    setup("test -f .env && printf marked > marker");
    let tip = Command::new("git").arg("-C").arg(&repo).args(["rev-parse", "HEAD"]).output().await.unwrap().stdout;
    fs::write(repo.join("uncommitted"), "not carried").unwrap();
    fs::write(repo.join(".env"), "carried").unwrap();
    let home_ws = format!("ws://127.0.0.1:{}/ws", server.port);
    let (mut socket, _) = connect_async(&home_ws).await.unwrap();
    control(&mut socket, json!({ "type": "project.open", "path": repo })).await;
    let parent = next_control(&mut socket, "project.opened").await["projectId"].clone();
    next_control(&mut socket, "projects.changed").await;
    let home_http = format!("http://127.0.0.1:{}", server.port);
    let request = |branch: &str, from: &str| {
        let url = format!("{home_http}/api/projects/{}/worktrees", parent.as_str().unwrap());
        let body = json!({ "cloud": "sprite", "branch": branch, "from": from }).to_string();
        reqwest::Client::new().post(url).header("content-type", "application/json").body(body).send()
    };
    let create_from = |branch: &str, from: &str| {
        let response = request(branch, from);
        async move {
            let response = response.await.unwrap();
            assert_eq!(response.status(), 200);
            assert_eq!(response.headers()["content-type"], "application/x-ndjson");
            response.text().await.unwrap().lines().map(|line| serde_json::from_str::<Value>(line).unwrap()).collect::<Vec<_>>()
        }
    };
    let create = |branch: &str| create_from(branch, "HEAD");
    let refused = request("bare", "HEAD~1").await.unwrap();
    assert_eq!((refused.status().as_u16(), refused.text().await.unwrap().as_str()), (400, "HEAD~1 has no Cloud Setup. Type /cloud-setup in a Chat to draft one."));
    let listed: Value = serde_json::from_slice(&fly(&root, "sprite list").await.stdout).unwrap();
    assert_eq!(listed["sprites"], json!([]));
    fs::write(root.join("sprite-fail"), "push\nFly refused the upload\n").unwrap();
    assert_eq!(create("refused").await, [json!({"step":"create"}), json!({"step":"install"}), json!({"error":"Fly refused the upload"})]);
    let listed: Value = serde_json::from_slice(&fly(&root, "sprite list").await.stdout).unwrap();
    assert_eq!(listed["sprites"], json!([]));
    control(&mut socket, json!({ "type": "projects.list" })).await;
    assert_eq!(next_control(&mut socket, "projects.changed").await["projects"].as_array().unwrap().len(), 1);
    assert!(!root.join("data/cloud-hosts.json").exists());
    fs::remove_file(root.join("sprite-fail")).unwrap();

    let client = reqwest::Client::new();
    let token_route = format!("{home_http}/api/cloud/claude-token");
    let token = "fake-claude-setup-token";
    assert_eq!(client.put(&token_route).header("content-type", "application/json").body(json!(token).to_string()).send().await.unwrap().status(), 204);
    let cloud_status = reqwest::get(format!("{home_http}/api/cloud")).await.unwrap().text().await.unwrap();
    assert_eq!(serde_json::from_str::<Value>(&cloud_status).unwrap()["claudeToken"], true);
    assert!(!cloud_status.contains(token));
    assert!(!reqwest::get(format!("{home_http}/api/config/file")).await.unwrap().text().await.unwrap().contains(token));
    assert!(!fs::read_to_string(root.join("config.toml")).unwrap().contains(token));
    assert_eq!(fs::metadata(root.join("data/cloud-logins.json")).unwrap().permissions().mode() & 0o777, 0o600);
    fs::write(root.join("gh.json"), r#"{"token":"fake-github-token","user":"cloud-test","repo":{},"prs":[]}"#).unwrap();
    fs::create_dir_all(root.join("home/.codex")).unwrap();
    fs::write(root.join("home/.codex/auth.json"), r#"{"fake":true}"#).unwrap();
    let lines = create("feat/cloud").await;
    assert_eq!(&lines[..5], [json!({"step":"create"}), json!({"step":"install"}), json!({"step":"repository"}), json!({"step":"carry"}), json!({"step":"toolkit"})]);
    assert_eq!(lines.len(), 6, "{lines:?}");
    let host = lines[5]["host"].as_str().unwrap_or_else(|| panic!("{lines:?}"));
    let project = &lines[5]["projectId"];
    let home_id = fs::read_to_string(root.join("data/host-id")).unwrap();
    assert!(host.starts_with(&format!("stampede-{}-", &home_id[..8])));
    let remote_home = root.join("sprites").join(host).join("home");
    let path = remote_home.join("repo with spaces");
    let auth = remote_home.join(".codex/auth.json");
    assert_eq!(fs::read_to_string(&auth).unwrap(), r#"{"fake":true}"#);
    assert_eq!(fs::metadata(auth).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(fs::metadata(remote_home.join(".local/share/stampede/cloud-logins.json")).unwrap().permissions().mode() & 0o777, 0o600);
    let entry = setup_reaches(&mut socket, project, "ready").await;
    let setup_terminal = entry["cloud"]["setupTerminal"].as_str().unwrap().to_owned();
    assert_eq!(entry, json!({ "id": project, "host": host, "path": path, "worktree": { "parent": parent, "branch": "feat/cloud" },
        "cloud": { "setup": "ready", "state": "awake", "reason": null, "tip": String::from_utf8_lossy(&tip).trim(), "inSync": true, "setupTerminal": setup_terminal } }));
    assert_eq!(fs::read_to_string(path.join("committed")).unwrap(), "at the starting commit");
    assert_eq!(fs::read_to_string(path.join(".env")).unwrap(), "carried");
    assert_eq!(fs::read_to_string(path.join("marker")).unwrap(), "marked");
    assert!(!path.join("uncommitted").exists());
    let identity: Value = serde_json::from_slice(&fs::read(remote_home.join(".stampede-cloud.json")).unwrap()).unwrap();
    assert_eq!(identity, json!({ "homeId": home_id, "homeName": "Stampede", "project": "repo with spaces", "branch": "feat/cloud" }));
    let git_output = |args: &[&str]| {
        let mut command = Command::new("git");
        command.arg("-C").arg(&path).args(args);
        command
    };
    assert_eq!(git_output(&["rev-parse", "HEAD"]).output().await.unwrap().stdout, tip);
    assert_eq!(git_output(&["config", "user.name"]).output().await.unwrap().stdout, b"Cloud Author\n");
    assert_eq!(git_output(&["config", "user.email"]).output().await.unwrap().stdout, b"cloud@example.invalid\n");
    assert_eq!(git_output(&["status", "--porcelain"]).output().await.unwrap().stdout, b"");
    assert_eq!(git_output(&["remote"]).output().await.unwrap().stdout, b"");

    // The dev server sees the Host it would locally.
    fs::write(remote_home.join("page.py"), r#"
import socketserver
from http.server import HTTPServer, BaseHTTPRequestHandler
class Server(HTTPServer):
    def server_bind(self):
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = '127.0.0.1', self.server_address[1]
class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.end_headers()
        if self.headers['Host'] == f'127.0.0.1:{self.server.server_port}':
            self.wfile.write(f'Cloud page: {self.path}'.encode())
server = Server(('127.0.0.1', 0), Handler)
print(server.server_port)
server.serve_forever()
"#).unwrap();
    let mut page = Command::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake/ssh")).env("STAMPEDE_TEST_ROOT", &root)
        .args([&format!("{host}--default--test-org@sprites.dev"), "exec python3 -u page.py"]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).kill_on_drop(true).spawn().unwrap();
    let port = timeout(Duration::from_secs(20), BufReader::new(page.stdout.take().unwrap()).lines().next_line()).await.unwrap().unwrap().unwrap();
    let preview: Value = serde_json::from_str(&client.post(format!("{home_http}/api/browser"))
        .header("origin", &home_http).header("content-type", "application/json")
        .body(json!({"host":host,"url":format!("http://127.0.0.1:{port}/page?q=cloud")}).to_string())
        .send().await.unwrap().error_for_status().unwrap().text().await.unwrap()).unwrap();
    assert_eq!(client.get(preview["src"].as_str().unwrap()).send().await.unwrap().text().await.unwrap(), "Cloud page: /page?q=cloud");
    // Fake Hosts share loopback, so only the relay's own record shows the page came through a forward.
    let relayed = fs::read_dir(root.join("sprites").join(host)).unwrap().filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("forward-"))
        .filter_map(|entry| serde_json::from_slice::<Value>(&fs::read(entry.path()).ok()?).ok())
        .filter_map(|record| stampede::processes::arguments(record["pid"].as_u64()? as u32))
        .any(|cmdline| cmdline.split(|byte| *byte == 0).any(|arg| arg.ends_with(format!(":{port}").as_bytes())));
    assert!(relayed, "the preview did not go through a forward to port {port}");
    drop(page);

    let cloud_ws = format!("ws://127.0.0.1:{}/cloud/{host}/ws", server.port);
    let mut view = View::open_url(&cloud_ws, "device", Some(&setup_terminal)).await;
    view.settle(|text| text.contains("Skipped absent.toml: not on the Home Host")).await;
    assert!(!view.text().contains("Skipped .env"), "{}", view.text());
    view.send("printf 'login:%s:%s\\n' \"$CLAUDE_CODE_OAUTH_TOKEN\" \"$GH_TOKEN\"\r").await;
    view.settle(|text| text.contains("login:fake-claude-setup-token:fake-github-token")).await;
    drop(view);

    let lines = create_from("feat/broken", "broken").await;
    let broken = lines.last().unwrap()["host"].as_str().unwrap_or_else(|| panic!("{lines:?}")).to_owned();
    let broken_project = &lines.last().unwrap()["projectId"];
    setup_reaches(&mut socket, broken_project, "failed").await;
    let (mut broken_socket, _) = connect_async(format!("ws://127.0.0.1:{}/cloud/{broken}/ws", server.port)).await.unwrap();
    control(&mut broken_socket, json!({ "type": "hello", "deviceId": "device" })).await;
    let failed = next_control(&mut broken_socket, "cloud.setup").await;
    assert_eq!((&failed["state"], &failed["status"], &failed["command"]), (&json!("failed"), &json!(3), &json!("test -e fixed || exit 3")));
    let listed: Value = serde_json::from_slice(&fly(&root, "sprite list").await.stdout).unwrap();
    assert!(listed["sprites"].as_array().unwrap().iter().any(|listed| listed["name"] == *broken), "{listed}");
    fs::write(root.join("sprites").join(&broken).join("home/repo with spaces/fixed"), "").unwrap();
    let again = reqwest::Client::new().post(format!("{home_http}/cloud/{broken}/api/cloud-setup/again")).send().await.unwrap();
    assert_eq!(again.status(), 200);
    assert_eq!(setup_reaches(&mut socket, broken_project, "ready").await["cloud"]["setupTerminal"], failed["terminalId"]);
    drop(broken_socket);
    assert!(fly(&root, &format!("sprite delete {}", &broken)).await.status.success());

    let (mut cloud_socket, _) = connect_async(&cloud_ws).await.unwrap();
    control(&mut cloud_socket, json!({ "type": "projects.list" })).await;
    let remote_projects = next_control(&mut cloud_socket, "projects.changed").await;
    assert_eq!(remote_projects["projects"], json!([{ "id": project, "path": path }]));
    control(&mut cloud_socket, json!({ "type": "terminal.create", "projectId": project })).await;
    let terminal = next_control(&mut cloud_socket, "terminal.created").await;
    let mut view = View::open_url(&cloud_ws, "device", terminal["terminal"]["id"].as_str()).await;
    view.send(&format!("test \"$HOME\" = '{}' && printf 'remote-%s\\n' yes\r", remote_home.display())).await;
    view.settle(|text| text.contains("remote-yes")).await;
    view.close().await;

    control(&mut cloud_socket, json!({ "type": "chat.create", "projectId": project, "rig": "Claude Code" })).await;
    let chat = next_control(&mut cloud_socket, "chat.created").await["chat"].clone();
    let chat_id = chat["id"].as_str().unwrap();
    control(&mut cloud_socket, json!({ "type": "chat.attach", "chatId": chat_id })).await;
    next_control(&mut cloud_socket, "chat.items").await;
    let (_, items) = chat_turn(&mut cloud_socket, chat_id, &chat["status"], "Greet the reader in one short sentence with one word in **bold**. Use no names and no tools.").await;
    assert!(items.iter().any(|item| item["text"] == "Hello and **welcome**! 👋"), "{items:?}");
    assert!(remote_home.join(format!(".local/share/stampede/chats/{chat_id}.json")).exists());
    control(&mut cloud_socket, json!({ "type": "chat.close", "chatId": chat_id })).await;
    assert_eq!(client.put(&token_route).header("content-type", "application/json").body("null").send().await.unwrap().status(), 204);

    let refusal = "A Cloud Host holds one worktree and nothing else.";
    let cloud_http = format!("{home_http}/cloud/{host}/api");
    let projects = format!("{cloud_http}/projects/{}", project.as_str().unwrap());
    let client = reqwest::Client::new();
    for request in [
        client.post(format!("{projects}/worktrees")).body(r#"{"branch":"nested","from":"HEAD"}"#),
        client.get(format!("{projects}/prs")),
        client.get(format!("{projects}/pr-reviews")),
        client.post(format!("{projects}/pr-reviews/1/worktree")),
        client.post(format!("{projects}/pr-reviews/1/drafts")).body("{}"),
    ] {
        let response = request.header("content-type", "application/json").send().await.unwrap();
        assert_eq!((response.status().as_u16(), response.text().await.unwrap().as_str()), (403, refusal));
    }
    let recorded = client.post(format!("{cloud_http}/epics/none")).header("content-type", "application/json").body(r#"{"kind":"epic.archived"}"#).send().await.unwrap();
    assert_eq!((recorded.status().as_u16(), recorded.text().await.unwrap().as_str()), (400, refusal));
    let mut add = Command::new(env!("CARGO_BIN_EXE_stampede"));
    add.args(["epic", "add", "none", "--title", "None", "--brief", "committed", "--data-dir"]).arg(remote_home.join(".local/share/stampede")).current_dir(&path);
    let added = add.output().await.unwrap();
    assert!(!added.status.success() && String::from_utf8_lossy(&added.stderr).contains(refusal), "{added:?}");

    control(&mut cloud_socket, json!({ "type": "chat.open", "projectId": project, "key": { "agent": "antigravity", "store": "", "sessionId": "session" } })).await;
    control(&mut cloud_socket, json!({ "type": "chat.open", "projectId": project, "key": { "agent": "opencode", "store": "", "sessionId": "ses_session" } })).await;
    control(&mut cloud_socket, json!({ "type": "chat.create", "projectId": project, "rig": "OpenCode" })).await;
    control(&mut cloud_socket, json!({ "type": "chat.create", "projectId": project, "rig": "Claude Code" })).await;
    let chat = next_control(&mut cloud_socket, "chat.created").await["chat"].clone();
    assert_eq!(chat["agent"], "claude-code");
    control(&mut cloud_socket, json!({ "type": "chat.move", "chatId": chat["id"], "branch": "nested" })).await;
    assert_eq!(next_control(&mut cloud_socket, "chat.move.error").await["error"], refusal);
    let url = format!("{home_http}/cloud/{host}/api/projects/{}/git", project.as_str().unwrap());
    let get = || async { reqwest::get(&url).await.unwrap() };
    assert_eq!(serde_json::from_str::<Value>(&get().await.text().await.unwrap()).unwrap()["branch"], "feat/cloud");
    assert_eq!(reqwest::get(format!("{home_http}/cloud/unknown/api/version")).await.unwrap().status(), 404);
    drop(cloud_socket);
    drop(view);
    drop(socket);
    // Fail the forward before the restarted Home Host links the Cloud Host and holds one.
    fs::write(root.join("sprite-fail"), "forward\nFly refused the forward\n").unwrap();
    server.restart().await;
    let (mut socket, _) = connect_async(&home_ws).await.unwrap();
    control(&mut socket, json!({ "type": "projects.list" })).await;
    state_reaches(&mut socket, project, "unreachable").await;
    let failure = get().await;
    assert_eq!(failure.status(), 502);
    assert_eq!(failure.text().await.unwrap(), "Fly refused the forward");
    fs::remove_file(root.join("sprite-fail")).unwrap();
    assert_eq!(get().await.status(), 200);
    assert!(fly(&root, &format!("sprite delete {}", host)).await.status.success());
}

#[tokio::test]
async fn the_home_host_links_each_cloud_host_for_its_settings_attention_and_push() {
    use crate::common::{control, next_control, pushed, subscribe};
    use tokio_tungstenite::{connect_async, tungstenite::Message};
    use futures_util::StreamExt;

    let gates = tempfile::tempdir().unwrap();
    let fixture = format!("{}/tests/fixtures/chats/claude-code/background-shell-idle.synthetic.jsonl", env!("CARGO_MANIFEST_DIR"));
    let config = format!("fly_organization = \"test-org\"\n[[rig]]\nname = \"Gated\"\nagent = \"claude-code\"\nenv = {{ STAMPEDE_FAKE_FIXTURE = {fixture:?}, STAMPEDE_FAKE_GATES = {:?} }}\n", gates.path());
    let threads = gates.path().join("cloud-threads.json");
    fs::write(&threads, "[]").unwrap();
    let mut server = Server::with_env("cloud-link-", &config, vec![("STAMPEDE_TERMINAL_QUIET_MS", "2000".into()), ("STAMPEDE_FAKE_THREADS", threads.clone().into_os_string())]).await;
    let root = server.root.path().to_owned();
    fs::write(root.join("sprite.json"), r#"{"organization":"test-org"}"#).unwrap();
    let repo = init(&root, "repo");
    fs::create_dir(repo.join(".stampede")).unwrap();
    fs::write(repo.join(".stampede/cloud-setup.toml"), "run = \"test -e retry || exit 3; while test ! -e finish; do sleep 0.1; done\"\n").unwrap();
    git(&repo, &["add", ".stampede"]);
    git(&repo, &["commit", "-m", "Starting commit"]);
    let mut pushes = subscribe(&server, &["away"]).await;
    let home_ws = format!("ws://127.0.0.1:{}/ws", server.port);
    let home_http = format!("http://127.0.0.1:{}", server.port);
    let (mut socket, _) = connect_async(&home_ws).await.unwrap();
    control(&mut socket, json!({ "type": "project.open", "path": repo })).await;
    let parent = next_control(&mut socket, "project.opened").await["projectId"].as_str().unwrap().to_owned();
    drop(socket);
    let client = reqwest::Client::new();
    let created = client.post(format!("{home_http}/api/projects/{parent}/worktrees")).header("content-type", "application/json")
        .body(json!({ "cloud": "sprite", "branch": "feat/link", "from": "HEAD" }).to_string()).send().await.unwrap().text().await.unwrap();
    let created: Value = serde_json::from_str(created.lines().last().unwrap()).unwrap();
    let (host, project) = (created["host"].as_str().unwrap_or_else(|| panic!("{created}")), &created["projectId"]);
    let cloud_http = format!("{home_http}/cloud/{host}/api");
    let cloud_home = root.join("sprites").join(host).join("home");
    let cloud_repo = cloud_home.join("repo");
    let (mut setup_socket, _) = connect_async(&home_ws).await.unwrap();
    control(&mut setup_socket, json!({ "type": "hello", "deviceId": "setup" })).await;
    control(&mut setup_socket, json!({ "type": "projects.list" })).await;
    let failed = setup_reaches(&mut setup_socket, project, "failed").await;
    let terminal_id = &failed["cloud"]["setupTerminal"];
    control(&mut setup_socket, json!({ "type": "hello", "deviceId": "setup" })).await;
    let failed_item = timeout(Duration::from_secs(10), async {
        loop {
            let changed = next_control(&mut setup_socket, "attention.changed").await;
            if let Some(item) = changed["items"].as_array().unwrap().iter().find(|item| item["terminalId"] == *terminal_id) {
                break item.clone();
            }
        }
    }).await.unwrap();
    control(&mut setup_socket, json!({ "type": "project.close", "projectId": parent })).await;
    timeout(Duration::from_secs(10), async {
        loop {
            let changed = next_control(&mut setup_socket, "attention.changed").await;
            if changed["items"] == json!([]) { break; }
        }
    }).await.expect("closing the parent never withdrew the setup failure");
    control(&mut setup_socket, json!({ "type": "project.open", "path": repo })).await;
    timeout(Duration::from_secs(10), async {
        loop {
            let changed = next_control(&mut setup_socket, "attention.changed").await;
            if changed["items"] == json!([failed_item]) { break; }
        }
    }).await.expect("reopening the parent never restored the setup failure with its age");
    fs::write(&threads, include_str!("fixtures/chats/codex/threads.recorded.json").replace("/tmp/stampede-chat", cloud_repo.to_str().unwrap())).unwrap();
    let rig = json!({ "name": "Linked", "agent": "codex", "mode": "full-access" });
    let saved = client.put(format!("{home_http}/api/rigs")).header("content-type", "application/json").body(rig.to_string()).send().await.unwrap();
    assert_eq!(saved.status(), 200);
    timeout(Duration::from_secs(20), async {
        loop {
            let rigs: Value = serde_json::from_str(&client.get(format!("{cloud_http}/rigs")).send().await.unwrap().text().await.unwrap()).unwrap();
            let names: Vec<_> = rigs.as_array().unwrap().iter().map(|rig| rig["name"].clone()).collect();
            if names == [json!("Gated"), json!("Linked")] { break; }
            sleep(Duration::from_millis(100)).await;
        }
    }).await.expect("the Home Host's Rigs never reached the Cloud Host");
    let refused = client.put(format!("{cloud_http}/theme")).header("content-type", "application/json").body(r#""Shale""#).send().await.unwrap();
    assert_eq!((refused.status().as_u16(), refused.text().await.unwrap().as_str()), (403, "Settings come from the Home Host."));

    let (mut cloud, _) = connect_async(format!("ws://127.0.0.1:{}/cloud/{host}/ws", server.port)).await.unwrap();
    control(&mut cloud, json!({ "type": "chat.create", "projectId": project, "rig": "Gated" })).await;
    let chat_id = next_control(&mut cloud, "chat.created").await["chat"]["id"].as_str().unwrap().to_owned();
    control(&mut cloud, json!({ "type": "chat.send", "chatId": chat_id, "text": "Greet the reader" })).await;
    let gate = gates.path().join("shell");
    timeout(Duration::from_secs(20), async { while !gate.exists() { sleep(Duration::from_millis(20)).await; } }).await.unwrap();
    let since = loop {
        let status = next_control(&mut cloud, "chat.status").await;
        if status["chatId"] == chat_id && status["status"] == "done" { break status["since"].clone(); }
    };
    assert!(since.as_u64().is_some());
    drop(cloud);
    sleep(Duration::from_secs(1)).await;
    fs::remove_file(&gate).unwrap();
    let item = json!({ "host": host, "projectId": project, "chatId": chat_id, "label": "Gated", "status": "done", "since": since });
    assert_eq!(pushed(&mut pushes).await, ("away".into(), item.clone()));
    let failed_item = timeout(Duration::from_secs(20), async {
        loop {
            let message = next_control(&mut setup_socket, "attention.changed").await;
            let items = message["items"].as_array().unwrap();
            if items.contains(&item) {
                let failed = items.iter().find(|item| item["terminalId"] == *terminal_id).expect("setup failure alongside the Chat");
                assert!(failed["since"].as_u64().is_some());
                assert_eq!(*failed, json!({ "host": host, "projectId": project, "terminalId": terminal_id, "label": "Cloud Setup", "status": "waiting", "since": failed["since"], "why": { "text": "Cloud Setup failed" }, "failed": true }));
                break failed.clone();
            }
        }
    }).await.unwrap();
    fs::write(cloud_repo.join("retry"), "").unwrap();
    let again = client.post(format!("{cloud_http}/cloud-setup/again")).send().await.unwrap();
    assert_eq!(again.status(), 200);
    timeout(Duration::from_secs(20), async {
        loop {
            let message = next_control(&mut setup_socket, "attention.changed").await;
            let items = message["items"].as_array().unwrap();
            if items == &[item.clone()] { break; }
            assert!(items.contains(&failed_item), "{items:?}");
        }
    }).await.expect("running Cloud Setup again never withdrew its failure");
    fs::write(cloud_repo.join("finish"), "").unwrap();
    setup_reaches(&mut setup_socket, project, "ready").await;
    drop(setup_socket);
    fs::remove_file(cloud_repo.join("retry")).unwrap();
    fs::remove_file(cloud_repo.join("finish")).unwrap();
    let listed = || async {
        let (mut socket, _) = connect_async(&home_ws).await.unwrap();
        control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
        timeout(Duration::from_secs(20), async {
            let (mut attention, mut summary) = (false, false);
            while !attention || !summary {
                let Message::Text(text) = socket.next().await.unwrap().unwrap() else { continue };
                let message: Value = serde_json::from_str(&text).unwrap();
                if message["type"] == "attention.changed" && message["items"] == json!([item]) { attention = true; }
                if message["type"] == "cloud.chats" && message["hosts"][host].as_array().is_some_and(|chats| chats.iter().any(|chat| chat["id"] == chat_id && chat["status"] == "done" && chat["background"].is_null())) {
                    summary = true;
                }
            }
        }).await.expect("the Home Host never listed the Cloud Host's Chat and its summary");
    };
    listed().await;
    sleep(Duration::from_secs(2)).await;
    assert!(pushes.try_recv().is_err(), "the Chat was announced twice");
    let (mut socket, _) = connect_async(&home_ws).await.unwrap();
    state_reaches(&mut socket, project, "asleep").await;
    let (cloud, _) = connect_async(format!("ws://127.0.0.1:{}/cloud/{host}/ws", server.port)).await.unwrap();
    state_reaches(&mut socket, project, "awake").await;
    drop(cloud);

    server.restart().await;
    listed().await;

    let slug: String = cloud_repo.to_str().unwrap().chars().map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' }).collect();
    let histories = cloud_home.join(".claude/projects").join(slug);
    fs::create_dir_all(&histories).unwrap();
    let session = "2e7c93db-3fca-4a7c-a46f-a716b68f5b37";
    let entries = [
        json!({ "type": "user", "uuid": "prompt", "parentUuid": null, "cwd": cloud_repo, "message": { "role": "user", "content": [
            {"type": "text", "text": "Cloud archive prompt"},
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "aGVsbG8="}}
        ] } }),
        json!({ "type": "assistant", "uuid": "reply", "parentUuid": "prompt", "message": { "role": "assistant", "id": "reply", "content": [{"type": "text", "text": "Cloud archive narwhal"}] } }),
    ];
    fs::write(histories.join(format!("{session}.jsonl")), entries.iter().map(Value::to_string).collect::<Vec<_>>().join("\n") + "\n").unwrap();
    let (mut cloud, _) = connect_async(format!("ws://127.0.0.1:{}/cloud/{host}/ws", server.port)).await.unwrap();
    let search = |project: &Value, query: &str| json!({ "type": "sessions.search", "searchId": query, "projectId": project, "query": query });
    control(&mut cloud, search(project, "narwhal")).await;
    let found = timeout(Duration::from_secs(20), async {
        loop {
            let found = next_control(&mut cloud, "sessions.found").await;
            if found["results"].as_array().unwrap().iter().any(|result| result["key"]["sessionId"] == session) { break found["results"][0].clone(); }
        }
    }).await.unwrap();
    let key = &found["key"];
    assert_eq!(found["project"]["id"], *project);
    control(&mut cloud, search(project, "friend")).await;
    timeout(Duration::from_secs(20), async {
        loop {
            let result = next_control(&mut cloud, "sessions.found").await;
            if result["results"].as_array().unwrap().iter().any(|row| row["key"]["agent"] == "codex" && row["excerpt"]["who"] == "agent") { break; }
        }
    }).await.expect("the Cloud Host never indexed Codex messages");
    assert_eq!(client.get(format!("{cloud_http}/sessions-export")).send().await.unwrap().status(), 404);
    let media = cloud_home.join(".local/share/stampede/media");
    let asset = fs::read_dir(&media).unwrap().next().unwrap().unwrap().path();
    let bytes = fs::read(&asset).unwrap();
    assert_eq!(bytes, b"hello");
    fs::remove_file(&asset).unwrap();
    drop(cloud);
    let deletion = format!("{home_http}/api/cloud-hosts/{host}");
    let failed = client.delete(&deletion).send().await.unwrap();
    assert_eq!(failed.status(), 409);
    assert!(failed.text().await.unwrap().contains("Its Sessions can't be kept: Media"));
    assert!(cloud_home.exists());
    fs::write(&asset, &bytes).unwrap();
    fs::write(root.join("sprite-fail"), "delete\nFly refused the destruction\n").unwrap();
    let failed = client.delete(&deletion).send().await.unwrap();
    assert_eq!(failed.status(), 400);
    assert_eq!(failed.text().await.unwrap(), "Fly refused the destruction");
    let (mut home, _) = connect_async(&home_ws).await.unwrap();
    control(&mut home, search(&json!(parent), "narwhal")).await;
    let archived = next_control(&mut home, "sessions.found").await;
    assert_eq!(archived["results"][0]["ended"], "cloud");
    fs::remove_file(root.join("sprite-fail")).unwrap();
    assert_eq!(client.delete(&deletion).send().await.unwrap().status(), 204);

    control(&mut home, json!({ "type": "sessions.search", "searchId": "after-destroy", "projectId": parent, "query": "narwhal" })).await;
    let result = loop {
        let found = next_control(&mut home, "sessions.found").await;
        if found["searchId"] == "after-destroy" { break found; }
    };
    assert_eq!(result["results"].as_array().unwrap().len(), 1);
    let result = &result["results"][0];
    assert_eq!(result["key"], *key);
    assert_eq!(result["ended"], "cloud");
    assert_eq!(result["project"], json!({"id": parent, "path": repo}));
    control(&mut home, json!({"type": "chat.open", "projectId": parent, "key": key})).await;
    let chat = next_control(&mut home, "chat.created").await["chat"].clone();
    assert_eq!(chat["ended"], "cloud");
    control(&mut home, json!({"type": "chat.attach", "chatId": chat["id"]})).await;
    let items = next_control(&mut home, "chat.items").await;
    let image = items["items"][0]["imageUrls"][0].as_str().unwrap();
    assert_eq!(client.get(format!("{home_http}{image}")).send().await.unwrap().bytes().await.unwrap().as_ref(), b"hello");
}

#[tokio::test]
async fn a_cloud_branch_mirrors_rewrites_without_overwriting_the_home_hosts_commits() {
    use crate::common::{control, next_control};
    use tokio_tungstenite::connect_async;

    fn tip(dir: &std::path::Path, reference: &str) -> Option<String> {
        let output = std::process::Command::new("git").arg("-C").arg(dir).args(["rev-parse", "--verify", "--quiet", reference]).output().unwrap();
        output.status.success().then(|| String::from_utf8(output.stdout).unwrap().trim_end().to_owned())
    }
    async fn follows(dir: &std::path::Path, reference: &str, expected: &str) {
        timeout(Duration::from_secs(20), async {
            while tip(dir, reference).as_deref() != Some(expected) {
                sleep(Duration::from_millis(50)).await;
            }
        }).await.unwrap_or_else(|_| panic!("{reference} at {} never reached {expected}", dir.display()));
    }

    let mut server = Server::with_config("cloud-git-", "fly_organization = \"test-org\"\n").await;
    let root = server.root.path().to_owned();
    fs::write(root.join("sprite.json"), r#"{"organization":"test-org"}"#).unwrap();
    let repo = init(&root, "repo");
    git(&repo, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    fs::create_dir(repo.join(".stampede")).unwrap();
    fs::write(repo.join(".stampede/cloud-setup.toml"), "run = \"while test ! -e .finish; do sleep 0.1; done\"\n").unwrap();
    git(&repo, &["add", ".stampede"]);
    git(&repo, &["commit", "-m", "Starting commit"]);
    let starting = tip(&repo, "HEAD").unwrap();
    let home_ws = format!("ws://127.0.0.1:{}/ws", server.port);
    let (mut socket, _) = connect_async(&home_ws).await.unwrap();
    control(&mut socket, json!({ "type": "project.open", "path": repo })).await;
    let parent = next_control(&mut socket, "project.opened").await["projectId"].as_str().unwrap().to_owned();
    let client = reqwest::Client::new();
    let api = format!("http://127.0.0.1:{}/api/projects/{parent}", server.port);
    let created = client.post(format!("{api}/worktrees")).header("content-type", "application/json")
        .body(r#"{"cloud":"sprite","branch":"topic/cloud","from":"main"}"#).send().await.unwrap().text().await.unwrap();
    let created: Value = serde_json::from_str(created.lines().last().unwrap()).unwrap();
    let host = created["host"].as_str().unwrap_or_else(|| panic!("{created}"));
    let cloud_repo = root.join("sprites").join(host).join("home/repo");
    let branch = "refs/heads/topic/cloud";
    follows(&repo, branch, &starting).await;
    follows(&cloud_repo, "refs/remotes/home/main", &starting).await;
    let refs_url = format!("http://127.0.0.1:{}/cloud/{host}/api/projects/{}/git/refs", server.port, created["projectId"].as_str().unwrap());
    let refs: Value = serde_json::from_str(&client.get(refs_url).send().await.unwrap().text().await.unwrap()).unwrap();
    assert!(refs["remote"].as_array().unwrap().contains(&json!("home/main")));

    fs::write(cloud_repo.join("cloud.txt"), "Cloud change").unwrap();
    git(&cloud_repo, &["add", "cloud.txt"]);
    git(&cloud_repo, &["commit", "-m", "Cloud commit"]);
    let committed = tip(&cloud_repo, branch).unwrap();
    follows(&repo, branch, &committed).await;
    let comparison: Value = serde_json::from_str(&client.get(format!("{api}/git/compare?target=main&source=topic/cloud")).send().await.unwrap().text().await.unwrap()).unwrap();
    assert_eq!(comparison["source"], committed);
    assert_eq!(comparison["files"][0]["path"], "cloud.txt");
    git(&cloud_repo, &["commit", "--amend", "-m", "Rewritten Cloud commit"]);
    let rewritten = tip(&cloud_repo, branch).unwrap();
    assert_ne!(rewritten, committed);
    follows(&repo, branch, &rewritten).await;

    let refused = client.post(format!("{api}/git/switch")).header("content-type", "application/json")
        .body(r#"{"branch":"topic/cloud"}"#).send().await.unwrap();
    assert_eq!((refused.status().as_u16(), refused.text().await.unwrap().as_str()), (409, "topic/cloud is on a Cloud Host."));
    let refused = client.post(format!("{api}/worktrees")).header("content-type", "application/json")
        .body(r#"{"from":"topic/cloud"}"#).send().await.unwrap();
    assert_eq!((refused.status().as_u16(), refused.text().await.unwrap().as_str()), (400, "topic/cloud is on a Cloud Host."));
    let allowed = client.post(format!("{api}/worktrees")).header("content-type", "application/json")
        .body(r#"{"from":"topic/cloud","branch":"derived"}"#).send().await.unwrap();
    assert_eq!(allowed.status(), 200);
    let derived: Value = serde_json::from_str(&allowed.text().await.unwrap()).unwrap();
    let refused = client.post(format!("http://127.0.0.1:{}/api/projects/{}/git/switch", server.port, derived["projectId"].as_str().unwrap()))
        .header("content-type", "application/json").body(r#"{"branch":"topic/cloud"}"#).send().await.unwrap();
    assert_eq!((refused.status().as_u16(), refused.text().await.unwrap().as_str()), (409, "topic/cloud is on a Cloud Host."));
    follows(&cloud_repo, "refs/remotes/home/derived", &rewritten).await;

    drop(socket);
    server.stop().await;
    git(&cloud_repo, &["commit", "--allow-empty", "-m", "While Home was away"]);
    let away = tip(&cloud_repo, branch).unwrap();
    assert_eq!(tip(&repo, branch).as_deref(), Some(rewritten.as_str()));
    server.restart().await;
    follows(&repo, branch, &away).await;

    git(&repo, &["commit", "--allow-empty", "-m", "Home commit"]);
    let home = tip(&repo, "main").unwrap();
    follows(&cloud_repo, "refs/remotes/home/main", &home).await;
    git(&repo, &["update-ref", branch, &home]);
    git(&cloud_repo, &["commit", "--allow-empty", "-m", "Diverged Cloud commit"]);
    let (mut socket, _) = connect_async(&home_ws).await.unwrap();
    control(&mut socket, json!({ "type": "projects.list" })).await;
    timeout(Duration::from_secs(20), async {
        loop {
            let changed = next_control(&mut socket, "projects.changed").await;
            if changed["projects"].as_array().unwrap().iter().any(|entry| entry["host"] == host && entry["cloud"]["inSync"] == false) { break }
        }
    }).await.expect("the divergent branch was not reported");
    assert_eq!(tip(&repo, branch).as_deref(), Some(home.as_str()));
    git(&repo, &["commit", "--allow-empty", "-m", "Another Home commit"]);
    follows(&cloud_repo, "refs/remotes/home/main", &tip(&repo, "main").unwrap()).await;
    fs::write(cloud_repo.join(".finish"), "").unwrap();
}

/// Waits for the Home Host to list `project` as `state`: awake or asleep.
async fn state_reaches(socket: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>, project: &Value, state: &str) {
    crate::common::control(socket, json!({ "type": "projects.list" })).await;
    timeout(Duration::from_secs(30), async {
        loop {
            let changed = crate::common::next_control(socket, "projects.changed").await;
            if changed["projects"].as_array().unwrap().iter().any(|entry| entry["id"] == *project && entry["cloud"]["state"] == state) { return; }
        }
    }).await.unwrap_or_else(|_| panic!("{project} never became {state}"));
}

/// Waits for the Home Host to list `project` with its Cloud Setup in `state`, and returns its entry.
async fn setup_reaches(socket: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>, project: &Value, state: &str) -> Value {
    timeout(Duration::from_secs(30), async {
        loop {
            let changed = crate::common::next_control(socket, "projects.changed").await;
            if let Some(entry) = changed["projects"].as_array().unwrap().iter().find(|entry| entry["id"] == *project && entry["cloud"]["setup"] == state) {
                return entry.clone();
            }
        }
    }).await.unwrap_or_else(|_| panic!("the Cloud Setup of {project} never became {state}"))
}

#[tokio::test]
async fn cloud_deletion_checks_work_and_keeps_unreachable_and_gone_records_visible() {
    use crate::common::{control, next_control};
    use tokio_tungstenite::connect_async;

    let server = Server::with_env("cloud-delete-", "fly_organization = \"test-org\"\n", vec![("STAMPEDE_TERMINAL_QUIET_MS", "2000".into())]).await;
    let root = server.root.path().to_owned();
    fs::write(root.join("sprite.json"), r#"{"organization":"test-org"}"#).unwrap();
    let repo = init(&root, "repo");
    git(&repo, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    fs::create_dir(repo.join(".stampede")).unwrap();
    fs::write(repo.join(".stampede/cloud-setup.toml"), "run = \"true\"\n").unwrap();
    git(&repo, &["add", ".stampede"]);
    git(&repo, &["commit", "-m", "Starting commit"]);
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({"type":"project.open","path":repo})).await;
    let parent = next_control(&mut socket, "project.opened").await["projectId"].as_str().unwrap().to_owned();
    let api = format!("http://127.0.0.1:{}/api", server.port);
    let client = reqwest::Client::new();
    let create = |branch: Option<&str>, from: &str| {
        let request = client.post(format!("{api}/projects/{parent}/worktrees")).header("content-type", "application/json")
            .body(json!({"cloud":"sprite","branch":branch,"from":from}).to_string());
        async move {
            let response = request.send().await.unwrap().text().await.unwrap();
            serde_json::from_str::<Value>(response.lines().last().unwrap()).unwrap()
        }
    };
    let delete = |host: &str, force: bool| client.delete(format!("{api}/cloud-hosts/{host}?force={force}")).send();
    let list = || async {
        serde_json::from_str::<Value>(&client.get(format!("{api}/cloud-hosts")).send().await.unwrap().text().await.unwrap()).unwrap()
    };
    let created = create(Some("dirty"), "main").await;
    let host = created["host"].as_str().unwrap_or_else(|| panic!("{created}"));
    setup_reaches(&mut socket, &created["projectId"], "ready").await;
    let cloud_repo = root.join("sprites").join(host).join("home/repo");
    fs::write(cloud_repo.join("dirty.txt"), "not committed").unwrap();
    let refused = delete(host, false).await.unwrap();
    assert_eq!((refused.status().as_u16(), refused.text().await.unwrap()), (409, "It has uncommitted changes. Deleting it and dirty discards them.".to_owned()));
    git(&cloud_repo, &["add", "dirty.txt"]);
    git(&cloud_repo, &["commit", "-m", "Only on the Cloud Host"]);
    let refused = delete(host, false).await.unwrap();
    assert_eq!((refused.status().as_u16(), refused.text().await.unwrap()), (409, "It has 1 commit no other branch has. Deleting it and dirty discards them.".to_owned()));
    git(&cloud_repo, &["switch", "-q", "-c", "other"]);
    git(&cloud_repo, &["commit", "--allow-empty", "-m", "Only on another Cloud branch"]);
    git(&cloud_repo, &["switch", "-q", "dirty"]);
    let refused = delete(host, false).await.unwrap();
    assert_eq!((refused.status().as_u16(), refused.text().await.unwrap()), (409, "It has 2 commits no other branch has. Deleting it and dirty discards them.".to_owned()));
    fs::write(root.join("sprite-fail"), "delete\nFly refused the destruction\n").unwrap();
    let refused = delete(host, true).await.unwrap();
    assert_eq!((refused.status().as_u16(), refused.text().await.unwrap()), (400, "Fly refused the destruction".to_owned()));
    assert_eq!(list().await[0]["id"], host);
    fs::remove_file(root.join("sprite-fail")).unwrap();
    assert_eq!(delete(host, true).await.unwrap().status(), 204);
    assert_eq!(list().await, json!([]));
    assert!(!repo.join(".git/refs/heads/dirty").exists());

    git(&repo, &["branch", "existing"]);
    let created = create(None, "existing").await;
    let host = created["host"].as_str().unwrap_or_else(|| panic!("{created}"));
    setup_reaches(&mut socket, &created["projectId"], "ready").await;
    state_reaches(&mut socket, &created["projectId"], "asleep").await;
    fs::write(root.join("sprite-fail"), "exec\nFly refused the wake\n").unwrap();
    assert_eq!(client.post(format!("{api}/cloud-hosts/{host}/retry")).send().await.unwrap().status(), 204);
    timeout(Duration::from_secs(30), async {
        loop {
            let changed = next_control(&mut socket, "projects.changed").await;
            if changed["projects"].as_array().unwrap().iter().any(|entry| entry["host"] == host && entry["cloud"]["state"] == "unreachable" && entry["cloud"]["reason"] == "Fly refused the wake") { break; }
        }
    }).await.unwrap();
    let refused = delete(host, false).await.unwrap();
    assert_eq!((refused.status().as_u16(), refused.text().await.unwrap()), (409, "Its Cloud Host can't be reached, so its work can't be checked or its Sessions kept. Deleting it discards anything that didn't reach the Home Host.".to_owned()));
    let forced = delete(host, true).await.unwrap();
    assert_eq!(forced.status(), 204);
    assert!(forced.headers()["warning"].to_str().unwrap().contains("Sessions could not be kept"));
    assert!(repo.join(".git/refs/heads/existing").exists());
    fs::remove_file(root.join("sprite-fail")).unwrap();

    let created = create(Some("gone"), "main").await;
    let host = created["host"].as_str().unwrap_or_else(|| panic!("{created}"));
    setup_reaches(&mut socket, &created["projectId"], "ready").await;
    state_reaches(&mut socket, &created["projectId"], "asleep").await;
    let cloud_repo = root.join("sprites").join(host).join("home/repo");
    git(&cloud_repo, &["commit", "--allow-empty", "-m", "Mirrored before its Cloud Host went"]);
    let tip = |dir: &std::path::Path| String::from_utf8(std::process::Command::new("git").arg("-C").arg(dir).args(["rev-parse", "refs/heads/gone"]).output().unwrap().stdout).unwrap();
    let committed = tip(&cloud_repo);
    assert_eq!(client.post(format!("{api}/cloud-hosts/{host}/retry")).send().await.unwrap().status(), 204);
    timeout(Duration::from_secs(20), async {
        loop {
            let changed = next_control(&mut socket, "projects.changed").await;
            if changed["projects"].as_array().unwrap().iter().any(|entry| entry["host"] == host && entry["cloud"]["tip"] == committed.trim() && entry["cloud"]["state"] == "asleep") { break; }
        }
    }).await.expect("the Cloud Host never finished mirroring its commit");
    assert_eq!(tip(&repo), committed);
    assert!(fly(&root, &format!("sprite delete {}", host)).await.status.success());
    assert_eq!(client.post(format!("{api}/cloud-hosts/{host}/retry")).send().await.unwrap().status(), 204);
    state_reaches(&mut socket, &created["projectId"], "gone").await;
    let refused = delete(host, false).await.unwrap();
    assert_eq!((refused.status().as_u16(), refused.text().await.unwrap()), (409, "It has 1 commit no other branch has. Deleting it and gone discards them.".to_owned()));
    assert_eq!(delete(host, true).await.unwrap().status(), 204);

    let home_id = fs::read_to_string(root.join("data/host-id")).unwrap();
    let stray = format!("stampede-{}-stray", &home_id[..8]);
    assert!(fly(&root, &format!("sprite create {} --max-ram-gb 16", &stray)).await.status.success());
    let listed = list().await;
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["id"], stray);
    assert_eq!(listed[0]["home"]["own"], true);
    assert!(listed[0].get("worktree").is_none());
    assert_eq!(delete(&stray, false).await.unwrap().status(), 204);
    assert_eq!(list().await, json!([]));
}

#[tokio::test]
#[cfg(unix)]
async fn a_cloud_host_of_another_architecture_gets_the_verified_release_for_it() {
    use crate::common::{control, next_control};
    use axum::{Router, http::{StatusCode, Uri}};
    use sha2::{Digest, Sha256};
    use std::{collections::HashMap, io::Cursor, sync::{Arc, Mutex}};
    use tokio_tungstenite::connect_async;

    let sign = |bytes: &[u8]| {
        let key = minisign::SecretKeyBox::from_string(include_str!("../keys/gate.key")).unwrap().into_unencrypted_secret_key().unwrap();
        minisign::sign(None, &key, Cursor::new(bytes), None, None).unwrap().into_string().into_bytes()
    };
    let version = env!("CARGO_PKG_VERSION");
    let arch = if env::consts::ARCH == "x86_64" { "aarch64" } else { "x86_64" };
    let program = format!("#!/bin/sh\n# The {arch} Release\nexec {} \"$@\"\n", env!("CARGO_BIN_EXE_stampede"));
    let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    let mut header = tar::Header::new_gnu();
    header.set_size(program.len() as u64);
    header.set_mode(0o755);
    archive.append_data(&mut header, "stampede", program.as_bytes()).unwrap();
    let archive = archive.into_inner().unwrap().finish().unwrap();
    let sha256: String = Sha256::digest(&archive).iter().map(|byte| format!("{byte:02x}")).collect();
    let manifest = |version: &str| {
        let manifest = json!({ "version": version, "holders": { "terminal": 1, "chat": 1 }, "entries": [], "artifacts": { format!("{arch}-linux"): { "sha256": sha256 } } });
        serde_json::to_vec(&manifest).unwrap()
    };
    let release = format!("/releases/download/v{version}");
    let name = format!("stampede-{arch}-linux.tar.gz");
    let serve = |manifest: Vec<u8>, archive_signature: Vec<u8>| HashMap::from([
        (format!("{release}/release.json.minisig"), sign(&manifest)),
        (format!("{release}/release.json"), manifest),
        (format!("{release}/{name}"), archive.clone()),
        (format!("{release}/{name}.minisig"), archive_signature),
    ]);
    let files = Arc::new(Mutex::new(serve(manifest(version), sign(b"another archive"))));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = format!("http://{}/releases", listener.local_addr().unwrap());
    let served = Arc::clone(&files);
    let app = Router::new().fallback(async move |uri: Uri| {
        served.lock().unwrap().get(uri.path()).map_or((StatusCode::NOT_FOUND, Vec::new()), |file| (StatusCode::OK, file.clone()))
    });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let server = Server::with_env("cloud-release-", "fly_organization = \"test-org\"\n", vec![("STAMPEDE_RELEASES_URL", root.into())]).await;
    let root = server.root.path().to_owned();
    fs::write(root.join("sprite.json"), r#"{"organization":"test-org"}"#).unwrap();
    fs::write(root.join("sprite-arch"), arch).unwrap();
    let repo = init(&root, "repo");
    fs::create_dir(repo.join(".stampede")).unwrap();
    fs::write(repo.join(".stampede/cloud-setup.toml"), "run = \"true\"\n").unwrap();
    git(&repo, &["add", ".stampede"]);
    git(&repo, &["commit", "-m", "Cloud Setup"]);
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({"type":"project.open","path":repo})).await;
    let parent = next_control(&mut socket, "project.opened").await["projectId"].as_str().unwrap().to_owned();
    let create = |branch: &str| {
        let request = reqwest::Client::new().post(format!("http://127.0.0.1:{}/api/projects/{parent}/worktrees", server.port))
            .header("content-type", "application/json").body(json!({"cloud":"sprite","branch":branch,"from":"HEAD"}).to_string());
        async move { serde_json::from_str::<Value>(request.send().await.unwrap().text().await.unwrap().lines().last().unwrap()).unwrap() }
    };

    let refused = format!("Cannot get Stampede {version} for {arch}: {name} is not signed by a trusted key");
    assert_eq!(create("bad-signature").await, json!({ "error": refused }));
    *files.lock().unwrap() = serve(manifest("9.9.9"), sign(&archive));
    assert_eq!(create("other-version").await, json!({ "error": format!("Cannot get Stampede {version} for {arch}: release.json is for 9.9.9") }));
    assert!(!root.join("sprites").read_dir().unwrap().any(|_| true), "a refused Cloud Host was kept");

    *files.lock().unwrap() = serve(manifest(version), sign(&archive));
    let created = create("verified").await;
    let host = created["host"].as_str().unwrap_or_else(|| panic!("{created}"));
    assert_eq!(fs::read_to_string(root.join("sprites").join(host).join("home/.local/bin/stampede")).unwrap(), program);
    setup_reaches(&mut socket, &created["projectId"], "ready").await;
}
