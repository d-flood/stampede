use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use axum::{Json, extract::State, http::{HeaderMap, StatusCode, header}, response::{IntoResponse, Response}};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::watch;

use super::serve::{Failure, Artifact};
use crate::{config::Config, files, paths};

const LIMIT: usize = 1024 * 1024;
type Versions = BTreeMap<String, BTreeMap<String, Value>>;

pub(super) struct Store {
    data_dir: PathBuf,
    suffix: String,
    config: watch::Receiver<Arc<Config>>,
    writes: Mutex<()>,
}

impl Store {
    pub(super) fn new(data_dir: &Path, host_id: &str, config: watch::Receiver<Arc<Config>>) -> io::Result<Self> {
        let id = host_id.get(..6).filter(|id| id.bytes().all(|c| c.is_ascii_hexdigit()))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Invalid host-id"))?;
        Ok(Self { data_dir: data_dir.to_owned(), suffix: format!("-{id}.json"), config, writes: Mutex::new(()) })
    }

    fn viewer_path(&self, project: &Path, root: &Path) -> Result<PathBuf, Failure> {
        if !root.join("index.html").is_file() { return Err(forbidden()); }
        let dir = root.with_added_extension("state");
        let parent = dir.parent().unwrap();
        if paths::canonicalize(parent).map_err(files::failure)? != parent || !parent.starts_with(project) {
            return Err(forbidden());
        }
        let config = self.config.borrow();
        let name: String = config.name.as_deref().unwrap_or("Stampede").chars().take(48)
            .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
        let file = dir.join(format!("{name}{}", self.suffix));
        match fs::symlink_metadata(&dir) {
            Ok(meta) if meta.is_dir() && paths::canonicalize(&dir).map_err(files::failure)? == dir => {}
            Ok(_) => return Err(forbidden()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(files::failure(e)),
        }
        if fs::symlink_metadata(&file).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
            && let Some(renamed) = fs::read_dir(&dir).into_iter().flatten().flatten().find(|entry| {
                entry.file_type().is_ok_and(|kind| kind.is_file()) && entry.file_name().to_str().is_some_and(|name| name.ends_with(&self.suffix))
            })
        {
            fs::rename(renamed.path(), &file).map_err(files::failure)?;
        }
        Ok(file)
    }

    pub(super) fn saved(&self, project: &Path, root: &Path) -> bool {
        let _write = self.writes.lock().unwrap();
        self.viewer_path(project, root).is_ok_and(|path| fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()))
    }

    pub(super) fn clear(&self, project: &Path, root: &Path) -> Result<(), Failure> {
        let _write = self.writes.lock().unwrap();
        let path = self.viewer_path(project, root)?;
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(files::failure(error)),
        }
        match fs::remove_dir(path.parent().unwrap()) {
            Ok(()) => Ok(()),
            Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty) => Ok(()),
            Err(error) => Err(files::failure(error)),
        }
    }
}

pub(crate) fn within_state(root: &Path, file: &Path) -> bool {
    file.strip_prefix(root).is_ok_and(|rel| rel.components().any(|part| {
        Path::new(part.as_os_str()).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("state"))
    }))
}

fn forbidden() -> Failure { (StatusCode::FORBIDDEN, "Cannot access this Artifact's store.".into()) }
fn too_large() -> Failure { (StatusCode::PAYLOAD_TOO_LARGE, "Artifact state exceeds 1 MB.".into()) }

fn read(path: &Path) -> Result<Versions, Failure> {
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_file() || paths::canonicalize(path).map_err(files::failure)? != path => return Err(forbidden()),
        Ok(meta) if meta.len() > LIMIT as u64 => return Err(too_large()),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Versions::new()),
        Err(e) => return Err(files::failure(e)),
    }
    let mut bytes = Vec::new();
    fs::File::open(path).and_then(|f| f.take(LIMIT as u64 + 1).read_to_end(&mut bytes)).map_err(files::failure)?;
    if bytes.len() > LIMIT { return Err(too_large()); }
    serde_json::from_slice(&bytes).map_err(|e| files::failure(e.into()))
}

fn save(artifact: &Artifact, path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path.parent().unwrap();
    if !dir.exists() {
        if dir.file_name().is_some_and(|name| name.to_string_lossy().starts_with('.')) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "An Artifact store needs a visible state folder."));
        }
        fs::create_dir(dir)?;
    }
    // Stage outside the Project so partial writes never reach its watcher or sync service.
    let publish = |staging: &Path| -> io::Result<()> {
        let mut temp = tempfile::NamedTempFile::new_in(staging)?;
        temp.write_all(bytes)?;
        temp.persist(path)?;
        Ok(())
    };
    if artifact.store.data_dir.starts_with(&artifact.project) {
        return publish(artifact.project.parent().ok_or_else(|| io::Error::other("No staging directory outside the Project."))?);
    }
    match publish(&artifact.store.data_dir) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => publish(artifact.project.parent().ok_or(e)?),
        result => result,
    }
}

pub(super) async fn script() -> impl IntoResponse {
    ([("content-type", "text/javascript; charset=utf-8"), ("cache-control", "no-store"),
      ("cross-origin-resource-policy", "same-origin")], include_str!("store.js"))
}

#[derive(Deserialize)]
pub(super) struct Key { version: String, key: String }

#[derive(Deserialize)]
pub(super) struct Set { #[serde(flatten)] key: Key, value: Value }

fn same_origin(artifact: &Artifact, headers: &HeaderMap) -> Result<(), Failure> {
    if headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) != Some(&artifact.origin) { return Err(forbidden()); }
    Ok(())
}

pub(super) async fn get(State(artifact): State<Arc<Artifact>>, headers: HeaderMap, Json(key): Json<Key>) -> Result<Response, Failure> {
    same_origin(&artifact, &headers)?;
    files::blocking(move || {
        let _write = artifact.store.writes.lock().unwrap();
        let state = read(&artifact.store.viewer_path(&artifact.project, &artifact.root)?)?;
        Ok(match state.get(&key.version).and_then(|version| version.get(&key.key)) {
            Some(value) => Json(value).into_response(),
            None => StatusCode::NO_CONTENT.into_response(),
        })
    }).await
}

pub(super) async fn set(State(artifact): State<Arc<Artifact>>, headers: HeaderMap, Json(input): Json<Set>) -> Result<Response, Failure> {
    same_origin(&artifact, &headers)?;
    files::blocking(move || {
        let _write = artifact.store.writes.lock().unwrap();
        let path = artifact.store.viewer_path(&artifact.project, &artifact.root)?;
        let mut state = read(&path)?;
        state.entry(input.key.version).or_default().insert(input.key.key, input.value);
        let mut bytes = serde_json::to_vec_pretty(&state).map_err(|e| files::failure(e.into()))?;
        bytes.push(b'\n');
        if bytes.len() > LIMIT { return Err(too_large()); }
        save(&artifact, &path, &bytes).map_err(files::failure)?;
        Ok(StatusCode::NO_CONTENT.into_response())
    }).await
}
