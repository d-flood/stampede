use std::{fs, time::Duration};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

use crate::common::Server;

use tokio_tungstenite::{
    connect_async,
    tungstenite::{Error, client::IntoClientRequest},
};

#[tokio::test]
async fn only_requests_addressed_to_the_host_are_served() {
    let server = Server::with_config("addresses-", "addresses = [\"stampede.example.com\"]\n").await;
    let base = format!("http://127.0.0.1:{}", server.port);
    let client = reqwest::Client::new();

    let mut upgrade = format!("ws://127.0.0.1:{}/ws", server.port).into_client_request().unwrap();
    upgrade.headers_mut().insert("origin", "http://evil.example".parse().unwrap());
    match connect_async(upgrade).await {
        Err(Error::Http(response)) => assert_eq!(response.status(), 403),
        other => panic!("foreign WebSocket upgrade was not refused: {:?}", other.map(|(_, response)| response.status())),
    }

    let fetch = format!("{base}/api/projects/missing/git/fetch");
    let refused = [
        client.post(&fetch).header("origin", "http://evil.example"),
        client.get(format!("{base}/api/version")).header("host", "evil.example"),
        client.post(&fetch).header("origin", "null"),
        client.get(format!("{base}/api/version")).header("host", "stampede.example.com").header("origin", "https://stampede.example.com:8443"),
    ];
    for request in refused {
        assert_eq!(request.send().await.unwrap().status(), 403);
    }

    let served = [
        client.get(format!("{base}/api/version")),
        client.get(format!("{base}/api/version")).header("host", "stampede.example.com").header("origin", "https://stampede.example.com"),
    ];
    for request in served {
        assert_eq!(request.send().await.unwrap().status(), 200);
    }
}

#[tokio::test]
async fn tailnet_requests_require_an_allowed_login() {
    let root = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    let path = {
    let script = root.path().join("tailscale");
    fs::write(&script, r#"#!/bin/sh
case "$*" in
    "serve status --json")
        port=$(ps -ww -o args= -p "$PPID" | sed -n 's/.*--port \([0-9]*\).*/\1/p')
        printf '{"Web":{"host.example.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:%s"}}}}}\n' "$port"
        ;;
    "status --json")
        printf '{"Self":{"UserID":42},"User":{"42":{"LoginName":"owner@example.com"}}}\n'
        ;;
    *) exit 1 ;;
esac
"#).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    std::env::join_paths(std::iter::once(root.path().to_owned()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))).unwrap()
    };
    #[cfg(windows)]
    let path = {
        crate::common::fake_program(root.path(), "tailscale");
        std::env::join_paths(std::iter::once(root.path().to_owned()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))).unwrap()
    };
    let server = Server::with_env("tailnet-users-", "tailnet_users = [\"josé@example.com\"]\n", vec![("PATH", path), ("STAMPEDE_FAKE_TAILSCALE_ROOT", root.path().as_os_str().to_owned())]).await;
    let client = reqwest::Client::new();
    let base = format!("http://127.0.0.1:{}/api/version", server.port);
    let request = || client.get(&base).header("host", "host.example.ts.net");
    let forwarded = || client.get(&base).header("x-forwarded-for", "100.101.102.103");
    let login = "tailscale-user-login";

    for (request, who) in [
        (request().header(login, "other@example.com"), "other@example.com"),
        (request(), "none"),
        (request().header(login, "owner@example.com").header(login, "other@example.com"), "other@example.com"),
        (forwarded().header(login, "other@example.com"), "other@example.com"),
    ] {
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), 403);
        let body = response.text().await.unwrap();
        assert!(body.contains("tailnet_users") && body.contains(who), "{body}");
    }
    assert_eq!(request().header(login, "OWNER@example.com").send().await.unwrap().status(), 200);
    assert_eq!(forwarded().header(login, "owner@example.com").send().await.unwrap().status(), 200);
    assert_eq!(request().header(login, "=?utf-8?q?jos=C3=A9@example.com?=").send().await.unwrap().status(), 200);
    assert_eq!(client.get(&base).send().await.unwrap().status(), 200);

    let upgrade = || {
        let mut request = format!("ws://127.0.0.1:{}/ws", server.port).into_client_request().unwrap();
        request.headers_mut().insert("host", "host.example.ts.net".parse().unwrap());
        request.headers_mut().insert("origin", "https://host.example.ts.net".parse().unwrap());
        request
    };
    assert!(matches!(connect_async(upgrade()).await, Err(Error::Http(response)) if response.status() == 403));
    let mut owner_upgrade = upgrade();
    owner_upgrade.headers_mut().insert(login, "owner@example.com".parse().unwrap());
    let (_, response) = connect_async(owner_upgrade).await.unwrap();
    assert_eq!(response.status(), 101);

    fs::write(server.root.path().join("config.toml"), "tailnet_users = [\"alice@example.com\"]\n").unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if request().header(login, "Alice@example.com").send().await.unwrap().status() == 200 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }).await.expect("live tailnet_users config was not applied");
}
