//! The secrets the user enters for one approved server. The Host records only that it has them; their values stay in protected storage.

use std::{io, sync::Arc};

use axum::{Json, extract::{Path as Param, State}, http::StatusCode};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::{Assistants, integrations::{CHANGED, Integration, Material, Revision}, now, servers::{self, in_use, touch}};
use crate::{AppState, files::{self, Failure}, mcp_client::Credentials, secrets};

/// A secret a server needs, without its value.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Credential {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    saved_at: Option<i64>,
}

/// Where this Host keeps secrets.
#[derive(Debug, Serialize)]
pub struct Storage {
    place: &'static str,
    /// Why it can't be used, when last tried.
    #[serde(skip_serializing_if = "Option::is_none")]
    problem: Option<String>,
}

/// A row without `saved` is a value that may have been written but isn't to be used.
pub(super) const TABLES: &str = "
    CREATE TABLE integration_credentials (
        integration TEXT NOT NULL REFERENCES integrations(id), revision INTEGER NOT NULL, name TEXT NOT NULL, saved INTEGER,
        PRIMARY KEY (integration, revision, name)
    );";

/// What a value is kept under. Naming the revision keeps it from whatever replaces the server the user meant it for.
fn account(id: &str, revision: i64, name: &str) -> String {
    format!("{id}/{revision}/{name}")
}

fn saved(db: &Connection, id: &str, revision: i64, name: &str) -> rusqlite::Result<Option<i64>> {
    db.query_row("SELECT saved FROM integration_credentials WHERE integration = ? AND revision = ? AND name = ?", params![id, revision, name], |row| row.get(0)).optional().map(Option::flatten)
}

fn names(active: &Revision) -> &[String] {
    if let Material::Server { credentials, .. } = &active.material { credentials } else { &[] }
}

pub(super) fn generation(db: &Connection, id: &str, active: &Revision) -> rusqlite::Result<Option<i64>> {
    if names(active).is_empty() { return Ok(Some(0)); }
    db.query_row("SELECT credential_generation FROM integration_revisions WHERE integration = ?1 AND revision = ?2
        AND (SELECT COUNT(saved) FROM integration_credentials WHERE integration = ?1 AND revision = ?2) = ?3",
        params![id, active.revision, names(active).len() as i64], |row| row.get(0)).optional()
}

impl Assistants {
    pub(super) fn credentials(&self, db: &Connection, integration: &Integration, active: &Revision) -> rusqlite::Result<Vec<Credential>> {
        names(active).iter().map(|name| Ok(Credential { name: name.clone(), saved_at: saved(db, &integration.id, active.revision, name)? })).collect()
    }

    pub(super) fn storage(&self) -> Storage {
        Storage { place: secrets::PLACE, problem: self.servers.storage_problem.lock().unwrap().clone() }
    }

    /// Notes whether protected storage worked.
    fn kept<T>(&self, result: Result<T, String>) -> Result<T, String> {
        *self.servers.storage_problem.lock().unwrap() = result.as_ref().err().cloned();
        result
    }

    /// Takes a server's secrets out of protected storage, or says what the user has to do first.
    pub(super) async fn recall(&self, integration: &Integration, active: &Revision) -> Result<Credentials, String> {
        if names(active).is_empty() { return Ok(Credentials::new(Vec::new())); }
        let _entering = self.servers.entering.lock().await;
        let (mut found, mut missing) = (Vec::new(), Vec::new());
        for name in names(active) {
            let known = saved(&self.db.lock().unwrap(), &integration.id, active.revision, name).map_err(|error| error.to_string())?;
            let value = if known.is_some() { self.kept(secrets::read(&account(&integration.id, active.revision, name)).await)? } else { None };
            match value {
                Some(value) => found.push((name.clone(), value)),
                None => missing.push(name.clone()),
            }
        }
        if missing.is_empty() { return Ok(Credentials::new(found)); }
        self.kept(secrets::available().await)?;
        let needs = format!("It needs {}. Enter {} in Integrations, never in a Chat.", missing.join(", "), if missing.len() == 1 { "it" } else { "them" });
        let (id, revision) = (integration.id.clone(), active.revision);
        self.write(move |db| {
            for name in missing { db.execute("UPDATE integration_credentials SET saved = NULL WHERE integration = ? AND revision = ? AND name = ?", params![id, revision, name])?; }
            Ok(())
        }).await.map_err(|error| error.to_string())?;
        Err(needs)
    }

    async fn enter(self: Arc<Self>, integration: Integration, active: Revision, entry: Entry) -> Result<(), Failure> {
        let conflict = |reason: &str| (StatusCode::CONFLICT, reason.to_owned());
        let _entering = self.servers.entering.lock().await;
        let (id, revision, name) = (integration.id.clone(), active.revision, entry.name);
        let account = account(&id, revision, &name);
        let known = saved(&self.db.lock().unwrap(), &id, revision, &name).map_err(|error| files::failure(io::Error::other(error)))?;
        if known != entry.saved_at { return Err(conflict("Another Device changed this secret since you looked. Check it, then try again.")); }
        let unusable = |reason: String| (StatusCode::SERVICE_UNAVAILABLE, reason);
        // Invalidate approvals before the keyring can change, even if the Host stops between writes.
        let (row, named) = (id.clone(), name.clone());
        self.write(move |db| {
            db.execute("INSERT OR REPLACE INTO integration_credentials(integration, revision, name) VALUES (?, ?, ?)", params![row, revision, named])?;
            db.execute("UPDATE integration_revisions SET credential_generation = credential_generation + 1 WHERE integration = ? AND revision = ?", params![row, revision])?;
            touch(db, &row)
        }).await.map_err(files::failure)?;
        let used = if let Some(value) = entry.value {
            let label = format!("Stampede: {name} for {}", active.name);
            self.kept(secrets::write(&account, &label, &value).await).map_err(unusable)?;
            let id = id.clone();
            self.write(move |db| {
                // The server may have been replaced while the Host asked to unlock its storage.
                let used = in_use(db, &id, revision)?;
                if used { db.execute("UPDATE integration_credentials SET saved = ? WHERE integration = ? AND revision = ? AND name = ?", params![now().max(known.unwrap_or_default() + 1), id, revision, name])?; }
                touch(db, &id)?;
                Ok(used)
            }).await
        } else {
            self.kept(secrets::delete(&account).await).map_err(unusable)?;
            let id = id.clone();
            self.write(move |db| {
                db.execute("DELETE FROM integration_credentials WHERE integration = ? AND revision = ? AND name = ?", params![id, revision, name])?;
                touch(db, &id)?;
                in_use(db, &id, revision)
            }).await
        }.map_err(files::failure)?;
        if !used {
            self.sweep().await;
            return Err(conflict(CHANGED));
        }
        self.check(integration, active);
        Ok(())
    }

    /// Deletes the secrets of servers that are gone, trying again another time if storage can't be reached.
    pub(super) async fn sweep(&self) {
        let stale = {
            let db = self.db.lock().unwrap();
            let read = || -> rusqlite::Result<Vec<(String, i64, String)>> {
                db.prepare("SELECT c.integration, c.revision, c.name FROM integration_credentials c JOIN integrations i ON i.id = c.integration WHERE c.revision IS NOT i.active AND c.revision IS NOT i.previous AND c.revision IS NOT i.kept")?
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?.collect()
            };
            read()
        };
        let swept = async {
            for (id, revision, name) in stale.map_err(|error| error.to_string())? {
                secrets::delete(&account(&id, revision, &name)).await?;
                self.write(move |db| db.execute("DELETE FROM integration_credentials WHERE integration = ? AND revision = ? AND name = ?", params![id, revision, name]).map(|_| ())).await.map_err(|error| error.to_string())?;
            }
            Ok::<_, String>(())
        }.await;
        if let Err(error) = swept { eprintln!("cannot delete the secrets of a removed MCP server: {error}"); }
    }
}

/// One secret as the user typed it, or without a `value` to delete it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Entry {
    revision: i64,
    name: String,
    value: Option<String>,
    /// When the one on screen was saved.
    saved_at: Option<i64>,
}

pub async fn enter(State(state): State<AppState>, Param(id): Param<String>, Json(mut entry): Json<Entry>) -> Result<StatusCode, Failure> {
    let (integration, active) = servers::shown(&state, &id, entry.revision)?;
    if !names(&active).contains(&entry.name) { return Err((StatusCode::CONFLICT, CHANGED.to_owned())); }
    if let Some(value) = &mut entry.value {
        *value = value.trim().to_owned();
        if value.is_empty() || value.len() > secrets::BYTES || value.contains(char::is_control) {
            return Err((StatusCode::BAD_REQUEST, format!("Enter one line of up to {} characters.", secrets::BYTES)));
        }
    }
    // On its own task, as a Device that disconnects must not leave it half saved.
    tokio::spawn(Arc::clone(&state.assistants).enter(integration, active, entry)).await.map_err(|error| files::failure(io::Error::other(error)))??;
    Ok(StatusCode::NO_CONTENT)
}
