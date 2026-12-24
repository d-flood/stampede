//! Reads what earlier Releases recorded about Cloud Hosts without reaching Fly.io, a Sprite or an open Project.

use std::{fs, io, path::Path};

use serde::Serialize;
use serde_json::Value;

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum Recorded<T> {
    Missing,
    Unreadable { error: String },
    Found { value: T },
}

/// One recorded Cloud Host, with whatever fields its record still holds.
#[derive(Debug, Default, PartialEq, Serialize)]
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
