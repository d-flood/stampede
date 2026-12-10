use std::{
    net::IpAddr,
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
        let default = if url.scheme() == "https" { 443 } else { 80 };
        Some((Self { host: url.host_str()?.to_owned(), port: url.port() }, default))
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

    /// Whether a request carries exactly one Tailscale login this Host allows.
    pub async fn admits(&self, headers: &HeaderMap) -> bool {
        let mut logins = headers.get_all("tailscale-user-login").iter();
        let (Some(value), None) = (logins.next(), logins.next()) else { return false };
        let Some(login) = value.to_str().ok().filter(|login| !login.is_empty()).and_then(decoded) else { return false };
        if !self.allows_login(&login) {
            self.refresh().await;
        }
        self.allows_login(&login)
    }

    /// Whether a browser at `url` reaches this Host, as `guard` would judge the Host header it sends.
    pub async fn serves(&self, url: &Url) -> bool {
        let Some(host) = url.host_str() else { return false };
        let address = Address { host: host.to_owned(), port: url.port() };
        if self.kind(&address, HOST_DEFAULTS).is_none() {
            self.refresh().await;
        }
        self.kind(&address, HOST_DEFAULTS).is_some()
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
        if let Some(status) = status {
            tailnet.owner = owner(&status).map(str::to_owned);
        }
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
    if matches!(kind, AddressKind::Tailnet) || forwarded_from_tailnet(request.headers()) {
        if addresses.admits(request.headers()).await && addresses.kind(&host, HOST_DEFAULTS).is_some() {
            return next.run(request).await;
        }
        let logins: Vec<_> = request.headers().get_all("tailscale-user-login").iter().collect();
        let who = if logins.is_empty() {
            "none sent".to_owned()
        } else {
            logins.iter()
                .map(|value| value.to_str().map_or_else(|_| "<invalid login>".to_owned(), |login| decoded(login).unwrap_or_else(|| login.to_owned())))
                .collect::<Vec<_>>()
                .join(", ")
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

/// Whether the browser itself reached this Host at a loopback address, rather than through Tailscale Serve or a
/// reverse proxy that connects from loopback on its behalf.
pub fn loopback(headers: &HeaderMap) -> bool {
    let local = |address: &Address| matches!(address.host.as_str(), "127.0.0.1" | "localhost" | "[::1]");
    let forwarded = ["x-forwarded-for", "x-forwarded-host", "forwarded", "x-real-ip", "tailscale-user-login"];
    asked(headers).is_some_and(|(host, origin)| local(&host) && origin.is_none_or(|(origin, _)| local(&origin)))
        && !forwarded.iter().any(|name| headers.contains_key(*name))
}

// Tailscale Serve keeps the client's Host but always replaces X-Forwarded-For with the peer's tailnet address.
fn forwarded_from_tailnet(headers: &HeaderMap) -> bool {
    headers.get_all("x-forwarded-for").iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|entry| entry.trim().parse().ok())
        .any(|ip: IpAddr| match ip {
            IpAddr::V4(ip) => ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64,
            IpAddr::V6(ip) => ip.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
        })
}

fn decoded(login: &str) -> Option<String> {
    if !login.contains("=?") {
        return Some(login.to_owned());
    }
    let hex = |byte: Option<u8>| char::from(byte?).to_digit(16);
    let mut bytes = Vec::new();
    for word in login.split_ascii_whitespace() {
        let (charset, text) = word.strip_prefix("=?")?.strip_suffix("?=")?.split_once('?')?;
        let text = text.strip_prefix("q?").or_else(|| text.strip_prefix("Q?"))?;
        if !charset.eq_ignore_ascii_case("utf-8") {
            return None;
        }
        let mut text = text.bytes();
        while let Some(byte) = text.next() {
            match byte {
                b'_' => bytes.push(b' '),
                b'=' => bytes.push((hex(text.next())? << 4 | hex(text.next())?) as u8),
                b'!'..=b'~' if byte != b'?' => bytes.push(byte),
                _ => return None,
            }
        }
    }
    String::from_utf8(bytes).ok()
}

fn refused() -> Response {
    (StatusCode::FORBIDDEN, "Stampede answers only requests addressed to this Host.\n").into_response()
}

async fn served(port: u16) -> Option<Vec<Address>> {
    let status = tailscale_status(&["serve", "status", "--json"]).await?;
    Some(proxied(&status, port).filter_map(Address::parse).collect())
}

pub(crate) async fn tailscale_status(args: &[&str]) -> Option<Value> {
    let mut command = Command::new(crate::programs::resolve("tailscale", None));
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    let status = command.args(args)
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
