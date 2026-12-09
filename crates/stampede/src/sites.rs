use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use axum::{
    Json, Router,
    extract::{Path as Param, State},
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use reqwest::Url;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{AppState, browser, config::Config, files, paths};

mod store;

type Failure = (StatusCode, String);

const POLICY: &str = "default-src 'self' 'unsafe-inline' data: blob:; form-action 'self'";
const RESERVED: &str = "__stampede";

/// Serves each Site to each Device on an origin of its own, and remembers which Sites may reach the outside network.
pub struct Sites {
    file: PathBuf,
    store: Arc<store::Store>,
    state: Mutex<Switches>,
    served: tokio::sync::Mutex<HashMap<(String, String, String), browser::Endpoint>>,
}

#[derive(Default)]
struct Switches {
    allowed: BTreeMap<String, BTreeSet<String>>,
    live: HashMap<(String, String), Arc<AtomicBool>>,
}

struct Site {
    origin: String,
    project: PathBuf,
    store: Arc<store::Store>,
    root: PathBuf,
    internet: Arc<AtomicBool>,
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

impl Sites {
    pub fn load(data_dir: &Path, host_id: &str, config: tokio::sync::watch::Receiver<Arc<Config>>) -> io::Result<Self> {
        let file = data_dir.join("site-internet.json");
        let allowed = match fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                eprintln!("cannot read {}: {error}", file.display());
                BTreeMap::new()
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => return Err(error),
        };
        let store = Arc::new(store::Store::new(data_dir, host_id, config)?);
        Ok(Self { file, store, state: Mutex::new(Switches { allowed, live: HashMap::new() }), served: Default::default() })
    }

    fn switch(&self, project: &str, path: &str) -> Arc<AtomicBool> {
        let mut state = self.state.lock().unwrap();
        let allowed = state.allowed.get(project).is_some_and(|paths| paths.contains(path));
        Arc::clone(state.live.entry((project.to_owned(), path.to_owned())).or_insert_with(|| Arc::new(AtomicBool::new(allowed))))
    }

    fn allow(&self, project: &str, path: &str, allowed: bool) -> io::Result<()> {
        let switch = self.switch(project, path);
        let mut state = self.state.lock().unwrap();
        if allowed {
            state.allowed.entry(project.to_owned()).or_default().insert(path.to_owned());
        } else if let Some(paths) = state.allowed.get_mut(project) {
            paths.remove(path);
            if paths.is_empty() {
                state.allowed.remove(project);
            }
        }
        if let Some(dir) = self.file.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = self.file.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(&state.allowed)?)?;
        fs::rename(tmp, &self.file)?;
        switch.store(allowed, Ordering::Relaxed);
        Ok(())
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
            let site = Arc::new(Site { root, project: project_root, internet, origin: origin.to_owned(), store: self.store.clone() });
            Router::new()
                .route("/__stampede/store.js", get(store::script))
                .route("/__stampede/store", post(store::get).put(store::set))
                .route("/", get(serve)).route("/{*path}", get(serve)).with_state(site)
        })
        .await?;
        let origin = endpoint.origin.clone();
        served.insert(key, endpoint);
        Ok(origin)
    }
}

/// The Site folder `path` names in the Project, with its path in the Project's own spelling.
async fn site(root: PathBuf, path: &str) -> Result<(PathBuf, String), Failure> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        let dir = files::resolve(&root, &path)?;
        if dir == root || store::within_state(&root, &dir) {
            return Err((StatusCode::FORBIDDEN, "Choose a Site folder inside the Project.".into()));
        }
        if !dir.join("index.html").is_file() {
            return Err((StatusCode::NOT_FOUND, format!("{path} has no index.html")));
        }
        let key = dir.strip_prefix(&root).ok().and_then(paths::wire).unwrap_or_default();
        Ok((dir, key))
    })
    .await
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
}

pub async fn open(State(state): State<AppState>, headers: HeaderMap, Json(input): Json<Open>) -> Result<Json<Value>, Failure> {
    let device = browser::device(&headers)?;
    let project = files::root(&state, &input.project_id)?;
    let (dir, path) = site(project.clone(), &input.path).await?;
    let internet = state.sites.switch(&input.project_id, &path).load(Ordering::Relaxed);
    let origin = state.sites.open(&device, &input.project_id, &path, dir, project).await?;
    Ok(Json(json!({ "url": format!("{origin}/"), "internet": internet })))
}

pub async fn internet(State(state): State<AppState>, headers: HeaderMap, Json(input): Json<Internet>) -> Result<StatusCode, Failure> {
    browser::device(&headers)?;
    let (_, path) = site(files::root(&state, &input.project_id)?, &input.path).await?;
    state.sites.allow(&input.project_id, &path, input.allowed).map_err(files::failure)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn serve(State(site): State<Arc<Site>>, path: Option<Param<String>>, uri: Uri, headers: HeaderMap) -> Response {
    let path = path.map(|Param(path)| path).unwrap_or_default();
    let mut response = if path == RESERVED || path.starts_with(&format!("{RESERVED}/")) {
        StatusCode::NOT_FOUND.into_response()
    } else {
        file(&site, path, &uri, headers).await
    };
    let headers = response.headers_mut();
    if !site.internet.load(Ordering::Relaxed) {
        headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(POLICY));
    }
    headers.insert("cross-origin-resource-policy", HeaderValue::from_static("same-origin"));
    response
}

async fn file(site: &Site, path: String, uri: &Uri, headers: HeaderMap) -> Response {
    let root = site.root.clone();
    let found = tokio::task::spawn_blocking(move || {
        let mut file = files::resolve(&root, &path)?;
        if file.is_dir() {
            if !(path.is_empty() || path.ends_with('/')) {
                return Ok(None);
            }
            file = files::resolve(&root, &format!("{path}index.html"))?;
        }
        if file.parent().is_some_and(|dir| store::within_state(&root, dir)) {
            return Err((StatusCode::FORBIDDEN, "Site state is private.".into()));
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
        let script = format!(r#"<script src="{}/__stampede/store.js"></script>"#, site.origin);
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
