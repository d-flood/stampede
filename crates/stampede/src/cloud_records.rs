//! Reads what earlier Releases recorded about Cloud Hosts without reaching Fly.io, a Sprite or an open Project.

use std::{collections::BTreeMap, fs, io, path::{Path, PathBuf}, sync::Mutex};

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
        Err(error) => Recorded::Unreadable { error: error.to_string() },
    }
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
        let (mut kept, readable) = match fs::read(&file) {
            Ok(bytes) => match serde_json::from_slice::<Kept>(&bytes) {
                Ok(kept) => (kept, true),
                Err(error) => {
                    eprintln!("cannot read {}: {error}", file.display());
                    (Kept::default(), false)
                }
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => (Kept::default(), true),
            Err(error) => {
                eprintln!("cannot read {}: {error}", file.display());
                (Kept::default(), false)
            }
        };
        let records = read(data_dir, config);
        let mut changed = false;
        if let Recorded::Found { value } = &records.organization && kept.organization.as_ref() != Some(value) {
            kept.organization = Some(value.clone());
            changed = true;
        }
        if let Recorded::Found { value: hosts } = &records.hosts {
            for parent in hosts.iter().filter_map(|host| host.parent.as_ref()) {
                if let Some(project) = open.iter().find(|project| &project.id == parent) && kept.parents.get(parent) != Some(&project.path) {
                    kept.parents.insert(parent.clone(), project.path.clone());
                    changed = true;
                }
            }
        }
        let recovery = Self::recovery(&kept, records, data_dir, config);
        if changed && readable && recovery.is_some() && let Err(error) = save(&file, &kept) {
            eprintln!("cannot save {}: {error}", file.display());
        }
        Self { file, kept: Mutex::new(kept), state: watch::Sender::new(recovery) }
    }

    fn recovery(kept: &Kept, records: CloudRecords, data_dir: &Path, config: &Path) -> Option<Recovery> {
        let organization = match records.organization {
            Recorded::Missing => kept.organization.clone().map_or(Recorded::Missing, |value| Recorded::Found { value }),
            recorded => recorded,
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
        let affected = organization != Recorded::Missing || match &hosts { Recorded::Missing => false, Recorded::Found { value } => !value.is_empty(), Recorded::Unreadable { .. } => true };
        affected.then(|| Recovery {
            acknowledged: kept.acknowledged, organization, hosts,
            records: data_dir.join("cloud-hosts.json").display().to_string(), config: config.display().to_string(),
        })
    }

    pub fn subscribe(&self) -> watch::Receiver<Option<Recovery>> {
        self.state.subscribe()
    }

    /// Hides the notice on every Device. Settings still shows the records, and nothing is deleted.
    pub fn acknowledge(&self) -> io::Result<()> {
        if self.state.borrow().as_ref().is_none_or(|recovery| recovery.acknowledged) { return Ok(()) }
        let mut kept = self.kept.lock().unwrap();
        kept.acknowledged = true;
        save(&self.file, &kept)?;
        self.state.send_modify(|recovery| if let Some(recovery) = recovery { recovery.acknowledged = true });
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
