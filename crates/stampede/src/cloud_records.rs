//! Reads what earlier Releases recorded about Cloud Hosts without reaching Fly.io, a Sprite or an open Project.

use std::{collections::BTreeMap, fs, io, path::{Path, PathBuf}, sync::Mutex};

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::watch;

use crate::projects::Project;

pub(crate) const RETIRED: &str = "Cloud Hosts are retired. Create a local worktree instead; Settings › Cloud Hosts explains how to recover work left on one.";

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum Recorded<T> {
    Missing,
    Unreadable { error: String },
    Found { value: T },
}

/// One recorded Cloud Host, with whatever fields its record still holds.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudHostRecord {
    pub id: Option<String>,
    pub service: Option<String>,
    pub parent: Option<String>,
    pub project: Option<String>,
    pub branch: Option<String>,
    pub path: Option<String>,
    pub tip: Option<String>,
    pub in_sync: Option<bool>,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudRecords {
    pub organization: Recorded<String>,
    pub hosts: Recorded<Vec<CloudHostRecord>>,
}

/// Reads the Fly.io organization from `config` and the Cloud Hosts recorded in `data_dir`, leaving both files as they are.
pub fn read(data_dir: &Path, config: &Path) -> CloudRecords {
    CloudRecords { organization: organization(config), hosts: hosts(&data_dir.join("cloud-hosts.json")) }
}

fn organization(config: &Path) -> Recorded<String> {
    let text = match fs::read_to_string(config) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Recorded::Missing,
        Err(error) => return Recorded::Unreadable { error: error.to_string() },
    };
    match toml::from_str::<toml::Table>(&text) {
        Ok(table) => match table.get("fly_organization") {
            None => Recorded::Missing,
            Some(toml::Value::String(slug)) => Recorded::Found { value: slug.clone() },
            Some(_) => Recorded::Unreadable { error: "fly_organization is not a string".to_owned() },
        },
        Err(error) => Recorded::Unreadable { error: parse_error(&text, &error) },
    }
}

/// Locates a syntax error without quoting the config, which may hold secrets.
fn parse_error(text: &str, error: &toml::de::Error) -> String {
    let message = error.message().trim_end();
    let Some(span) = error.span() else { return format!("TOML parse error: {message}") };
    let before = text.get(..span.start).unwrap_or(text);
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().unwrap_or_default().chars().count() + 1;
    format!("TOML parse error at line {line}, column {column}: {message}")
}

fn hosts(file: &Path) -> Recorded<Vec<CloudHostRecord>> {
    let bytes = match fs::read(file) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Recorded::Missing,
        Err(error) => return Recorded::Unreadable { error: error.to_string() },
    };
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Array(records)) => Recorded::Found { value: records.iter().map(|record| {
            let text = |field: &str| record[field].as_str().map(str::to_owned);
            CloudHostRecord {
                id: text("id"), service: text("service"), parent: text("parent"), project: text("project"),
                branch: text("branch"), path: text("path"), tip: text("tip"), in_sync: record["in_sync"].as_bool(),
            }
        }).collect() },
        Ok(_) => Recorded::Unreadable { error: "cloud-hosts.json does not hold a list".to_owned() },
        Err(error) => Recorded::Unreadable { error: error.to_string() },
    }
}

/// What this Host keeps of its former Cloud Hosts after a config save or a closed Project could lose it.
#[derive(Default, Deserialize, Serialize)]
struct Kept {
    organization: Option<String>,
    #[serde(default)]
    parents: BTreeMap<String, String>,
    #[serde(default)]
    acknowledged: bool,
}

/// A former Cloud Host as a Device shows it. Every field is historical: none says what the Sprite holds now.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FormerHost {
    pub sprite: Option<String>,
    pub address: Option<String>,
    pub parent: Option<String>,
    pub project: Option<String>,
    pub branch: Option<String>,
    pub path: Option<String>,
    pub tip: Option<String>,
    pub in_sync: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Recovery {
    pub acknowledged: bool,
    pub organization: Recorded<String>,
    pub hosts: Recorded<Vec<FormerHost>>,
    /// Where earlier Releases kept these records, for a user who must read them by hand.
    pub records: String,
    pub config: String,
    pub recovery_file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery_error: Option<String>,
}

/// Guides a returning user to work that may remain on former Cloud Hosts, without contacting Fly.io or any Sprite.
pub struct CloudRecovery {
    file: PathBuf,
    kept: Mutex<Kept>,
    state: watch::Sender<Option<Recovery>>,
}

impl CloudRecovery {
    /// Reads the records and keeps what a later config save or a closed Project could lose; call before anything writes the config.
    pub fn load(data_dir: &Path, config: &Path, open: &[Project]) -> Self {
        let file = data_dir.join("cloud-recovery.json");
        let (mut kept, existed, error) = match fs::read(&file) {
            Ok(bytes) => match serde_json::from_slice::<Kept>(&bytes) {
                Ok(kept) => (kept, true, None),
                Err(error) => (Kept::default(), true, Some(error.to_string())),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => (Kept::default(), false, None),
            Err(error) => (Kept::default(), true, Some(error.to_string())),
        };
        if let Some(error) = &error { eprintln!("cannot read {}: {error}", file.display()); }
        let readable = error.is_none();
        let aside = file.with_extension("json.unreadable");
        let (shown, error) = match error {
            None => match fs::read(&aside).ok().and_then(|bytes| serde_json::from_slice::<Kept>(&bytes).err()) {
                Some(error) => (aside, Some(error.to_string())),
                None => (file.clone(), None),
            },
            error => (file.clone(), error),
        };
        let records = read(data_dir, config);
        let mut changed = false;
        if let Recorded::Found { value } = &records.organization && kept.organization.as_ref() != Some(value) {
            kept.organization = Some(value.clone());
            changed = true;
        }
        if let Recorded::Found { value: hosts } = &records.hosts {
            let catalogue = Connection::open_with_flags(data_dir.join("sessions/archive.sqlite"), OpenFlags::SQLITE_OPEN_READ_ONLY).ok();
            for parent in hosts.iter().filter_map(|host| host.parent.as_ref()) {
                let path = match open.iter().find(|project| &project.id == parent) {
                    Some(project) => Some(project.path.clone()),
                    None if !kept.parents.contains_key(parent) => catalogue.as_ref()
                        .and_then(|catalogue| catalogue.query_row("SELECT path FROM projects WHERE id = ?", [parent], |row| row.get(0)).ok()),
                    None => None,
                };
                if let Some(path) = path && kept.parents.get(parent) != Some(&path) {
                    kept.parents.insert(parent.clone(), path);
                    changed = true;
                }
            }
        }
        let recovery = Self::recovery(&kept, records, data_dir, config, &shown, existed, error);
        if changed && readable && recovery.is_some() && let Err(error) = save(&file, &kept) {
            eprintln!("cannot save {}: {error}", file.display());
        }
        Self { file, kept: Mutex::new(kept), state: watch::Sender::new(recovery) }
    }

    fn recovery(kept: &Kept, records: CloudRecords, data_dir: &Path, config: &Path, file: &Path, existed: bool, error: Option<String>) -> Option<Recovery> {
        let organization = match records.organization {
            Recorded::Found { value } => Recorded::Found { value },
            recorded => kept.organization.clone().map_or(recorded, |value| Recorded::Found { value }),
        };
        let hosts = match records.hosts {
            Recorded::Found { value } => Recorded::Found { value: value.into_iter().map(|host| FormerHost {
                address: match (&host.id, &organization) {
                    (Some(sprite), Recorded::Found { value: slug }) => Some(format!("{sprite}--default--{slug}@sprites.dev")),
                    _ => None,
                },
                project: host.parent.as_ref().and_then(|parent| kept.parents.get(parent).cloned()),
                sprite: host.id, parent: host.parent, branch: host.branch, path: host.path, tip: host.tip, in_sync: host.in_sync,
            }).collect::<Vec<_>>() },
            Recorded::Missing => Recorded::Missing,
            Recorded::Unreadable { error } => Recorded::Unreadable { error },
        };
        let affected = existed || matches!(organization, Recorded::Found { .. })
            || match &hosts { Recorded::Missing => false, Recorded::Found { value } => !value.is_empty(), Recorded::Unreadable { .. } => true };
        affected.then(|| Recovery {
            acknowledged: kept.acknowledged, organization, hosts,
            records: data_dir.join("cloud-hosts.json").display().to_string(), config: config.display().to_string(),
            recovery_file: file.display().to_string(), recovery_error: error,
        })
    }

    pub fn subscribe(&self) -> watch::Receiver<Option<Recovery>> {
        self.state.subscribe()
    }

    /// Hides the notice on every Device. Settings still shows the records, and nothing is deleted.
    pub fn acknowledge(&self) -> io::Result<()> {
        let mut kept = self.kept.lock().unwrap();
        let unreadable = match self.state.borrow().as_ref() {
            Some(recovery) if !recovery.acknowledged => recovery.recovery_error.is_some(),
            _ => return Ok(()),
        };
        let aside = self.file.with_extension("json.unreadable");
        if unreadable && let Err(error) = fs::rename(&self.file, &aside)
            && error.kind() != io::ErrorKind::NotFound {
            return Err(error);
        }
        kept.acknowledged = true;
        save(&self.file, &kept)?;
        self.state.send_modify(|recovery| if let Some(recovery) = recovery {
            recovery.acknowledged = true;
            if unreadable { recovery.recovery_file = aside.display().to_string(); }
        });
        Ok(())
    }
}

fn save(file: &Path, kept: &Kept) -> io::Result<()> {
    let dir = file.parent().unwrap();
    fs::create_dir_all(dir)?;
    let mut temporary = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut temporary, kept).map_err(io::Error::other)?;
    temporary.persist(file).map(drop).map_err(|error| error.error)
}
