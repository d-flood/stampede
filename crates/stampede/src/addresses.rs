use std::{
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header, uri::Authority},
    middleware::Next,
    response::{IntoResponse, Response},
};
use reqwest::Url;
use serde_json::Value;
use tokio::{process::Command, sync::watch, time::timeout};

use crate::config::Config;

const REFRESH: Duration = Duration::from_secs(5);
const HOST_DEFAULTS: &[u16] = &[80, 443];

#[derive(Clone, Debug, PartialEq)]
pub struct Address {
    host: String,
    port: Option<u16>,
}

impl Address {
    pub fn parse(text: &str) -> Option<Self> {
        let authority: Authority = text.parse().ok()?;
        if authority.as_str().contains('@') || authority.host().is_empty() {
            return None;
        }
        Some(Self { host: authority.host().to_ascii_lowercase(), port: authority.port_u16() })
    }

    fn origin(text: &str) -> Option<(Self, u16)> {
        let url = Url::parse(text).ok()?;
        let bare = url.username().is_empty() && url.password().is_none() && url.path() == "/" && url.query().is_none() && url.fragment().is_none() && !text.ends_with('/');
        if !matches!(url.scheme(), "http" | "https") || !bare {
            return None;
        }
        Some((Self { host: url.host_str()?.to_owned(), port: url.port() }, url.port_or_known_default()?))
    }

    fn matches(&self, other: &Self, defaults: &[u16]) -> bool {
        self.host == other.host
            && match (self.port, other.port) {
                (a, b) if a == b => true,
                (Some(port), None) | (None, Some(port)) => defaults.contains(&port),
                _ => false,
            }
    }
}

pub struct Addresses {
    port: u16,
    config: watch::Receiver<Arc<Config>>,
    tailnet: Mutex<Tailnet>,
    checked: tokio::sync::Mutex<Option<Instant>>,
}

#[derive(Default)]
struct Tailnet {
    names: Vec<Address>,
    owner: Option<String>,
}

enum AddressKind {
    Local,
    Tailnet,
}

impl Addresses {
    pub fn new(port: u16, config: watch::Receiver<Arc<Config>>) -> Arc<Self> {
        let addresses = Arc::new(Self { port, config, tailnet: Mutex::default(), checked: tokio::sync::Mutex::default() });
        let startup = Arc::clone(&addresses);
        tokio::spawn(async move { startup.refresh().await });
        addresses
    }

    fn kind(&self, address: &Address, defaults: &[u16]) -> Option<AddressKind> {
        let loopback = ["127.0.0.1", "localhost", "[::1]"].map(|host| Address { host: host.to_owned(), port: Some(self.port) });
        let config = self.config.borrow();
        if loopback.iter().chain(&config.addresses).any(|known| known.matches(address, defaults)) {
            return Some(AddressKind::Local);
        }
        self.tailnet.lock().unwrap().names.iter().any(|name| name.matches(address, defaults)).then_some(AddressKind::Tailnet)
    }

    fn allows_login(&self, login: &str) -> bool {
        let config = self.config.borrow();
        let tailnet = self.tailnet.lock().unwrap();
        tailnet.owner.iter().chain(&config.tailnet_users)
            .any(|allowed| !allowed.is_empty() && allowed.eq_ignore_ascii_case(login))
    }

    async fn refresh(&self) {
        let mut checked = self.checked.lock().await;
        if checked.is_some_and(|at| at.elapsed() < REFRESH) {
            return;
        }
        let (names, status) = tokio::join!(served(self.port), tailscale_status(&["status", "--json"]));
        let mut tailnet = self.tailnet.lock().unwrap();
        if let Some(names) = names {
            tailnet.names = names;
        }
        tailnet.owner = status.as_ref().and_then(owner).map(str::to_owned);
        *checked = Some(Instant::now());
    }
}

pub async fn guard(State(addresses): State<Arc<Addresses>>, request: Request, next: Next) -> Response {
    let Some((host, origin)) = asked(request.headers()) else {
        return refused();
    };
    if addresses.kind(&host, HOST_DEFAULTS).is_none() {
        addresses.refresh().await;
    }
    let Some(kind) = addresses.kind(&host, HOST_DEFAULTS) else {
        return refused();
    };
    if origin.is_some_and(|(origin, default)| addresses.kind(&origin, &[default]).is_none()) {
        return refused();
    }
    if matches!(kind, AddressKind::Tailnet) {
        let logins: Vec<_> = request.headers().get_all("tailscale-user-login").iter().collect();
        if let [value] = logins.as_slice()
            && let Ok(login) = value.to_str()
            && !login.is_empty()
        {
            if !addresses.allows_login(login) {
                addresses.refresh().await;
            }
            if matches!(addresses.kind(&host, HOST_DEFAULTS), Some(AddressKind::Tailnet)) && addresses.allows_login(login) {
                return next.run(request).await;
            }
        }
        let who = if logins.is_empty() {
            "none sent".to_owned()
        } else {
            logins.iter().map(|value| value.to_str().unwrap_or("<invalid login>")).collect::<Vec<_>>().join(", ")
        };
        return (StatusCode::FORBIDDEN, format!("Stampede refused Tailscale login: {who}. Allowed logins are configured in tailnet_users.\n")).into_response();
    }
    next.run(request).await
}

fn asked(headers: &HeaderMap) -> Option<(Address, Option<(Address, u16)>)> {
    let mut hosts = headers.get_all(header::HOST).iter();
    let host = Address::parse(hosts.next()?.to_str().ok()?)?;
    if hosts.next().is_some() {
        return None;
    }
    let mut origins = headers.get_all(header::ORIGIN).iter();
    let origin = match origins.next() {
        None => None,
        Some(value) => Some(Address::origin(value.to_str().ok()?)?),
    };
    if origins.next().is_some() {
        return None;
    }
    Some((host, origin))
}

fn refused() -> Response {
    (StatusCode::FORBIDDEN, "Stampede answers only requests addressed to this Host.\n").into_response()
}

async fn served(port: u16) -> Option<Vec<Address>> {
    let status = tailscale_status(&["serve", "status", "--json"]).await?;
    Some(proxied(&status, port).filter_map(Address::parse).collect())
}

pub(crate) async fn tailscale_status(args: &[&str]) -> Option<Value> {
    let status = Command::new("tailscale")
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = timeout(Duration::from_secs(3), status).await.ok()?.ok()?;
    if !output.status.success() {
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

pub(crate) fn owner(status: &Value) -> Option<&str> {
    if status["Self"]["Tags"].as_array().is_some_and(|tags| !tags.is_empty()) {
        return None;
    }
    let id = status["Self"]["UserID"].as_u64()?;
    status["User"][id.to_string()]["LoginName"].as_str().filter(|login| !login.is_empty())
}

pub fn proxied(status: &Value, port: u16) -> impl Iterator<Item = &str> {
    let target = format!("http://127.0.0.1:{port}");
    std::iter::once(status).chain(status["Foreground"].as_object().into_iter().flat_map(|configs| configs.values()))
        .flat_map(|config| config["Web"].as_object().into_iter().flatten())
        .filter(move |(_, server)| server["Handlers"]["/"]["Proxy"] == target)
        .map(|(name, _)| name.as_str())
}
