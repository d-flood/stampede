use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Component, Path, PathBuf},
    time::UNIX_EPOCH,
};

use axum::{
    Json,
    body::Body,
    extract::{Path as Param, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::io::ReaderStream;

use crate::{AppState, config, paths};

pub type Failure = (StatusCode, String);

#[derive(Deserialize)]
pub struct TreeQuery {
    #[serde(default)]
    path: String,
    #[serde(rename = "includeIgnored")]
    include_ignored: Option<String>,
}

#[derive(Deserialize)]
pub struct FileQuery {
    path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Save {
    path: String,
    content: String,
    base_hash: String,
}

#[derive(Deserialize)]
pub struct Create {
    path: String,
    dir: bool,
}

#[derive(Deserialize)]
pub struct Copy {
    path: String,
    destination: String,
}

#[derive(Deserialize)]
pub struct Rename {
    path: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigSave {
    content: String,
    base_hash: String,
}

#[derive(Serialize)]
struct Entry {
    name: String,
    path: String,
    dir: bool,
    ignored: bool,
    #[serde(rename = "hasIndex", skip_serializing_if = "std::ops::Not::not")]
    has_index: bool,
}

pub async fn tree(
    State(state): State<AppState>,
    Param(id): Param<String>,
    Query(query): Query<TreeQuery>,
) -> Result<Response, Failure> {
    let root = root(&state, &id)?;
    let include_ignored = query.include_ignored.as_deref() == Some("1");
    blocking(move || {
        let dir = resolve(&root, &query.path)?;
        let entries = list(&dir, &query.path, include_ignored).map_err(failure)?;
        Ok(Json(entries).into_response())
    })
    .await
}

pub async fn paths(State(state): State<AppState>, Param(id): Param<String>) -> Result<Response, Failure> {
    let root = root(&state, &id)?;
    blocking(move || Ok(Json(walk(&root)).into_response())).await
}

const RECENT: usize = 5_000;

#[derive(Serialize)]
struct Recent {
    path: String,
    modified: u64,
    size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    chat: Option<Changer>,
}

#[derive(Clone, Serialize)]
struct Changer {
    id: String,
    title: String,
}

/// The Project's newest files, each with the Chat whose turn last changed it.
pub async fn recent(State(state): State<AppState>, Param(id): Param<String>) -> Result<Response, Failure> {
    let root = root(&state, &id)?;
    blocking(move || {
        let mut files: Vec<Recent> = WalkBuilder::new(&root)
            .hidden(false)
            .filter_entry(|entry| entry.file_name() != ".git")
            .build()
            .flatten()
            .filter(|entry| entry.file_type().is_some_and(|kind| !kind.is_dir()))
            .filter_map(|entry| {
                let path = paths::wire(entry.path().strip_prefix(&root).ok()?)?;
                let metadata = entry.metadata().ok()?;
                let modified = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64;
                Some(Recent { path, modified, size: metadata.len(), chat: None })
            })
            .collect();
        files.sort_unstable_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.path.cmp(&b.path)));
        files.truncate(RECENT);
        let changers = state.snapshots.changers(&id);
        let mut titled = HashMap::new();
        for file in &mut files {
            let Some((chat, title, ..)) = changers.get(&file.path) else { continue };
            let changer = titled.entry(chat).or_insert_with(|| Changer {
                id: chat.clone(),
                title: state.chats.session_chat(chat).and_then(|chat| chat.title).unwrap_or_else(|| title.clone()),
            });
            file.chat = Some(changer.clone());
        }
        Ok(Json(files).into_response())
    })
    .await
}

pub async fn read(
    State(state): State<AppState>,
    Param(id): Param<String>,
    Query(query): Query<FileQuery>,
) -> Result<Response, Failure> {
    let root = root(&state, &id)?;
    blocking(move || {
        let path = resolve(&root, &query.path)?;
        let _ = state.opened.send((id, path.clone()));
        let bytes = fs::read(path).map_err(failure)?;
        Ok(Json(contents(bytes)).into_response())
    })
    .await
}

pub async fn exists(
    State(state): State<AppState>,
    Param(id): Param<String>,
    Query(query): Query<FileQuery>,
) -> Result<Response, Failure> {
    let root = root(&state, &id)?;
    blocking(move || {
        let status = if resolve(&root, &query.path)?.is_file() { StatusCode::OK } else { StatusCode::NOT_FOUND };
        Ok(status.into_response())
    })
    .await
}

pub async fn image(
    State(state): State<AppState>,
    Param(id): Param<String>,
    Query(query): Query<FileQuery>,
) -> Result<Response, Failure> {
    let root = root(&state, &id)?;
    blocking(move || {
        let path = resolve(&root, &query.path)?;
        let mime = mime_guess::from_path(&query.path).first_or_octet_stream();
        if mime.type_() != "image" {
            return Err((StatusCode::UNSUPPORTED_MEDIA_TYPE, "Not an image file".to_owned()));
        }
        let _ = state.opened.send((id, path.clone()));
        let bytes = fs::read(path).map_err(failure)?;
        Ok(([
            (header::CONTENT_TYPE, mime.as_ref()),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CONTENT_SECURITY_POLICY, "sandbox; default-src 'none'"),
        ], bytes).into_response())
    })
    .await
}

pub async fn media(
    State(state): State<AppState>,
    Param(id): Param<String>,
    Query(query): Query<FileQuery>,
    headers: HeaderMap,
) -> Result<Response, Failure> {
    let root = root(&state, &id)?;
    let mime = mime_guess::from_path(&query.path).first_or_octet_stream();
    if mime.type_() != "audio" && mime.type_() != "video" {
        return Err((StatusCode::UNSUPPORTED_MEDIA_TYPE, "Not an audio or video file".to_owned()));
    }
    let file = tokio::task::spawn_blocking(move || {
        let path = resolve(&root, &query.path)?;
        if !fs::metadata(&path).map_err(failure)?.is_file() {
            return Err((StatusCode::BAD_REQUEST, "Not a file".to_owned()));
        }
        let _ = state.opened.send((id, path.clone()));
        fs::File::open(path).map_err(failure)
    }).await.map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))??;
    let content_type = match mime.as_ref() {
        "audio/m4a" => "audio/mp4",
        "video/x-m4v" => "video/mp4",
        other => other,
    };
    let mut response = crate::media::stream(tokio::fs::File::from_std(file), content_type, "no-store", headers).await;
    response.headers_mut().insert(header::CONTENT_SECURITY_POLICY, "sandbox; default-src 'none'".parse().unwrap());
    Ok(response)
}

pub async fn document(
    State(state): State<AppState>,
    Param(id): Param<String>,
    Query(query): Query<FileQuery>,
) -> Result<Response, Failure> {
    let root = root(&state, &id)?;
    let extension = Path::new(&query.path).extension().map(|extension| extension.to_ascii_lowercase());
    let content_type = match extension.as_ref().and_then(|extension| extension.to_str()) {
        Some("pdf") => "application/pdf",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("csv") => "text/csv",
        _ => return Err((StatusCode::UNSUPPORTED_MEDIA_TYPE, "Not a PDF, Word, Excel or CSV file".to_owned())),
    };
    blocking(move || {
        let path = resolve(&root, &query.path)?;
        if !fs::metadata(&path).map_err(failure)?.is_file() {
            return Err((StatusCode::BAD_REQUEST, "Not a file".to_owned()));
        }
        let _ = state.opened.send((id, path.clone()));
        let file = fs::File::open(path).map_err(failure)?;
        let length = file.metadata().map_err(failure)?.len();
        Ok(([
            (header::CONTENT_TYPE, content_type.to_owned()),
            (header::CONTENT_LENGTH, length.to_string()),
            (header::CACHE_CONTROL, "no-store".to_owned()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
            (header::CONTENT_SECURITY_POLICY, "sandbox; default-src 'none'".to_owned()),
        ], Body::from_stream(ReaderStream::with_capacity(tokio::fs::File::from_std(file).take(length), 64 * 1024))).into_response())
    })
    .await
}

/// Opens a Project file in the app the operating system chooses for it, for a person at the Host's own computer.
pub async fn open(
    State(state): State<AppState>,
    Param(id): Param<String>,
    headers: HeaderMap,
    Json(query): Json<FileQuery>,
) -> Result<Response, Failure> {
    if !crate::addresses::loopback(&headers) {
        return Err((StatusCode::FORBIDDEN, "Files open in their usual app only on the Host's own computer".to_owned()));
    }
    let root = root(&state, &id)?;
    let path = tokio::task::spawn_blocking(move || {
        let path = resolve(&root, &query.path)?;
        if !fs::metadata(&path).map_err(failure)?.is_file() {
            return Err((StatusCode::BAD_REQUEST, "Only files can be opened".to_owned()));
        }
        Ok(path)
    }).await.map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))??;
    launch(path).await.map_err(|error| (StatusCode::BAD_GATEWAY, error.to_string()))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(unix)]
async fn launch(path: PathBuf) -> io::Result<()> {
    let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let mut child = tokio::process::Command::new(opener)
        .arg(&path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|error| io::Error::new(error.kind(), format!("Cannot run {opener}: {error}")))?;
    // Some openers stay in the foreground with the app they start; treat those as opened.
    match tokio::time::timeout(std::time::Duration::from_secs(5), child.wait()).await {
        Ok(Ok(status)) if !status.success() => Err(io::Error::other(format!("No app opened {}", path.display()))),
        Ok(Err(error)) => Err(error),
        Ok(Ok(_)) | Err(_) => Ok(()),
    }
}

#[cfg(windows)]
async fn launch(path: PathBuf) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    tokio::task::spawn_blocking(move || {
        let file: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let result = unsafe { ShellExecuteW(std::ptr::null_mut(), std::ptr::null(), file.as_ptr(), std::ptr::null(), std::ptr::null(), 1) };
        if result as isize > 32 { Ok(()) } else { Err(io::Error::other(format!("No app opened {} ({})", path.display(), result as isize))) }
    })
    .await
    .map_err(io::Error::other)?
}

pub async fn write(
    State(state): State<AppState>,
    Param(id): Param<String>,
    Json(save): Json<Save>,
) -> Result<Response, Failure> {
    let root = root(&state, &id)?;
    blocking(move || {
        let path = match resolve(&root, &save.path) {
            Ok(path) => path,
            Err((StatusCode::NOT_FOUND, _)) => {
                if root.join(&save.path).is_symlink() {
                    return Err((StatusCode::FORBIDDEN, "Cannot recreate a dangling symlink".to_owned()));
                }
                let relative = paths::from_wire(&save.path);
                let parent = relative.parent().unwrap_or(Path::new(""));
                resolve(&root, &parent.to_string_lossy())?.join(relative.file_name().ok_or_else(|| {
                    (StatusCode::BAD_REQUEST, "No file name".to_owned())
                })?)
            }
            Err(error) => return Err(error),
        };
        let current = match fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(failure(error)),
        };
        let current_hash = current.as_deref().map(hash).unwrap_or_default();
        if current_hash != save.base_hash {
            let current = current.map_or_else(|| json!({ "content": "", "hash": "" }), contents);
            return Ok((StatusCode::CONFLICT, Json(current)).into_response());
        }
        fs::write(&path, &save.content).map_err(failure)?;
        Ok(Json(json!({ "hash": hash(save.content.as_bytes()) })).into_response())
    })
    .await
}

pub async fn create(
    State(state): State<AppState>,
    Param(id): Param<String>,
    Json(create): Json<Create>,
) -> Result<Response, Failure> {
    let root = root(&state, &id)?;
    blocking(move || {
        let path = new_path(&root, &create.path)?;
        let result = if create.dir {
            fs::create_dir(&path)
        } else {
            fs::OpenOptions::new().write(true).create_new(true).open(&path).map(drop)
        };
        result.map_err(|error| {
            if error.kind() == io::ErrorKind::PermissionDenied && fs::symlink_metadata(&path).is_ok() {
                failure(io::Error::from(io::ErrorKind::AlreadyExists))
            } else {
                failure(error)
            }
        })?;
        Ok(StatusCode::CREATED.into_response())
    })
    .await
}

pub async fn upload(
    State(state): State<AppState>,
    Param(id): Param<String>,
    Query(query): Query<FileQuery>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, Failure> {
    if headers.get(header::CONTENT_TYPE).and_then(|value| value.to_str().ok()) != Some("application/octet-stream") {
        return Err((StatusCode::UNSUPPORTED_MEDIA_TYPE, "Expected application/octet-stream".to_owned()));
    }
    let root = root(&state, &id)?;
    let (path, file, staged) = tokio::task::spawn_blocking(move || {
        let path = new_path(&root, &query.path)?;
        match fs::symlink_metadata(&path) {
            Ok(_) => return Err((StatusCode::CONFLICT, "A file or directory with that name already exists.".to_owned())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {},
            Err(error) => return Err(failure(error)),
        }
        let (file, staged) = stage_upload(path.parent().unwrap()).map_err(failure)?;
        Ok((path, file, staged))
    }).await.map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))??;
    let mut file = tokio::fs::File::from_std(file);
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
        file.write_all(&chunk).await.map_err(failure)?;
    }
    file.flush().await.map_err(failure)?;
    let file = file.into_std().await;
    blocking(move || {
        publish_upload(staged, file, &path).map_err(failure)?;
        Ok(StatusCode::CREATED.into_response())
    }).await
}

enum StagedUpload {
    #[cfg(target_os = "linux")]
    Unnamed(fs::File),
    Named(tempfile::TempPath),
}

#[cfg(target_os = "linux")]
fn stage_upload(parent: &Path) -> io::Result<(fs::File, StagedUpload)> {
    use nix::{errno::Errno, fcntl::{OFlag, openat}, sys::stat::Mode};
    let dir = fs::File::open(parent)?;
    // Stage an unnamed file so the watcher, tree, and Git never see a partial upload.
    match openat(&dir, ".", OFlag::O_TMPFILE | OFlag::O_WRONLY | OFlag::O_CLOEXEC, Mode::from_bits_truncate(0o666)) {
        Ok(fd) => Ok((fs::File::from(fd), StagedUpload::Unnamed(dir))),
        Err(Errno::EOPNOTSUPP | Errno::EISDIR) => stage_named_upload(parent),
        Err(error) => Err(error.into()),
    }
}

#[cfg(target_os = "macos")]
fn stage_upload(parent: &Path) -> io::Result<(fs::File, StagedUpload)> {
    let _dir = fs::File::open(parent)?;
    stage_named_upload(parent)
}

#[cfg(unix)]
fn stage_named_upload(parent: &Path) -> io::Result<(fs::File, StagedUpload)> {
    use std::os::unix::fs::PermissionsExt;
    let (file, temporary) = tempfile::Builder::new()
        .prefix(".stampede-upload-")
        .permissions(fs::Permissions::from_mode(0o666))
        .tempfile_in(parent)?
        .into_parts();
    Ok((file, StagedUpload::Named(temporary)))
}

#[cfg(unix)]
fn publish_upload(staged: StagedUpload, file: fs::File, path: &Path) -> io::Result<()> {
    let result = match staged {
        #[cfg(target_os = "linux")]
        StagedUpload::Unnamed(dir) => {
            use nix::{fcntl::{AT_FDCWD, AtFlags}, unistd::linkat};
            use std::os::fd::AsRawFd;
            linkat(AT_FDCWD, format!("/proc/self/fd/{}", file.as_raw_fd()).as_str(), &dir, path.file_name().unwrap(), AtFlags::AT_SYMLINK_FOLLOW).map_err(io::Error::from)
        }
        StagedUpload::Named(temporary) => temporary.persist_noclobber(path).map_err(|error| error.error),
    };
    drop(file);
    result
}

pub async fn download(
    State(state): State<AppState>,
    Param(id): Param<String>,
    Query(query): Query<FileQuery>,
) -> Result<Response, Failure> {
    let root = root(&state, &id)?;
    blocking(move || {
        let path = resolve(&root, &query.path)?;
        if !fs::metadata(&path).map_err(failure)?.is_file() {
            return Err((StatusCode::BAD_REQUEST, "Only files can be downloaded".to_owned()));
        }
        let name = Path::new(&query.path).file_name().unwrap().to_string_lossy();
        attachment(fs::File::open(path).map_err(failure)?, &name)
    }).await
}

pub(crate) fn attachment(file: fs::File, name: &str) -> Result<Response, Failure> {
    let encoded: String = name.bytes().map(|byte| format!("%{byte:02X}")).collect();
    let length = file.metadata().map_err(failure)?.len();
    Ok(([
        (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
        (header::CONTENT_DISPOSITION, format!("attachment; filename*=UTF-8''{encoded}")),
        (header::CONTENT_LENGTH, length.to_string()),
        (header::CACHE_CONTROL, "no-store".to_owned()),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
    ], Body::from_stream(ReaderStream::with_capacity(tokio::fs::File::from_std(file).take(length), 64 * 1024))).into_response())
}

pub async fn delete(
    State(state): State<AppState>,
    Param(id): Param<String>,
    Query(query): Query<FileQuery>,
) -> Result<Response, Failure> {
    let root = root(&state, &id)?;
    blocking(move || {
        let relative = paths::from_wire(&query.path);
        if !relative.components().all(|part| matches!(part, Component::Normal(_) | Component::CurDir)) {
            return Err((StatusCode::FORBIDDEN, "Path is outside the Project".to_owned()));
        }
        let name = relative.file_name().ok_or_else(|| {
            (StatusCode::BAD_REQUEST, "Cannot delete the Project directory".to_owned())
        })?;
        let parent = relative.parent().unwrap_or(Path::new(""));
        let path = resolve(&root, &parent.to_string_lossy())?.join(name);
        remove_entry(&path).map_err(failure)?;
        Ok(StatusCode::NO_CONTENT.into_response())
    })
    .await
}

pub async fn copy(
    State(state): State<AppState>,
    Param(id): Param<String>,
    Json(copy): Json<Copy>,
) -> Result<Response, Failure> {
    let root = root(&state, &id)?;
    blocking(move || {
        let relative = paths::from_wire(&copy.path);
        if !relative.components().all(|part| matches!(part, Component::Normal(_))) {
            return Err((StatusCode::FORBIDDEN, "Invalid path within the Project".to_owned()));
        }
        let name = relative.file_name().ok_or_else(|| (StatusCode::BAD_REQUEST, "No name".to_owned()))?;
        let parent = relative.parent().unwrap_or(Path::new(""));
        let source = resolve(&root, &parent.to_string_lossy())?.join(name);
        let metadata = fs::symlink_metadata(&source).map_err(failure)?;
        let destination = resolve(&root, &copy.destination)?;
        if !destination.is_dir() {
            return Err((StatusCode::BAD_REQUEST, "Copy destination must be a directory".to_owned()));
        }
        if metadata.is_dir() && destination.starts_with(paths::canonicalize(&source).map_err(failure)?) {
            return Err((StatusCode::BAD_REQUEST, "Cannot copy a directory into itself".to_owned()));
        }
        let name = name.to_string_lossy();
        let (stem, extension) = if metadata.is_dir() {
            (name.as_ref(), String::new())
        } else {
            match name.rsplit_once('.') {
                Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
                _ => (name.as_ref(), String::new()),
            }
        };
        for number in 0.. {
            let name = match number {
                0 => name.to_string(),
                1 => format!("{stem} copy{extension}"),
                _ => format!("{stem} copy {number}{extension}"),
            };
            match copy_entry(&source, &destination.join(&name)) {
                Ok(()) => return Ok((StatusCode::CREATED, Json(json!({ "path": paths::wire(&paths::from_wire(&copy.destination).join(&name)) }))).into_response()),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(failure(error)),
            }
        }
        unreachable!()
    })
    .await
}

pub async fn rename(
    State(state): State<AppState>,
    Param(id): Param<String>,
    Json(rename): Json<Rename>,
) -> Result<Response, Failure> {
    let root = root(&state, &id)?;
    blocking(move || {
        let relative = paths::from_wire(&rename.path);
        if !relative.components().all(|part| matches!(part, Component::Normal(_))) {
            return Err((StatusCode::FORBIDDEN, "Invalid path within the Project".to_owned()));
        }
        let name = relative.file_name().ok_or_else(|| (StatusCode::BAD_REQUEST, "No name".to_owned()))?;
        if !matches!(Path::new(&rename.name).components().collect::<Vec<_>>().as_slice(), [Component::Normal(_)]) || rename.name.contains('/') || (cfg!(windows) && rename.name.contains('\\')) {
            return Err((StatusCode::BAD_REQUEST, "Invalid name".to_owned()));
        }
        let parent = relative.parent().unwrap_or(Path::new(""));
        let dir = resolve(&root, &parent.to_string_lossy())?;
        rename_new(&dir.join(name), &dir.join(&rename.name)).map_err(failure)?;
        Ok(Json(json!({ "path": paths::wire(&parent.join(&rename.name)) })).into_response())
    })
    .await
}

/// Renames `from` to `to`, failing rather than replacing an existing `to`.
#[cfg(target_os = "linux")]
pub(crate) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use nix::fcntl::{AT_FDCWD, RenameFlags, renameat2};
    Ok(renameat2(AT_FDCWD, from, AT_FDCWD, to, RenameFlags::RENAME_NOREPLACE)?)
}

#[cfg(target_os = "macos")]
pub(crate) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let (from, to) = (CString::new(from.as_os_str().as_bytes())?, CString::new(to.as_os_str().as_bytes())?);
    match unsafe { nix::libc::renamex_np(from.as_ptr(), to.as_ptr(), nix::libc::RENAME_EXCL) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

#[cfg(unix)]
fn copy_symlink(source: &Path, destination: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(fs::read_link(source)?, destination)
}

#[cfg(unix)]
pub(crate) fn create_private_file(path: &Path, exclusive: bool) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = fs::OpenOptions::new();
    options.write(true).mode(0o600);
    if exclusive { options.create_new(true); } else { options.create(true).truncate(true); }
    options.open(path)
}

#[cfg(windows)]
#[path = "files/windows.rs"]
mod windows;
#[cfg(windows)]
use windows::{stage_upload, publish_upload, copy_symlink};
#[cfg(windows)]
pub(crate) use windows::{create_private_file, rename_new, rename_when_unlocked};
#[cfg(unix)]
pub(crate) use rename_new as rename_when_unlocked;

pub(crate) fn remove_entry(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        if metadata.file_type().is_symlink_dir() {
            return fs::remove_dir(path);
        }
    }
    if metadata.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) }
}

pub(crate) fn copy_entry(source: &Path, destination: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(source)?;
    if metadata.is_symlink() {
        return copy_symlink(source, destination);
    }
    if metadata.is_dir() {
        fs::create_dir(destination)?;
        let result = (|| {
            for entry in fs::read_dir(source)? {
                let entry = entry?;
                copy_entry(&entry.path(), &destination.join(entry.file_name()))?;
            }
            fs::set_permissions(destination, metadata.permissions())
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(destination);
        }
        return result;
    }
    if !metadata.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Only files, directories, and symlinks can be copied"));
    }
    let mut source = fs::File::open(source)?;
    let mut output = fs::OpenOptions::new().write(true).create_new(true).open(destination)?;
    let result = io::copy(&mut source, &mut output).and_then(|_| output.set_permissions(metadata.permissions()));
    drop(output);
    if result.is_err() {
        let _ = fs::remove_file(destination);
    }
    result
}

pub async fn read_config(State(state): State<AppState>) -> Result<Response, Failure> {
    blocking(move || {
        let bytes = config_bytes(&state.config_path)?;
        let error = str::from_utf8(&bytes).ok().and_then(config::check);
        let mut contents = contents(bytes);
        contents["error"] = json!(error);
        Ok(Json(contents).into_response())
    })
    .await
}

pub async fn write_config(
    State(state): State<AppState>,
    Json(save): Json<ConfigSave>,
) -> Result<Response, Failure> {
    blocking(move || {
        let current = config_bytes(&state.config_path)?;
        if hash(&current) != save.base_hash {
            return Ok((StatusCode::CONFLICT, Json(contents(current))).into_response());
        }
        fs::write(&state.config_path, &save.content).map_err(failure)?;
        let error = config::check(&save.content);
        Ok(Json(json!({ "hash": hash(save.content.as_bytes()), "error": error })).into_response())
    })
    .await
}

fn config_bytes(path: &Path) -> Result<Vec<u8>, Failure> {
    match fs::read(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        bytes => bytes.map_err(failure),
    }
}

pub fn root(state: &AppState, id: &str) -> Result<PathBuf, Failure> {
    let projects = state.projects.list();
    match projects.iter().find(|project| project.id == id) {
        Some(project) => Ok(PathBuf::from(&project.path)),
        None => Err((StatusCode::NOT_FOUND, format!("Project {id} is not open"))),
    }
}

pub(crate) async fn blocking(
    work: impl FnOnce() -> Result<Response, Failure> + Send + 'static,
) -> Result<Response, Failure> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
}

/// What a directory of a Project holds, but for what its repository ignores: each path, and whether it's a directory.
pub(crate) fn names(dir: &Path, rel: &str) -> io::Result<Vec<(String, bool)>> {
    Ok(list(dir, rel, false)?.into_iter().map(|entry| (entry.path, entry.dir)).collect())
}

pub(crate) fn resolve(root: &Path, rel: &str) -> Result<PathBuf, Failure> {
    let outside = || (StatusCode::FORBIDDEN, format!("{rel} is outside the Project"));
    let relative = |component| matches!(component, Component::Normal(_) | Component::CurDir);
    let rel_path = paths::from_wire(rel);
    if !rel_path.components().all(relative) {
        return Err(outside());
    }
    let path = paths::canonicalize(root.join(rel_path)).map_err(failure)?;
    if !path.starts_with(root) {
        return Err(outside());
    }
    Ok(path)
}

fn new_path(root: &Path, rel: &str) -> Result<PathBuf, Failure> {
    let relative = paths::from_wire(rel);
    if !relative.components().all(|part| matches!(part, Component::Normal(_))) {
        return Err((StatusCode::FORBIDDEN, "Invalid path within the Project".to_owned()));
    }
    let name = relative.file_name().ok_or_else(|| (StatusCode::BAD_REQUEST, "No name".to_owned()))?;
    let parent = relative.parent().unwrap_or(Path::new(""));
    Ok(resolve(root, &parent.to_string_lossy())?.join(name))
}

fn cmp_name(a: &str, b: &str) -> std::cmp::Ordering {
    if a.is_ascii() && b.is_ascii() {
        a.bytes().map(|byte| byte.to_ascii_lowercase()).cmp(b.bytes().map(|byte| byte.to_ascii_lowercase()))
    } else {
        a.to_lowercase().cmp(&b.to_lowercase())
    }
}

fn entry_is_dir(file_type: Option<fs::FileType>, path: &Path) -> bool {
    match file_type {
        Some(kind) if kind.is_dir() => true,
        Some(kind) if kind.is_file() => false,
        _ => path.is_dir(),
    }
}

fn has_ignore_file(dir: &Path) -> bool {
    dir.ancestors().any(|current| current.join(".ignore").exists() || current.join(".rgignore").exists())
}

fn list(dir: &Path, rel: &str, include_ignored: bool) -> io::Result<Vec<Entry>> {
    let plain = !crate::git::in_repository(dir);
    let hide_stampede = rel.is_empty() && plain;
    let prefix = if rel.is_empty() { String::new() } else { format!("{rel}/") };
    let mut entries = Vec::new();
    if !include_ignored && plain && !has_ignore_file(dir) {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let file_name = entry.file_name();
            if file_name == ".git" || (hide_stampede && file_name == ".stampede") { continue; }
            let Ok(name) = file_name.into_string() else { continue };
            let path = if prefix.is_empty() { name.clone() } else { format!("{prefix}{name}") };
            let entry_path = entry.path();
            let dir = entry_is_dir(entry.file_type().ok(), &entry_path);
            let has_index = dir && entry_path.join("index.html").is_file();
            entries.push(Entry { dir, name, path, ignored: false, has_index });
        }
    } else if !include_ignored {
        let mut walk = WalkBuilder::new(dir)
            .max_depth(Some(1))
            .hidden(false)
            .filter_entry(|entry| entry.file_name() != ".git")
            .build();
        if let Some(Err(error)) = walk.next() {
            return Err(error.into_io_error().unwrap_or_else(|| io::Error::other("cannot read directory")));
        }
        if !dir.is_dir() {
            return Err(io::Error::new(io::ErrorKind::NotADirectory, "not a directory"));
        }
        for entry in walk {
            let entry = entry.map_err(|error| {
                let message = error.to_string();
                error.into_io_error().unwrap_or_else(|| io::Error::other(message))
            })?;
            let file_name = entry.file_name();
            if hide_stampede && file_name == ".stampede" { continue; }
            let Some(name) = file_name.to_str() else { continue };
            let path = if prefix.is_empty() { name.to_owned() } else { format!("{prefix}{name}") };
            let dir = entry_is_dir(entry.file_type(), entry.path());
            let has_index = dir && entry.path().join("index.html").is_file();
            entries.push(Entry { dir, name: name.to_owned(), path, ignored: false, has_index });
        }
    } else {
        let kept: HashSet<_> = WalkBuilder::new(dir)
            .max_depth(Some(1))
            .hidden(false)
            .filter_entry(|entry| entry.file_name() != ".git")
            .build()
            .skip(1)
            .filter_map(|entry| Some(entry.ok()?.file_name().to_owned()))
            .collect();
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let file_name = entry.file_name();
            if hide_stampede && file_name == ".stampede" { continue; }
            let ignored = !kept.contains(&file_name);
            let Ok(name) = file_name.into_string() else { continue };
            let path = if prefix.is_empty() { name.clone() } else { format!("{prefix}{name}") };
            let entry_path = entry.path();
            let dir = entry_is_dir(entry.file_type().ok(), &entry_path);
            let has_index = dir && entry_path.join("index.html").is_file();
            entries.push(Entry { dir, name, path, ignored, has_index });
        }
    }
    entries.sort_unstable_by(|a, b| (!a.dir).cmp(&(!b.dir)).then_with(|| cmp_name(&a.name, &b.name)));
    Ok(entries)
}

fn walk(root: &Path) -> Vec<String> {
    let mut paths: Vec<_> = WalkBuilder::new(root)
        .hidden(false)
        .filter_entry(|entry| entry.file_name() != ".git")
        .build()
        .flatten()
        .filter(|entry| entry.file_type().is_some_and(|kind| !kind.is_dir()))
        .filter_map(|entry| paths::wire(entry.path().strip_prefix(root).ok()?))
        .collect();
    paths.sort_unstable();
    paths
}

fn contents(bytes: Vec<u8>) -> Value {
    let hash = hash(&bytes);
    match String::from_utf8(bytes) {
        Ok(content) if !content.contains('\0') => json!({ "content": content, "hash": hash }),
        _ => json!({ "binary": true, "hash": hash }),
    }
}

pub(crate) fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn failure(error: io::Error) -> Failure {
    let status = match error.kind() {
        io::ErrorKind::AlreadyExists => StatusCode::CONFLICT,
        io::ErrorKind::NotFound => StatusCode::NOT_FOUND,
        io::ErrorKind::PermissionDenied => StatusCode::FORBIDDEN,
        io::ErrorKind::StorageFull => StatusCode::INSUFFICIENT_STORAGE,
        io::ErrorKind::IsADirectory | io::ErrorKind::NotADirectory => StatusCode::BAD_REQUEST,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, error.to_string())
}
