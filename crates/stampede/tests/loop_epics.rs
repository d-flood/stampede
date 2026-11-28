use crate::common;

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    time::Duration,
};

use common::{Cli, Server, control, git, init, next_control};
use serde_json::{Value, json};
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn device(port: u16) -> Socket {
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{port}/ws")).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "loop-epics" })).await;
    next_control(&mut socket, "hello").await;
    socket
}

async fn received(socket: &mut Socket, kind: &str) -> Value {
    timeout(Duration::from_secs(10), next_control(socket, kind)).await.unwrap_or_else(|_| panic!("no {kind} arrived"))
}

async fn open(socket: &mut Socket, path: &Path) -> String {
    control(socket, json!({ "type": "project.open", "path": path })).await;
    received(socket, "project.opened").await["projectId"].as_str().unwrap().to_owned()
}

async fn subscribe(socket: &mut Socket, project_id: &str) -> Value {
    control(socket, json!({ "type": "epics.subscribe", "projectId": project_id })).await;
    let listed = received(socket, "epics.changed").await;
    assert_eq!(listed["projectId"], project_id);
    listed["epics"].clone()
}

async fn changed(socket: &mut Socket, projects: usize) -> HashMap<String, Value> {
    let mut changes = HashMap::new();
    while changes.len() < projects {
        let changed = received(socket, "epic.changed").await;
        changes.insert(changed["projectId"].as_str().unwrap().to_owned(), changed["epic"].clone());
    }
    changes
}

fn keys(changes: &HashMap<String, Value>) -> HashSet<&str> {
    changes.keys().map(String::as_str).collect()
}

#[tokio::test]
async fn a_cli_change_reaches_every_device_subscribed_to_the_epics_project() {
    let mut server = Server::start("loop-epics").await;
    let root = server.root.path().to_owned();
    let cli = Cli { data_dir: root.join("data") };
    let repo = init(&root, "repo");
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "Initial commit"]);
    let worktree = root.join("worktree");
    git(&repo, &["worktree", "add", "-q", worktree.to_str().unwrap()]);
    let other = init(&root, "other");
    let plain = root.join("plain");
    fs::create_dir(&plain).unwrap();

    let mut socket = device(server.port).await;
    let repo_id = open(&mut socket, &repo).await;
    let worktree_id = open(&mut socket, &worktree).await;
    let other_id = open(&mut socket, &other).await;
    let plain_id = open(&mut socket, &plain).await;
    for project_id in [&repo_id, &worktree_id, &other_id, &plain_id] {
        assert_eq!(subscribe(&mut socket, project_id).await, json!([]));
    }
    let checkouts = HashSet::from([repo_id.as_str(), worktree_id.as_str()]);

    cli.ok(&repo, &["epic", "add", "loop", "--title", "The loop", "--brief", "-"], "# The loop\n");
    let added = changed(&mut socket, 2).await;
    assert_eq!(keys(&added), checkouts);
    let expected = json!({ "slug": "loop", "title": "The loop", "brief": "# The loop\n", "setup": null, "archived": false, "tickets": [] });
    assert_eq!(added[&repo_id], expected);

    cli.ok(&worktree, &["ticket", "add", "loop", "1", "--title", "The store", "--body", "-"], "Build the store.\n");
    assert_eq!(keys(&changed(&mut socket, 2).await), checkouts);
    cli.ok(&repo, &["ticket", "add", "loop", "2", "--title", "The tab", "--blocked-by", "1", "--body", "-"], "Show it.\n");
    assert_eq!(keys(&changed(&mut socket, 2).await), checkouts);
    cli.ok(&repo, &["note", "loop/2", "Decided on one socket."], "");
    assert_eq!(keys(&changed(&mut socket, 2).await), checkouts);
    cli.ok(&repo, &["epic", "set-setup", "loop", "pnpm install"], "");
    let set = changed(&mut socket, 2).await;
    assert_eq!(keys(&set), checkouts);
    let epic = &set[&worktree_id];
    let at = epic["tickets"][1]["notes"][0]["at"].as_u64().expect("a Note's time in milliseconds");
    let expected = json!({
        "slug": "loop",
        "title": "The loop",
        "brief": "# The loop\n",
        "setup": "pnpm install",
        "archived": false,
        "tickets": [
            { "number": 1, "title": "The store", "body": "Build the store.\n", "blockers": [], "status": "not-started", "notes": [] },
            {
                "number": 2,
                "title": "The tab",
                "body": "Show it.\n",
                "blockers": [1],
                "status": "not-started",
                "notes": [{ "author": "agent", "text": "Decided on one socket.", "at": at }],
            },
        ],
    });
    assert_eq!(*epic, expected);
    assert_eq!(set[&repo_id], expected);

    cli.ok(&other, &["epic", "add", "other", "--title", "Other", "--brief", "-"], "Other brief\n");
    let elsewhere = changed(&mut socket, 1).await;
    assert_eq!(keys(&elsewhere), HashSet::from([other_id.as_str()]));
    assert_eq!(elsewhere[&other_id]["slug"], "other");

    server.restart().await;
    let mut socket = device(server.port).await;
    assert_eq!(open(&mut socket, &worktree).await, worktree_id);
    assert_eq!(subscribe(&mut socket, &worktree_id).await, json!([expected]));
    assert_eq!(subscribe(&mut socket, &plain_id).await, json!([]));
    cli.ok(&repo, &["ticket", "set-body", "loop/1", "-"], "Build the store first.\n");
    let edited = changed(&mut socket, 1).await;
    assert_eq!(edited[&worktree_id]["tickets"][0]["body"], "Build the store first.\n");
}

#[tokio::test]
async fn a_devices_edits_are_recorded_as_the_events_the_cli_writes() {
    let server = Server::with_config("loop-edits", "[[rig]]\nname = 'Chosen'\nagent = 'codex'\n").await;
    let root = server.root.path().to_owned();
    let cli = Cli { data_dir: root.join("data") };
    let repo = init(&root, "repo");
    cli.ok(&repo, &["epic", "add", "loop", "--title", "The loop", "--brief", "-"], "# The loop\n");
    cli.ok(&repo, &["ticket", "add", "loop", "1", "--title", "The store", "--body", "-"], "Build the store.\n");
    cli.ok(&repo, &["note", "loop/1", "From an Agent."], "");
    let log = root.join("data/epics/loop.jsonl");
    let written = fs::read_to_string(&log).unwrap().lines().count();
    let mut socket = device(server.port).await;
    let project_id = open(&mut socket, &repo).await;
    subscribe(&mut socket, &project_id).await;

    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{}/api/epics/loop", server.port);
    let record = async |event: &Value| {
        let request = client.post(&url).header("Content-Type", "application/json").body(event.to_string());
        let response = request.send().await.unwrap();
        (response.status().as_u16(), response.text().await.unwrap())
    };
    let edits = [
        json!({ "kind": "brief.set", "brief": "# The loop, edited\n" }),
        json!({ "kind": "setup.set", "command": "" }),
        json!({ "kind": "ticket.added", "ticket": 2, "title": "The tab", "body": "Show it.\n", "blockers": [1] }),
        json!({ "kind": "ticket.body.set", "ticket": 1, "body": "Build the store first.\n" }),
        json!({ "kind": "blockers.set", "ticket": 1, "blockers": [] }),
        json!({ "kind": "ticket.tags.set", "ticket": 1, "tags": ["routine", "judgment", "frontend-design"] }),
        json!({ "kind": "ticket.rig.set", "ticket": 1, "rig": "Chosen" }),
        json!({ "kind": "ticket.rig.set", "ticket": 1, "rig": null }),
        json!({ "kind": "note.added", "ticket": 1, "author": "user", "text": "From the user." }),
        json!({ "kind": "epic.archived" }),
    ];
    for edit in &edits {
        let mut request = edit.clone();
        if request["kind"] == "note.added" { request["author"] = json!("david"); }
        assert_eq!(record(&request).await, (204, String::new()), "{request}");
        received(&mut socket, "epic.changed").await;
    }
    let device_only = "a Device records only the user's edits; Epics come from the CLI";
    let refusals = [
        (json!({ "kind": "blockers.set", "ticket": 1, "blockers": [2] }), 400, "those Blockers would make a cycle: loop/1 is blocked by loop/2, which is blocked by loop/1"),
        (json!({ "kind": "ticket.body.set", "ticket": 2, "body": " \n" }), 400, "the body is empty"),
        (json!({ "kind": "ticket.tags.set", "ticket": 1, "tags": ["routine", "routine"] }), 400, "Ticket tags must be unique"),
        (json!({ "kind": "ticket.rig.set", "ticket": 1, "rig": "Missing" }), 400, "there is no Rig Missing in the config"),
        (json!({ "kind": "ticket.rig.set", "ticket": 9, "rig": null }), 400, "loop has no Ticket 9"),
        (json!({ "kind": "note.added", "ticket": 1, "author": "agent", "text": "Posing." }), 403, device_only),
        (json!({ "kind": "epic.added", "slug": "loop", "title": "T", "brief": "B", "project": "/" }), 403, device_only),
        (json!({ "kind": "ticket.merged", "ticket": 1 }), 403, device_only),
    ];
    for (event, status, error) in refusals {
        assert_eq!(record(&event).await, (status, error.to_owned()), "{event}");
    }

    let recorded: Vec<Value> = fs::read_to_string(&log)
        .unwrap()
        .lines()
        .skip(written)
        .map(|line| {
            let mut entry: Value = serde_json::from_str(line).unwrap();
            assert!(entry.as_object_mut().unwrap().remove("at").unwrap().is_u64(), "{line}");
            entry
        })
        .collect();
    assert_eq!(recorded, edits);
    let ticket = cli.ok(&repo, &["ticket", "loop/1"], "");
    assert!(ticket.ends_with("Build the store first.\n\n## Notes\n\n- agent: From an Agent.\n- user: From the user.\n"), "{ticket}");
}
