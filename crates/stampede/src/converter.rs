use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
};

use axum::{
    Json,
    body::Body,
    extract::{Path as Param, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use flate2::read::GzDecoder;
use futures_util::{StreamExt, stream};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::process::Command;

use crate::{AppState, files::{self, Failure}, paths};

static PINS: LazyLock<Pins> =
    LazyLock::new(|| toml::from_str(include_str!("../converters.toml")).expect("invalid converters.toml"));

#[derive(Deserialize)]
struct Pins {
    pandoc: Pin,
}

#[derive(Deserialize)]
struct Pin {
    version: String,
    #[serde(flatten)]
    downloads: HashMap<String, Download>,
}

#[derive(Deserialize)]
struct Download {
    url: String,
    sha256: String,
}

const PROGRAM: &str = if cfg!(windows) { "pandoc.exe" } else { "pandoc" };

pub struct Converter {
    dir: PathBuf,
    installing: tokio::sync::Mutex<()>,
}

impl Converter {
    pub fn new(data_dir: &Path) -> io::Result<Self> {
        Ok(Self {
            dir: std::path::absolute(data_dir.join("converters/pandoc").join(&PINS.pandoc.version))?,
            installing: tokio::sync::Mutex::new(()),
        })
    }

    fn program(&self) -> PathBuf {
        self.dir.join(PROGRAM)
    }

    fn installed(&self) -> bool {
        self.program().is_file()
    }

    async fn install(&self) -> Result<(), String> {
        let _installing = self.installing.lock().await;
        if self.installed() {
            return Ok(());
        }
        let platform = match (std::env::consts::OS, std::env::consts::ARCH) {
            ("linux", "x86_64") => "linux-x64",
            ("linux", "aarch64") => "linux-arm64",
            ("macos", "x86_64") => "macos-x64",
            ("macos", "aarch64") => "macos-arm64",
            ("windows", "x86_64") => "windows-x64",
            _ => return Err("The Word converter is not available on this Host".to_owned()),
        };
        let download = &PINS.pandoc.downloads[platform];
        let bytes = async {
            reqwest::get(&download.url).await?.error_for_status()?.bytes().await
        }.await.map_err(|error| format!("Cannot download Pandoc: {error}"))?;
        let checksum: String = Sha256::digest(&bytes).iter().map(|byte| format!("{byte:02x}")).collect();
        if checksum != download.sha256 {
            return Err("The Pandoc download does not match its pinned checksum".to_owned());
        }
        let dir = self.dir.clone();
        tokio::task::spawn_blocking(move || unpack(&bytes, download.url.ends_with(".zip"), &dir))
            .await.map_err(|error| error.to_string())?
            .map_err(|error| format!("Cannot install Pandoc: {error}"))
    }
}

fn unpack(bytes: &[u8], zipped: bool, dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let mut program = tempfile::NamedTempFile::new_in(dir)?;
    let mut found = false;
    if zipped {
        let mut archive = zip::ZipArchive::new(io::Cursor::new(bytes))?;
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index)?;
            if entry.is_file() && entry.enclosed_name().and_then(|path| path.file_name().map(|name| name == PROGRAM)) == Some(true) {
                io::copy(&mut entry, &mut program)?;
                found = true;
                break;
            }
        }
    } else {
        let mut archive = tar::Archive::new(GzDecoder::new(bytes));
        for entry in archive.entries()? {
            let mut entry = entry?;
            if entry.header().entry_type().is_file() && entry.path()?.file_name().is_some_and(|name| name == PROGRAM) {
                io::copy(&mut entry, &mut program)?;
                found = true;
                break;
            }
        }
    }
    if !found {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "The archive contains no Pandoc executable"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        program.as_file().set_permissions(fs::Permissions::from_mode(0o755))?;
    }
    program.persist(dir.join(PROGRAM))?;
    Ok(())
}

pub async fn status(State(state): State<AppState>) -> Json<Value> {
    Json(json!({ "installed": state.converter.installed() }))
}

pub async fn install(State(state): State<AppState>) -> Response {
    let converter = Arc::clone(&state.converter);
    let task = tokio::spawn(async move { converter.install().await });
    let updates = stream::iter([Ok::<_, io::Error>("{\"state\":\"installing\"}\n".to_owned())])
        .chain(stream::once(async move {
            let update = match task.await {
                Ok(Ok(())) => json!({ "state": "installed" }),
                Ok(Err(message)) => json!({ "state": "error", "message": message }),
                Err(error) => json!({ "state": "error", "message": error.to_string() }),
            };
            Ok(format!("{update}\n"))
        }));
    ([("content-type", "application/x-ndjson")], Body::from_stream(updates)).into_response()
}

fn template(_theme: &str) -> &'static [u8] {
    include_bytes!("../converters/house.docx")
}

#[derive(Deserialize)]
pub struct Export {
    path: String,
    format: String,
    theme: String,
}

pub async fn export(
    State(state): State<AppState>,
    Param(id): Param<String>,
    Json(request): Json<Export>,
) -> Result<Response, Failure> {
    let root = files::root(&state, &id)?;
    let source = files::resolve(&root, &request.path)?;
    let relative = paths::from_wire(&request.path);
    let markdown = relative.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| {
        ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown")
    });
    if request.format != "docx" || !markdown || !source.is_file() {
        return Err((StatusCode::BAD_REQUEST, "Export requires a Markdown file and Word format".to_owned()));
    }
    if !state.converter.installed() {
        return Ok((StatusCode::ACCEPTED, Json(json!({ "needs": "converter" }))).into_response());
    }

    let folder = files::resolve(&root, &relative.parent().unwrap_or(Path::new("")).to_string_lossy())?;
    let name = relative.file_name().unwrap();
    let stem = relative.file_stem().unwrap().to_string_lossy();
    let scratch = tempfile::tempdir().map_err(files::failure)?;
    let reference = scratch.path().join("house.docx");
    fs::write(&reference, template(&request.theme)).map_err(files::failure)?;
    let output = tempfile::Builder::new().suffix(".docx").tempfile_in(&folder).map_err(files::failure)?.into_temp_path();
    let result = Command::new(state.converter.program())
        .arg(Path::new(".").join(name))
        .args(["--from=gfm", "--to=docx"])
        .arg(format!("--reference-doc={}", reference.display()))
        .arg(format!("--output={}", output.display()))
        .current_dir(&folder)
        .kill_on_drop(true)
        .output().await.map_err(files::failure)?;
    if !result.status.success() {
        return Err((StatusCode::INTERNAL_SERVER_ERROR, String::from_utf8_lossy(&result.stderr).trim().to_owned()));
    }
    let mut output = output;
    for number in 1.. {
        let name = if number == 1 { format!("{stem}.docx") } else { format!("{stem}-{number}.docx") };
        match output.persist_noclobber(folder.join(&name)) {
            Ok(()) => {
                let path = relative.with_file_name(name);
                return Ok(Json(json!({ "path": paths::wire(&path) })).into_response());
            }
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => output = error.path,
            Err(error) => return Err(files::failure(error.error)),
        }
    }
    unreachable!()
}
