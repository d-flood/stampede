use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs, io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use axum::{
    Json, Router,
    extract::{Path as Param, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use reqwest::Url;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{AppState, addresses::Addresses, browser, config::Config, files, projects::List};

use super::store;

pub(super) type Failure = (StatusCode, String);

const POLICY: &str = "default-src 'self' 'unsafe-inline' data: blob:; form-action 'self'";
const RESERVED: &str = "__stampede";

/// Serves each Artifact on its own origin and remembers which may reach the internet.
pub struct ArtifactServer {
    file: PathBuf,
    store: Arc<store::Store>,
    state: Mutex<Switches>,
    served: tokio::sync::Mutex<HashMap<(String, String, String), browser::Endpoint>>,
    addresses: Arc<Addresses>,
}

#[derive(Default)]
struct Switches {
    allowed: BTreeMap<String, BTreeSet<String>>,
    live: HashMap<(String, String), Arc<AtomicBool>>,
}

pub(super) struct Artifact {
    pub(super) origin: String,
    pub(super) project: PathBuf,
    pub(super) store: Arc<store::Store>,
    pub(super) root: PathBuf,
    internet: Arc<AtomicBool>,
    addresses: Arc<Addresses>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Open {
    project_id: String,
    path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Internet {
    project_id: String,
    path: String,
    allowed: bool,
}

impl ArtifactServer {
    pub fn load(data_dir: &Path, host_id: &str, config: tokio::sync::watch::Receiver<Arc<Config>>, addresses: Arc<Addresses>) -> io::Result<Self> {
        let file = data_dir.join("artifact-internet.json");
        let allowed = match fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                eprintln!("cannot read {}: {error}", file.display());
                BTreeMap::new()
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => return Err(error),
        };
        let store = Arc::new(store::Store::new(data_dir, host_id, config)?);
        Ok(Self { file, store, state: Mutex::new(Switches { allowed, live: HashMap::new() }), served: Default::default(), addresses })
    }

    /// Stops serving the Artifacts of Projects that close.
    pub fn follow(self: &Arc<Self>, mut projects: tokio::sync::watch::Receiver<List>) {
        let artifacts = Arc::clone(self);
        tokio::spawn(async move {
            while projects.changed().await.is_ok() {
                let open = projects.borrow_and_update().clone();
                artifacts.served.lock().await.retain(|(_, project, _), _| open.iter().any(|open| open.id == *project));
            }
        });
    }

    fn switch(&self, project: &str, path: &str) -> Arc<AtomicBool> {
        let mut state = self.state.lock().unwrap();
        let allowed = state.allowed.get(project).is_some_and(|paths| paths.contains(path));
        Arc::clone(state.live.entry((project.to_owned(), path.to_owned())).or_insert_with(|| Arc::new(AtomicBool::new(allowed))))
    }

    fn save_switches(&self, allowed: &BTreeMap<String, BTreeSet<String>>) -> io::Result<()> {
        if let Some(dir) = self.file.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = self.file.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(allowed)?)?;
        fs::rename(tmp, &self.file)
    }

    /// Whether the Artifact at `path` may reach the internet.
    pub(crate) fn allowed(&self, project: &str, path: &str) -> bool {
        self.state.lock().unwrap().allowed.get(project).is_some_and(|paths| paths.contains(path))
    }

    fn allow(&self, project: &str, path: &str, allowed: bool) -> io::Result<()> {
        let mut state = self.state.lock().unwrap();
        let mut next = state.allowed.clone();
        if allowed {
            next.entry(project.to_owned()).or_default().insert(path.to_owned());
        } else if let Some(paths) = next.get_mut(project) {
            paths.remove(path);
            if paths.is_empty() { next.remove(project); }
        }
        self.save_switches(&next)?;
        state.allowed = next;
        if let Some(switch) = state.live.get(&(project.to_owned(), path.to_owned())) {
            switch.store(allowed, Ordering::Relaxed);
        }
        Ok(())
    }

    pub(crate) fn move_switch(&self, project: &str, from: &str, to: Option<&str>) -> io::Result<()> {
        let mut served = self.served.blocking_lock();
        let mut state = self.state.lock().unwrap();
        let mut next = state.allowed.clone();
        let paths = next.entry(project.to_owned()).or_default();
        let allowed = paths.remove(from);
        if let Some(to) = to {
            paths.remove(to);
            if allowed { paths.insert(to.to_owned()); }
        }
        if paths.is_empty() { next.remove(project); }
        if next != state.allowed {
            self.save_switches(&next)?;
            state.allowed = next;
        }
        if let Some(switch) = state.live.remove(&(project.to_owned(), from.to_owned())) {
            switch.store(false, Ordering::Relaxed);
        }
        if let Some(to) = to {
            state.live.entry((project.to_owned(), to.to_owned())).or_insert_with(|| Arc::new(AtomicBool::new(allowed)))
                .store(allowed, Ordering::Relaxed);
        }
        served.retain(|(_, owner, path), _| owner != project || path != from);
        Ok(())
    }

    pub(crate) fn saved(&self, project: &Path, dir: &Path) -> bool {
        self.store.saved(project, dir)
    }

    pub(crate) fn clear_saved(&self, project: &Path, dir: &Path) -> Result<(), Failure> {
        self.store.clear(project, dir)
    }

    async fn open(&self, device: &Url, project: &str, path: &str, root: PathBuf, project_root: PathBuf) -> Result<String, Failure> {
        let internet = self.switch(project, path);
        let mut served = self.served.lock().await;
        let key = (device.origin().ascii_serialization(), project.to_owned(), path.to_owned());
        if let Some(endpoint) = served.get_mut(&key)
            && endpoint.alive()
        {
            return Ok(endpoint.origin.clone());
        }
        served.remove(&key);
        let endpoint = browser::Endpoint::serve(device, |origin| {
            let artifact = Arc::new(Artifact { root, project: project_root, internet, origin: origin.to_owned(), store: self.store.clone(), addresses: self.addresses.clone() });
            Router::new()
                .route("/__stampede/errors.js", get(errors))
                .route("/__stampede/store.js", get(store::script))
                .route("/__stampede/store", post(store::get).put(store::set))
                .route("/", get(serve)).route("/{*path}", get(serve)).with_state(artifact.clone())
                .layer(middleware::from_fn_with_state(artifact, guard))
        })
        .await?;
        let origin = endpoint.origin.clone();
        served.insert(key, endpoint);
        Ok(origin)
    }
}

/// The Artifact folder `path` names in the Project, with its path in the Project's own spelling.
async fn artifact(root: PathBuf, path: &str) -> Result<(PathBuf, String), Failure> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        let forbidden = || (StatusCode::FORBIDDEN, "Choose an Artifact in the Project's .stampede/artifacts folder.".into());
        let name = path.strip_prefix(super::FOLDER).and_then(|path| path.strip_prefix('/'))
            .filter(|name| super::valid(name)).ok_or_else(forbidden)?;
        let dir = super::artifact(&root, name)?;
        if super::folder(&root).is_none_or(|folder| folder.join(name) != dir) { return Err(forbidden()); }
        let key = super::wire(&root, &dir);
        Ok((dir, key))
    })
    .await
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
}

pub async fn open(State(state): State<AppState>, headers: HeaderMap, Json(input): Json<Open>) -> Result<Json<Value>, Failure> {
    let device = browser::device(&headers)?;
    let project = files::root(&state, &input.project_id)?;
    let (dir, path) = artifact(project.clone(), &input.path).await?;
    let internet = state.artifact_server.switch(&input.project_id, &path).load(Ordering::Relaxed);
    let title_dir = dir.clone();
    let title = tokio::task::spawn_blocking(move || title(&title_dir)).await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let origin = state.artifact_server.open(&device, &input.project_id, &path, dir, project).await?;
    Ok(Json(json!({ "url": format!("{origin}/"), "internet": internet, "title": title })))
}

pub async fn internet(State(state): State<AppState>, headers: HeaderMap, Json(input): Json<Internet>) -> Result<StatusCode, Failure> {
    browser::device(&headers)?;
    let (_, path) = artifact(files::root(&state, &input.project_id)?, &input.path).await?;
    state.artifact_server.allow(&input.project_id, &path, input.allowed).map_err(files::failure)?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) fn title(dir: &Path) -> String {
    let extract = || {
        let index = files::resolve(dir, "index.html").ok()?;
        let mut bytes = Vec::new();
        fs::File::open(index).ok()?.take(64 * 1024).read_to_end(&mut bytes).ok()?;
        let html = String::from_utf8_lossy(&bytes);
        let mut raw = String::new();
        let mut done = false;
        lol_html::rewrite_str(&html, lol_html::RewriteStrSettings::new()
            .append_element_content_handler(lol_html::text!("title", |chunk| {
                if !done {
                    raw.push_str(chunk.as_str());
                    done = chunk.last_in_text_node();
                }
                Ok(())
            }))).ok()?;
        let mut remaining = raw.as_str();
        let mut decoded = String::new();
        while let Some(at) = remaining.find('&') {
            decoded.push_str(&remaining[..at]);
            remaining = &remaining[at..];
            if let Some((entity, value)) = [("&amp;", "&"), ("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#39;", "'")]
                .into_iter().find(|(entity, _)| remaining.starts_with(entity))
            {
                decoded.push_str(value);
                remaining = &remaining[entity.len()..];
            } else {
                decoded.push('&');
                remaining = &remaining[1..];
            }
        }
        decoded.push_str(remaining);
        let title = decoded.split_whitespace().collect::<Vec<_>>().join(" ");
        (!title.is_empty()).then_some(title)
    };
    extract().unwrap_or_else(|| dir.file_name().unwrap_or_default().to_string_lossy().into_owned())
}

async fn errors() -> impl IntoResponse {
    (
        [("content-type", "text/javascript; charset=utf-8"), ("cache-control", "no-store"), ("cross-origin-resource-policy", "same-origin")],
        concat!(include_str!("../../../../web/src/lib/shell/frame-shortcuts.js"), include_str!("errors.js")),
    )
}

/// Answers only requests addressed to the Artifact's own origin and, over Tailscale, from a login the Host allows.
async fn guard(State(artifact): State<Arc<Artifact>>, request: Request, next: Next) -> Response {
    let (scheme, authority) = artifact.origin.split_once("://").unwrap_or_default();
    let mut hosts = request.headers().get_all(header::HOST).iter();
    let addressed = hosts.next().is_some_and(|host| host.as_bytes().eq_ignore_ascii_case(authority.as_bytes())) && hosts.next().is_none();
    if !addressed || (scheme != "http" && !artifact.addresses.admits(request.headers()).await) {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(request).await
}

async fn serve(State(artifact): State<Arc<Artifact>>, path: Option<Param<String>>, uri: Uri, headers: HeaderMap) -> Response {
    let path = path.map(|Param(path)| path).unwrap_or_default();
    let mut response = if path == RESERVED || path.starts_with(&format!("{RESERVED}/")) {
        StatusCode::NOT_FOUND.into_response()
    } else {
        file(&artifact, path, &uri, headers).await
    };
    let headers = response.headers_mut();
    if !artifact.internet.load(Ordering::Relaxed) {
        headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(POLICY));
    }
    headers.insert("cross-origin-resource-policy", HeaderValue::from_static("same-origin"));
    response
}

async fn file(artifact: &Artifact, path: String, uri: &Uri, headers: HeaderMap) -> Response {
    let root = artifact.root.clone();
    let found = tokio::task::spawn_blocking(move || {
        let mut file = files::resolve(&root, &path)?;
        if file.is_dir() {
            if !(path.is_empty() || path.ends_with('/')) {
                return Ok(None);
            }
            file = files::resolve(&root, &format!("{path}index.html"))?;
        }
        if file.parent().is_some_and(|dir| store::within_state(&root, dir)) {
            return Err((StatusCode::FORBIDDEN, "Artifact state is private.".into()));
        }
        let length = fs::metadata(&file).map_err(files::failure)?.len();
        Ok::<_, Failure>(Some((file, length)))
    })
    .await;
    let (file, length) = match found {
        Ok(Ok(Some(found))) => found,
        Ok(Ok(None)) => {
            let location = format!("{}/{}", uri.path(), uri.query().map(|query| format!("?{query}")).unwrap_or_default());
            return (StatusCode::PERMANENT_REDIRECT, [(header::LOCATION, location)]).into_response();
        }
        Ok(Err((StatusCode::FORBIDDEN, _))) => return StatusCode::FORBIDDEN.into_response(),
        Ok(Err(_)) => return StatusCode::NOT_FOUND.into_response(),
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let mime = mime_guess::from_path(&file).first_or_octet_stream();
    let content_type = if mime.type_() == "text" || matches!(mime.essence_str(), "application/javascript" | "application/json") {
        format!("{mime}; charset=utf-8")
    } else {
        mime.to_string()
    };
    if mime.essence_str() == "text/html" {
        let Ok(opened) = tokio::fs::File::open(&file).await else { return StatusCode::NOT_FOUND.into_response() };
        let script = format!(r#"<script src="{0}/__stampede/errors.js"></script><script src="{0}/__stampede/store.js"></script>"#, artifact.origin);
        let body = browser::script_body(tokio_util::io::ReaderStream::new(opened), script);
        return ([(header::CONTENT_TYPE, content_type), (header::CACHE_CONTROL, "no-store".to_owned())], body).into_response();
    }
    if length == 0 {
        return ([(header::CONTENT_TYPE, content_type), (header::CACHE_CONTROL, "no-store".to_owned())], "").into_response();
    }
    match tokio::fs::File::open(&file).await {
        Ok(opened) => crate::media::stream(opened, &content_type, "no-store", headers).await,
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}
