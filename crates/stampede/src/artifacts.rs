use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    path::{Component, Path, PathBuf},
    sync::Mutex,
    time::UNIX_EPOCH,
};

use axum::{
    Json,
    extract::{Path as Param, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{AppState, chats::sessions::SessionKey, files::{self, Failure, blocking, failure, resolve, root}, paths};

pub(crate) mod serve;
mod store;

type Order = BTreeMap<String, Vec<String>>;

pub struct Artifacts {
    file: PathBuf,
    order: Mutex<Order>,
}

impl Artifacts {
    pub fn load(data_dir: &Path) -> io::Result<Self> {
        let file = data_dir.join("artifact-order.json");
        let order = match fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                eprintln!("cannot read {}: {error}", file.display());
                Order::new()
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Order::new(),
            Err(error) => return Err(error),
        };
        Ok(Self { file, order: Mutex::new(order) })
    }

    fn update(&self, change: impl FnOnce(&mut Order)) -> Result<(), Failure> {
        let mut order = self.order.lock().unwrap();
        let mut next = order.clone();
        change(&mut next);
        if next == *order { return Ok(()); }
        let tmp = self.file.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(&next).map_err(|error| failure(error.into()))?).map_err(failure)?;
        fs::rename(tmp, &self.file).map_err(failure)?;
        *order = next;
        Ok(())
    }
}

/// The Artifacts folder's path in the Project.
pub(crate) const FOLDER: &str = ".stampede/artifacts";

/// Where the Artifacts folder belongs in the Project, whether or not it is there.
pub(crate) fn location(root: &Path) -> PathBuf {
    root.join(paths::from_wire(FOLDER))
}

fn real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

/// The Artifacts folder, when it and the folders holding it in the Project are directories rather than symlinks.
pub(crate) fn folder(root: &Path) -> Option<PathBuf> {
    let dir = location(root);
    dir.ancestors().take_while(|path| *path != root).all(real_dir).then_some(dir)
}

fn ensure_folder(root: &Path) -> Result<PathBuf, Failure> {
    let dir = location(root);
    for path in dir.ancestors().take_while(|path| *path != root).collect::<Vec<_>>().into_iter().rev() {
        if let Err(error) = fs::create_dir(path) && error.kind() != io::ErrorKind::AlreadyExists { return Err(failure(error)); }
        if !real_dir(path) { return Err((StatusCode::FORBIDDEN, format!("{FOLDER} is not a folder in the Project"))); }
    }
    Ok(dir)
}

fn bad() -> Failure { (StatusCode::BAD_REQUEST, "Not a valid Artifact name or page".to_owned()) }

fn valid(name: &str) -> bool {
    !name.contains(['/', '\\', '\0'])
        && matches!(Path::new(name).components().collect::<Vec<_>>().as_slice(), [Component::Normal(_)])
        && !name.to_ascii_lowercase().ends_with(".state")
}

fn wire(root: &Path, path: &Path) -> String {
    paths::wire(path.strip_prefix(root).unwrap()).unwrap()
}

#[derive(Clone, Serialize)]
pub(crate) struct Made {
    pub name: String,
    pub path: String,
    pub title: String,
}

/// The Artifact named `name`: a directory, not a symlink, holding an index page in the Artifacts folder.
fn find(root: &Path, name: &str) -> Option<PathBuf> {
    if !valid(name) { return None; }
    let path = folder(root)?.join(name);
    (real_dir(&path) && resolve(&path, "index.html").ok()?.is_file()).then_some(path)
}

pub(crate) fn describe(root: &Path, name: &str) -> Option<Made> {
    let path = find(root, name)?;
    Some(Made { name: name.to_owned(), path: wire(root, &path), title: serve::title(&path) })
}

pub(crate) fn changed_name(path: &str) -> Option<&str> {
    let (name, _) = path.strip_prefix(FOLDER)?.strip_prefix('/')?.split_once('/')?;
    valid(name).then_some(name)
}

fn artifact(root: &Path, name: &str) -> Result<PathBuf, Failure> {
    if !valid(name) { return Err(bad()); }
    let path = find(root, name).ok_or_else(|| (StatusCode::NOT_FOUND, format!("Artifact {name} not found")))?;
    resolve(root, &wire(root, &path))
}

fn entries(dir: &Path) -> impl Iterator<Item = Result<ignore::DirEntry, ignore::Error>> {
    WalkBuilder::new(dir).standard_filters(false).build().skip(1)
}

fn changed(dir: &Path) -> u64 {
    entries(dir).flatten()
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
        .filter_map(|entry| Some(entry.metadata().ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64))
        .max().unwrap_or_default()
}

/// When any file of the artifact at `path` last changed, if `path` names one.
pub(crate) fn modified(root: &Path, path: &str) -> Option<u64> {
    let name = path.strip_prefix(FOLDER)?.strip_prefix('/')?;
    Some(changed(&find(root, name)?))
}

#[derive(Serialize)]
struct Changer {
    id: String,
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    session: Option<SessionKey>,
}

#[derive(Serialize)]
struct Listed {
    #[serde(flatten)]
    artifact: Made,
    modified: u64,
    saved: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    chat: Option<Changer>,
}

pub async fn list(State(state): State<AppState>, Param(id): Param<String>) -> Result<Response, Failure> {
    let root = root(&state, &id)?;
    blocking(move || {
        let Some(dir) = folder(&root) else { return Ok(Json(json!([])).into_response()); };
        let order = state.artifacts.order.lock().unwrap().get(&id).cloned().unwrap_or_default();
        let mut artifacts = Vec::new();
        let mut changers = HashMap::new();
        for (path, changer) in state.snapshots.changers(&id) {
            let Some(name) = changed_name(&path) else { continue; };
            let last = changers.entry(name.to_owned()).or_insert_with(|| changer.clone());
            if changer.2 > last.2 { *last = changer; }
        }
        for entry in fs::read_dir(&dir).map_err(failure)? {
            let entry = entry.map_err(failure)?;
            let Ok(name) = entry.file_name().into_string() else { continue; };
            let Some(artifact) = describe(&root, &name) else { continue; };
            let modified = changed(&entry.path());
            let saved = state.artifact_server.saved(&root, &entry.path());
            let chat = changers.get(&name).map(|(id, title, _, session)| Changer {
                id: id.clone(),
                title: state.chats.session_chat(id).and_then(|chat| chat.title).unwrap_or_else(|| title.clone()),
                session: session.clone(),
            });
            artifacts.push(Listed { artifact, modified, saved, chat });
        }
        let position = |item: &Listed| order.iter().position(|name| *name == item.artifact.name);
        artifacts.sort_by(|a, b| position(a).cmp(&position(b))
            .then_with(|| b.modified.cmp(&a.modified))
            .then_with(|| a.artifact.name.cmp(&b.artifact.name)));
        Ok(Json(artifacts).into_response())
    }).await
}

#[derive(Deserialize)]
pub struct OrderInput { order: Vec<String> }

pub async fn order(State(state): State<AppState>, Param(id): Param<String>, Json(input): Json<OrderInput>) -> Result<Response, Failure> {
    root(&state, &id)?;
    blocking(move || {
        state.artifacts.update(|order| { order.insert(id, input.order); })?;
        Ok(StatusCode::NO_CONTENT.into_response())
    }).await
}

#[derive(Deserialize)]
pub struct Rename { name: String, to: String }

fn exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn move_folder(from: &Path, to: &Path) -> io::Result<()> {
    let from_state = from.with_added_extension("state");
    let to_state = to.with_added_extension("state");
    if exists(&to_state)? { return Err(io::ErrorKind::AlreadyExists.into()); }
    files::rename_new(from, to)?;
    if let Err(error) = files::rename_new(&from_state, &to_state) && error.kind() != io::ErrorKind::NotFound {
        files::rename_new(to, from)?;
        return Err(error);
    }
    Ok(())
}

pub async fn rename(State(state): State<AppState>, Param(id): Param<String>, Json(input): Json<Rename>) -> Result<Response, Failure> {
    let root = root(&state, &id)?;
    if !valid(&input.to) { return Err(bad()); }
    blocking(move || {
        let from = artifact(&root, &input.name)?;
        let to = from.with_file_name(&input.to);
        move_folder(&from, &to).map_err(failure)?;
        let path = wire(&root, &to);
        state.artifact_server.move_switch(&id, &wire(&root, &from), Some(&path)).map_err(failure)?;
        state.artifacts.update(|order| {
            if let Some(names) = order.get_mut(&id) {
                for name in names { if Some(name.as_str()) == from.file_name().and_then(|name| name.to_str()) { *name = input.to.clone(); } }
            }
        })?;
        Ok(Json(json!({ "path": path })).into_response())
    }).await
}

#[derive(Deserialize)]
pub struct Name { name: String }

pub async fn delete(State(state): State<AppState>, Param(id): Param<String>, Query(input): Query<Name>) -> Result<Response, Failure> {
    let root = root(&state, &id)?;
    blocking(move || {
        let dir = artifact(&root, &input.name)?;
        files::remove_entry(&dir).map_err(failure)?;
        if let Err(error) = files::remove_entry(&dir.with_added_extension("state")) && error.kind() != io::ErrorKind::NotFound {
            return Err(failure(error));
        }
        state.artifact_server.move_switch(&id, &wire(&root, &dir), None).map_err(failure)?;
        state.artifacts.update(|order| {
            if let Some(names) = order.get_mut(&id) { names.retain(|name| Some(name.as_str()) != dir.file_name().and_then(|name| name.to_str())); }
        })?;
        Ok(StatusCode::NO_CONTENT.into_response())
    }).await
}

pub async fn clear_saved(State(state): State<AppState>, Param(id): Param<String>, Query(input): Query<Name>) -> Result<Response, Failure> {
    let root = root(&state, &id)?;
    blocking(move || {
        let dir = artifact(&root, &input.name)?;
        state.artifact_server.clear_saved(&root, &dir)?;
        Ok(StatusCode::NO_CONTENT.into_response())
    }).await
}

pub async fn download(State(state): State<AppState>, Param(id): Param<String>, Query(input): Query<Name>) -> Result<Response, Failure> {
    let root = root(&state, &id)?;
    blocking(move || {
        let dir = artifact(&root, &input.name)?;
        if fs::read_dir(&dir).map_err(failure)?.count() == 1 {
            return files::attachment(fs::File::open(resolve(&dir, "index.html")?).map_err(failure)?, &format!("{}.html", input.name));
        }
        let mut archive = zip::ZipWriter::new(tempfile::tempfile().map_err(failure)?);
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for entry in entries(&dir) {
            let entry = entry.map_err(|error| failure(io::Error::other(error)))?;
            let path = entry.path();
            let relative = path.strip_prefix(&dir).unwrap();
            let name = Path::new(&input.name).join(relative);
            if name.components().any(|part| part.as_os_str().to_string_lossy().contains(['\\', ':'])) {
                return Err((StatusCode::BAD_REQUEST, "A file name cannot be represented safely in a zip".to_owned()));
            }
            if entry.file_type().is_some_and(|kind| kind.is_dir()) {
                archive.add_directory_from_path(name, options).map_err(|error| failure(error.into()))?;
            } else if entry.file_type().is_some_and(|kind| kind.is_file()) {
                archive.start_file_from_path(name, options).map_err(|error| failure(error.into()))?;
                io::copy(&mut fs::File::open(path).map_err(failure)?, &mut archive).map_err(failure)?;
            }
        }
        let mut file = archive.finish().map_err(|error| failure(error.into()))?;
        use io::{Seek, SeekFrom};
        file.seek(SeekFrom::Start(0)).map_err(failure)?;
        files::attachment(file, &format!("{}.zip", input.name))
    }).await
}

fn available(dir: &Path, stem: &str, mut publish: impl FnMut(&Path) -> io::Result<()>) -> Result<PathBuf, Failure> {
    if !valid(stem) { return Err(bad()); }
    for number in 1.. {
        let name = if number == 1 { stem.to_owned() } else { format!("{stem}-{number}") };
        let path = dir.join(name);
        if exists(&path.with_added_extension("state")).map_err(failure)? { continue; }
        match publish(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(failure(error)),
        }
    }
    unreachable!()
}

#[derive(Deserialize)]
pub struct Adopt { path: String }

pub async fn adopt(State(state): State<AppState>, Param(id): Param<String>, Json(input): Json<Adopt>) -> Result<Response, Failure> {
    let root = root(&state, &id)?;
    blocking(move || {
        let source = resolve(&root, &input.path).map_err(|error| if error.0 == StatusCode::NOT_FOUND { bad() } else { error })?;
        let requested = root.join(paths::from_wire(&input.path));
        if fs::symlink_metadata(&requested).map_err(failure)?.is_symlink() { return Err(bad()); }
        let source_key = source.strip_prefix(&root).ok().and_then(paths::wire).ok_or_else(bad)?;
        let dir = location(&root);
        if source == root || store::within_state(&root, &source) || source.starts_with(&dir) || requested.starts_with(&dir) { return Err(bad()); }
        let indexed = source.is_dir() && resolve(&source, "index.html").is_ok_and(|path| path.is_file());
        let stem = if indexed { source.file_name() } else if source.is_file()
            && source.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm"))
        { source.file_stem() } else { return Err(bad()); };
        let stem = stem.and_then(|name| name.to_str()).filter(|name| valid(name)).ok_or_else(bad)?;
        let dir = ensure_folder(&root)?;
        let to = available(&dir, stem, |to| {
            if indexed { return move_folder(&source, to); }
            fs::create_dir(to)?;
            if let Err(error) = files::rename_new(&source, &to.join("index.html")) {
                let _ = fs::remove_dir(to);
                return Err(error);
            }
            Ok(())
        })?;
        if indexed { state.artifact_server.move_switch(&id, &source_key, Some(&wire(&root, &to))).map_err(failure)?; }
        Ok(Json(json!({ "name": to.file_name().unwrap().to_str().unwrap(), "path": wire(&root, &to) })).into_response())
    }).await
}

pub(crate) fn keep(root: &Path, stem: &str, source: &Path) -> Result<String, Failure> {
    let dir = ensure_folder(root)?;
    let staged = tempfile::Builder::new().suffix(".state").tempdir_in(&dir).map_err(failure)?;
    fs::copy(source, staged.path().join("index.html")).map_err(failure)?;
    let path = available(&dir, stem, |to| files::rename_new(staged.path(), to))?;
    Ok(wire(root, &path))
}
