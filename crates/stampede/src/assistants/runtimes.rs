//! The programs a local MCP server can't start without: which this Host has, and how the user sets up a missing one for Home alone.

use std::{fs, io, path::{Path, PathBuf}, process::Stdio, sync::Arc, time::Duration};

use axum::{Json, extract::{Path as Param, State}, http::StatusCode};
use rusqlite::{Connection, OptionalExtension, Row, params};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use super::{Assistants, calls::Pinned, integrations::{self, CHANGED, Integration, Interpreter, Launched, Material, Revision, stored, text}, private_dir, servers::{self, Address, in_use, touch}};
use crate::{AppState, files::{self, Failure}, holder::Owner, mcp_client::{self, Fault, Stage, fault}};

const PROBE: Duration = Duration::from_secs(8);
const UV: &str = "0.14.0";
const UV_PROGRAMS: [&str; 2] = ["uv", "uvx"];
const ARCHIVE_BYTES: usize = 64 * 1024 * 1024;

/// A program a server needs, as its proposal states it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Requirement {
    program: String,
    /// The versions that will do, unless any will.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    install: Option<Install>,
}

/// How the proposing Agent would have a program installed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Install {
    /// Runs as it is once the user approves its text, without administrator rights.
    Script { interpreter: Interpreter, content: String },
    /// Waits in a Terminal, where only the user can run it.
    Command { command: String },
}

impl Requirement {
    fn any(program: &str) -> Self {
        Self { program: program.to_owned(), version: None, install: None }
    }

    /// Checks a requirement without running anything in it.
    pub(super) fn check(&self, readable: impl Fn(&str) -> bool) -> Result<(), String> {
        let named = self.program.len() <= 64 && self.program.starts_with(|ch: char| ch.is_ascii_alphanumeric()) && self.program.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._+-".contains(&byte));
        if !named { return Err("Name each required `program` as it would be found on PATH, such as uv.".to_owned()); }
        if self.version.as_deref().is_some_and(|version| VersionReq::parse(version).is_err()) { return Err(format!("Give the `version` of {} as a range, such as >=3.10.", self.program)); }
        let text = match &self.install {
            None => return Ok(()),
            Some(Install::Script { content, .. }) if elevates(content) => return Err(format!("Installing {} as an administrator is for the user to do. Give it as a `command` instead.", self.program)),
            Some(Install::Script { content: text, .. } | Install::Command { command: text }) => text,
        };
        if readable(text) { Ok(()) } else { Err(format!("Provide the complete text that installs {}, up to 64 KiB, with LF line endings and no hidden or direction-changing characters.", self.program)) }
    }

    /// Whether a server started with `program` is what this requirement is about.
    fn covers(&self, program: &str) -> bool {
        let program = bare(program);
        self.program == program || is_uv(&self.program) && is_uv(program)
    }

    pub(super) fn same(&self, other: &Self) -> bool {
        self.covers(&other.program)
    }

    fn met(&self, version: &Version) -> bool {
        self.version.as_ref().is_none_or(|range| VersionReq::parse(range).is_ok_and(|range| range.matches(version)))
    }

    fn plan(&self) -> Option<Plan> {
        match self.install.clone() {
            Some(Install::Script { interpreter, content }) => Some(Plan::Script { interpreter, content }),
            Some(Install::Command { command }) => Some(Plan::Command { command }),
            None if is_uv(&self.program) && self.met(&Version::parse(UV).expect("a version")) => {
                let (archive, sha256) = uv_archive()?;
                Some(Plan::Guided { version: UV, source: format!("https://github.com/astral-sh/uv/releases/download/{UV}/{archive}"), sha256 })
            }
            None => None,
        }
    }
}

/// Whether a script asks for administrator rights itself.
pub(super) fn elevates(script: &str) -> bool {
    script.split(|ch: char| !ch.is_ascii_alphanumeric()).any(|word| ["sudo", "gsudo", "doas", "pkexec", "runas"].iter().any(|other| word.eq_ignore_ascii_case(other)))
}

/// A program's name without its folder.
fn bare(program: &str) -> &str {
    let name = Path::new(program).file_name().and_then(|name| name.to_str()).unwrap_or(program);
    if cfg!(windows) { name.strip_suffix(".exe").unwrap_or(name) } else { name }
}

fn is_uv(program: &str) -> bool { UV_PROGRAMS.contains(&program) }

/// The Release archive of `UV` for this Host, with the SHA-256 its authors published.
fn uv_archive() -> Option<(&'static str, &'static str)> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => ("uv-x86_64-unknown-linux-musl.tar.gz", "faea6f7a44be208b108a0356a889cad02491e558920276c8622cf8c9d2caca08"),
        ("linux", "aarch64") => ("uv-aarch64-unknown-linux-musl.tar.gz", "b2e6fd5c9810c7a510850c23d53b673c46c38cbdf88c20c20a4e2f2fcc6c699c"),
        ("macos", "x86_64") => ("uv-x86_64-apple-darwin.tar.gz", "07fdb9ee2c47f75a690aa112499a47795d16f4d4c6003e1fb039d129a7f75f45"),
        ("macos", "aarch64") => ("uv-aarch64-apple-darwin.tar.gz", "9f29a3f22aff771cb5695eb5e3f77e359177e6d09ea0278b0aa3928ec6b63fb1"),
        ("windows", "x86_64") => ("uv-x86_64-pc-windows-msvc.zip", "4599e5fcab7f4eb1c1524c2ead0a95f825971b5d32015cdc22477193b4b7e27f"),
        ("windows", "aarch64") => ("uv-aarch64-pc-windows-msvc.zip", "8499027486706f43a068b484e8ff22cc2eafe84d9207da46de848832544ff404"),
        _ => return None,
    })
}

/// How a missing program would be set up, exactly as the user reviews it.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Plan {
    /// A Release Stampede knows, which it downloads and checks itself.
    Guided { version: &'static str, source: String, sha256: &'static str },
    Script { interpreter: Interpreter, content: String },
    Command { command: String },
}

#[derive(Debug, Serialize)]
struct Offer {
    #[serde(flatten)]
    plan: Plan,
    /// Where it runs, and where Stampede looks for the program besides PATH.
    folder: PathBuf,
    /// Names all of the above.
    digest: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Standing {
    Ready,
    Missing,
    /// This Host has it only in a version that won't do.
    Unsuitable,
    /// Not looked at closely, as nothing runs before approval.
    Unchecked,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Found {
    standing: Standing,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
}

/// A program a server needs, as Devices see it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Runtime {
    program: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    needs: Option<String>,
    #[serde(flatten)]
    found: Found,
    /// How to set it up, unless it's ready or nobody said how.
    #[serde(skip_serializing_if = "Option::is_none")]
    setup: Option<Offer>,
    /// How many times its setup was started.
    attempts: i64,
    /// The Terminal its setup is still open in.
    #[serde(skip_serializing_if = "Option::is_none")]
    terminal_id: Option<String>,
}

pub(super) const TABLES: &str = "
    CREATE TABLE integration_runtimes (
        integration TEXT NOT NULL REFERENCES integrations(id), revision INTEGER NOT NULL, program TEXT NOT NULL,
        found TEXT, attempts INTEGER NOT NULL DEFAULT 0, terminal TEXT, PRIMARY KEY (integration, program)
    );";

/// What a server needs and the names each may go by, with the program that starts a local one first.
fn needs(material: &Material, address: Option<&Address>) -> Vec<(Requirement, Vec<String>)> {
    let Material::Server { interpreter, requires, .. } = material else { return Vec::new() };
    let main: Vec<String> = match interpreter {
        Some(interpreter) => interpreter.names().iter().map(|name| (*name).to_owned()).collect(),
        None => match address {
            Some(Address::Stdio { program, .. }) => vec![program.clone()],
            _ => return Vec::new(),
        },
    };
    let covers = |requirement: &Requirement| main.iter().any(|name| requirement.covers(name));
    let first = requires.iter().find(|requirement| covers(requirement)).cloned().unwrap_or_else(|| Requirement::any(bare(&main[0])));
    let others = requires.iter().filter(|requirement| !covers(requirement)).map(|requirement| (requirement.clone(), vec![requirement.program.clone()]));
    std::iter::once((first, main.clone())).chain(others).collect()
}

/// Everywhere this Host has a program by one of `names`, in the order to prefer.
fn places<'a>(names: &'a [String], folders: &'a [PathBuf]) -> impl Iterator<Item = PathBuf> + 'a {
    names.iter().filter_map(|name| integrations::program(name))
        .chain(folders.iter().flat_map(move |folder| names.iter().filter(|name| !Path::new(name).is_absolute()).filter_map(move |name| integrations::program_in(bare(name), folder))))
}

/// Asks a program for its version, with no more of the Host's environment than a server gets.
async fn version(program: &Path) -> Option<Version> {
    let mut command = tokio::process::Command::new(program);
    command.arg("--version").env_clear().envs(mcp_client::environment()).current_dir(crate::home())
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    let output = tokio::time::timeout(PROBE, command.output()).await.ok()?.ok()?;
    String::from_utf8_lossy(&output.stdout).split_whitespace().map(|word| word.trim_start_matches('v'))
        .find_map(|word| Version::parse(word).or_else(|_| Version::parse(&format!("{word}.0"))).ok())
}

async fn look(requirement: &Requirement, names: &[String], folders: &[PathBuf], address: Option<&Address>, approved: Option<&Pinned>) -> Result<Found, Fault> {
    let mut unsuitable = None;
    let mut candidates = places(names, folders).collect::<Vec<_>>();
    if let Some(pin) = approved && !candidates.is_empty() {
        candidates.retain(|path| *path == pin.path);
        if candidates.is_empty() { return Err(Fault { altered: true, ..fault(Stage::Installation, format!("{} changed since this was approved.", pin.path.display())) }); }
    }
    for path in candidates {
        if requirement.version.is_none() { return Ok(Found { standing: Standing::Ready, path: Some(path), version: None }); }
        let reviewed = match address {
            Some(Address::Stdio { files, .. }) => files.get(path.to_string_lossy().as_ref()),
            _ => None,
        };
        if approved.is_some() || reviewed.is_some() {
            let file = path.clone();
            let digest = tokio::task::spawn_blocking(move || servers::digest(&file)).await.map_err(|error| fault(Stage::Installation, error))?.ok();
            if approved.is_some_and(|pin| Some(&pin.digest) != digest.as_ref()) {
                return Err(Fault { altered: true, ..fault(Stage::Installation, format!("{} changed since this was approved.", path.display())) });
            }
            if reviewed.is_some() && reviewed != digest.as_ref() { return Err(servers::altered(&path)); }
        }
        let version = version(&path).await;
        let standing = if version.as_ref().is_some_and(|version| requirement.met(version)) { Standing::Ready } else { Standing::Unsuitable };
        let found = Found { standing, path: Some(path), version: version.map(|version| version.to_string()) };
        if standing == Standing::Ready { return Ok(found); }
        unsuitable.get_or_insert(found);
    }
    Ok(unsuitable.unwrap_or(Found { standing: Standing::Missing, path: None, version: None }))
}

#[derive(Default)]
struct Kept {
    found: Option<Found>,
    attempts: i64,
    terminal: Option<String>,
}

fn kept(db: &Connection, id: &str, revision: i64, program: &str) -> rusqlite::Result<Kept> {
    let read = |row: &Row| {
        let found = if row.get_ref("found")? == rusqlite::types::ValueRef::Null { None } else { Some(stored(row, "found")?) };
        Ok(Kept { found, attempts: row.get("attempts")?, terminal: row.get("terminal")? })
    };
    db.query_row("SELECT * FROM integration_runtimes WHERE integration = ? AND revision = ? AND program = ?", params![id, revision, program], read).optional().map(Option::unwrap_or_default)
}

impl Assistants {
    fn uv_folder(&self, assistant: &str) -> PathBuf {
        self.dir.join(assistant).join("runtimes").join(format!("uv-{UV}"))
    }

    /// Where programs set up for an integration are: uv, which all of its Assistant's share, and whatever was installed for it alone.
    fn folders(&self, integration: &Integration) -> [PathBuf; 2] {
        [self.uv_folder(&integration.assistant), self.integration_dir(&integration.assistant, &integration.id).join("runtime")]
    }

    fn offer(&self, integration: &Integration, requirement: &Requirement) -> Option<Offer> {
        let plan = requirement.plan()?;
        let [shared, own] = self.folders(integration);
        let folder = if matches!(plan, Plan::Guided { .. }) { shared } else { own };
        let digest = files::hash(text(&(&plan, &folder)).as_bytes());
        Some(Offer { plan, folder, digest })
    }

    /// What a server in use needs, as last looked at.
    pub(super) fn runtimes(&self, db: &Connection, integration: &Integration, active: &Revision) -> rusqlite::Result<Vec<Runtime>> {
        let content = self.intact(integration, active).unwrap_or_default();
        needs(&active.material, serde_json::from_str(&content).ok().as_ref()).into_iter().map(|(requirement, _)| {
            let kept = kept(db, &integration.id, active.revision, &requirement.program)?;
            let found = kept.found.unwrap_or(Found { standing: Standing::Unchecked, path: None, version: None });
            let lacking = matches!(found.standing, Standing::Missing | Standing::Unsuitable);
            Ok(Runtime {
                setup: if lacking { self.offer(integration, &requirement) } else { None },
                program: requirement.program, needs: requirement.version, found, attempts: kept.attempts, terminal_id: kept.terminal.filter(|terminal| self.terminals.live(terminal)),
            })
        }).collect()
    }

    /// What a proposed server says it needs, looking only for where this Host has it.
    pub(super) fn proposed_runtimes(&self, integration: &Integration, pending: &Revision) -> Vec<Runtime> {
        let Material::Server { requires, .. } = &pending.material else { return Vec::new() };
        let folders = self.folders(integration);
        requires.iter().map(|requirement| {
            let path = places(std::slice::from_ref(&requirement.program), &folders).next();
            let standing = if path.is_some() { Standing::Unchecked } else { Standing::Missing };
            Runtime { program: requirement.program.clone(), needs: requirement.version.clone(), found: Found { standing, path, version: None }, setup: None, attempts: 0, terminal_id: None }
        }).collect()
    }

    /// Finds what a server needs on this Host: the program that starts a local one, if there is one, and the folders set up for it.
    pub(super) async fn ready(&self, integration: &Integration, active: &Revision, content: &str, mut approved: Option<&Pinned>) -> Result<(Option<PathBuf>, Vec<PathBuf>), Fault> {
        let folders = self.folders(integration);
        let address = serde_json::from_str(content).ok();
        let mut found = Vec::new();
        for (requirement, names) in needs(&active.material, address.as_ref()) {
            self.check_active(integration, active)?;
            found.push((look(&requirement, &names, &folders, address.as_ref(), approved.take()).await?, requirement));
        }
        let (id, revision) = (integration.id.clone(), active.revision);
        let rows: Vec<_> = found.iter().map(|(found, requirement)| (requirement.program.clone(), text(found))).collect();
        let attempts = self.write(move |db| {
            if !in_use(db, &id, revision)? { return Ok(Vec::new()); }
            rows.into_iter().map(|(program, found)| {
                db.execute("INSERT INTO integration_runtimes(integration, revision, program, found) VALUES (?1, ?2, ?3, ?4) ON CONFLICT(integration, program) DO UPDATE SET revision = ?2, found = ?4", params![id, revision, program, found])?;
                kept(db, &id, revision, &program).map(|kept| kept.attempts)
            }).collect()
        }).await.map_err(|error| fault(Stage::Installation, error))?;
        if let Some(index) = found.iter().position(|(found, _)| found.standing != Standing::Ready) {
            let (found, requirement) = &found[index];
            let program = &requirement.program;
            let lacks = match (&found.path, &found.version) {
                (None, _) => format!("this Host doesn't have {program}"),
                (Some(path), Some(version)) => format!("{program} {version} at {} isn't {}", path.display(), requirement.version.as_deref().unwrap_or_default()),
                (Some(path), None) => format!("{} doesn't say which version it is", path.display()),
            };
            let tried = attempts.get(index).is_some_and(|attempts| *attempts > 0);
            let lacks = if tried { format!("Its setup was started, but {lacks}.") } else { let mut lacks = lacks; lacks[..1].make_ascii_uppercase(); format!("{lacks}.") };
            let next = if requirement.plan().is_some() { "" } else { " Install it there, then check again, or ask Home for a version that says how." };
            return Err(fault(Stage::Installation, format!("{lacks}{next}")));
        }
        let program = found.first().and_then(|(found, _)| found.path.clone());
        Ok((program, folders.into_iter().filter(|folder| folder.is_dir()).collect()))
    }

    /// Starts one setup the user approved, or gives the Terminal of the one another Device just did. A setup is never started again by itself:
    /// what came of it is only ever found by looking.
    async fn begin(self: Arc<Self>, integration: Integration, active: Revision, approval: Approval) -> Result<Option<String>, Failure> {
        let conflict = |reason: &str| (StatusCode::CONFLICT, reason.to_owned());
        let _starting = self.servers.starting.lock().await;
        let content = self.intact(&integration, &active).ok_or_else(|| conflict(integrations::ALTERED))?;
        let address = serde_json::from_str(&content).ok();
        let needs = needs(&active.material, address.as_ref());
        let (requirement, names) = needs.iter().find(|(requirement, _)| requirement.program == approval.program).ok_or_else(|| conflict(CHANGED))?;
        let known = {
            let db = self.db.lock().unwrap();
            if !servers::available(&db, &integration.id, active.revision).map_err(broken)? { return Err(conflict(CHANGED)); }
            kept(&db, &integration.id, active.revision, &requirement.program).map_err(broken)?
        };
        let open = known.terminal.filter(|terminal| self.terminals.live(terminal));
        if open.is_some() && known.attempts == approval.attempts + 1 { return Ok(open); }
        if open.is_some() || known.attempts != approval.attempts { return Err(conflict("Its setup was already started since you looked. Check what came of it first.")); }
        let offer = self.offer(&integration, requirement).filter(|offer| offer.digest == approval.digest).ok_or_else(|| conflict(CHANGED))?;
        let found = look(requirement, names, &self.folders(&integration), address.as_ref(), None).await.map_err(|fault| conflict(&fault.reason))?;
        let _opening = self.opening.lock().await;
        if !servers::available(&self.db.lock().unwrap(), &integration.id, active.revision).map_err(broken)? { return Err(conflict(CHANGED)); }
        if found.standing == Standing::Ready {
            self.check(integration, active);
            return Ok(None);
        }
        private_dir(&offer.folder).map_err(files::failure)?;
        let script = self.integration_dir(&integration.assistant, &integration.id).join("setup");
        if let Plan::Script { content, .. } = &offer.plan { fs::write(&script, content).map_err(files::failure)?; }

        // Recorded first, so an interrupted start is never mistaken for none.
        let (id, revision, program) = (integration.id.clone(), active.revision, requirement.program.clone());
        self.write(move |db| {
            db.execute("INSERT INTO integration_runtimes(integration, revision, program, attempts) VALUES (?1, ?2, ?3, 1) ON CONFLICT(integration, program) DO UPDATE SET revision = ?2, attempts = attempts + 1, terminal = NULL", params![id, revision, program])?;
            touch(db, &id)
        }).await.map_err(files::failure)?;
        let scrollback = self.config.borrow().scrollback;
        let run = async |arguments: Vec<std::ffi::OsString>| {
            let command = std::iter::once(crate::processes::executable()?.into_os_string()).chain(arguments).collect();
            self.terminals.run(Owner::Drawer, &offer.folder, format!("Set up {}", requirement.program), command, &Default::default(), scrollback).await
        };
        let terminal = match &offer.plan {
            Plan::Guided { sha256, .. } => run(vec!["get-uv".into(), "--sha256".into(), sha256.into(), offer.folder.clone().into()]).await,
            Plan::Script { interpreter, content } => {
                run(vec!["run-script".into(), "--setup".into(), "--digest".into(), files::hash(content.as_bytes()).into(), "--interpreter".into(), interpreter.argument().into(), script.into()]).await
            }
            Plan::Command { command } => self.terminals.stage(Owner::Drawer, &offer.folder, None, command.clone(), scrollback).await,
        }.map_err(files::failure)?.id;
        let (id, program, opened) = (integration.id.clone(), requirement.program.clone(), terminal.clone());
        self.write(move |db| {
            db.execute("UPDATE integration_runtimes SET terminal = ? WHERE integration = ? AND revision = ? AND program = ?", params![opened, id, revision, program])?;
            touch(db, &id)
        }).await.map_err(files::failure)?;
        self.watch(integration.assistant, terminal.clone());
        Ok(Some(terminal))
    }

    /// Looks at what came of a setup once its Terminal closes.
    fn watch(self: &Arc<Self>, assistant: String, terminal: String) {
        let assistants = Arc::clone(self);
        tokio::spawn(async move {
            assistants.terminals.exited(&terminal).await;
            let ended = assistants.write(move |db| {
                let id: Option<String> = db.query_row("SELECT integration FROM integration_runtimes WHERE terminal = ?", [&terminal], |row| row.get(0)).optional()?;
                db.execute("UPDATE integration_runtimes SET terminal = NULL WHERE terminal = ?", [&terminal])?;
                if let Some(id) = &id { touch(db, id)?; }
                Ok(id)
            }).await;
            match ended.and_then(|id| Ok(id.map(|id| assistants.integration(&assistant, &id)).transpose()?.flatten())) {
                Ok(Some(integration)) => if let Some(active) = integration.active.clone() { assistants.check(integration, active) },
                Ok(None) => {}
                Err(error) => eprintln!("cannot follow a setup: {error}"),
            }
        });
    }

    /// Follows the setups that were open when the Host stopped.
    pub(super) fn resume_setups(self: &Arc<Self>) -> io::Result<()> {
        let open = {
            let db = self.db.lock().unwrap();
            let mut open = db.prepare("SELECT assistant, terminal FROM integration_runtimes JOIN integrations ON id = integration WHERE terminal IS NOT NULL").map_err(io::Error::other)?;
            open.query_map([], |row| Ok((row.get(0)?, row.get(1)?))).and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>).map_err(io::Error::other)?
        };
        for (assistant, terminal) in open { self.watch(assistant, terminal); }
        Ok(())
    }

    /// The Terminals an integration's setups are open in.
    pub(super) fn setup_terminals(&self, id: &str) -> io::Result<Vec<String>> {
        let db = self.db.lock().unwrap();
        let mut open = db.prepare("SELECT terminal FROM integration_runtimes WHERE integration = ? AND terminal IS NOT NULL").map_err(io::Error::other)?;
        open.query_map([id], |row| row.get(0)).and_then(Iterator::collect).map_err(io::Error::other)
    }
}

fn broken(error: rusqlite::Error) -> Failure { files::failure(io::Error::other(error)) }

/// The user's approval of one setup as a Device showed it, good for starting it once.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    revision: i64,
    program: String,
    digest: String,
    /// How many times it had been started then.
    attempts: i64,
}

#[derive(Serialize)]
pub struct Begun {
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    launched: Option<Launched>,
}

pub async fn begin(State(state): State<AppState>, Param(id): Param<String>, Json(approval): Json<Approval>) -> Result<Json<Begun>, Failure> {
    let (integration, active) = servers::shown(&state, &id, approval.revision)?;
    // On its own task, as a Device that disconnects must not leave a setup half started.
    let terminal = tokio::spawn(Arc::clone(&state.assistants).begin(integration, active, approval)).await.map_err(|error| files::failure(io::Error::other(error)))??;
    Ok(Json(Begun { launched: terminal.map(|terminal_id| Launched { terminal_id }) }))
}

#[derive(clap::Args)]
pub struct GetUvArgs {
    /// The archive the user approved.
    #[arg(long)]
    sha256: String,
    folder: PathBuf,
}

/// Downloads uv in its setup Terminal, which closes once uv is in place.
pub fn get_uv(args: GetUvArgs) -> io::Result<()> {
    println!("Downloading uv {UV}…");
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let Err(error) = runtime.block_on(download_uv(&args)) else { return Ok(()) };
    println!("\r\nuv wasn't set up: {error} Press Enter to close this Tab.");
    io::stdin().read_line(&mut String::new()).map(|_| ())
}

async fn download_uv(args: &GetUvArgs) -> Result<(), String> {
    let (archive, sha256) = uv_archive().ok_or("There is none for this computer.")?;
    if args.sha256 != sha256 { return Err("Stampede was updated since you approved it. Review it again.".to_owned()); }
    let url = format!("https://github.com/astral-sh/uv/releases/download/{UV}/{archive}");
    let failed = |error: reqwest::Error| format!("The download failed: {error}.");
    let mut response = reqwest::get(url).await.and_then(reqwest::Response::error_for_status).map_err(failed)?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > ARCHIVE_BYTES { return Err("The download is too large.".to_owned()); }
    }
    if files::hash(&bytes) != sha256 { return Err("The download isn't the one you approved, so it was thrown away.".to_owned()); }
    unpack_uv(archive, &bytes, &args.folder).map_err(|error| format!("{error}."))
}

fn unpack_uv(archive: &str, bytes: &[u8], folder: &Path) -> io::Result<()> {
    let name = |path: &Path| path.file_name().and_then(|name| name.to_str()).filter(|name| is_uv(bare(name))).map(|name| folder.join(name));
    let place = |file: &mut dyn io::Read, to: PathBuf| -> io::Result<()> {
        let mut staged = tempfile::NamedTempFile::new_in(folder)?;
        io::copy(file, &mut staged)?;
        #[cfg(unix)]
        staged.as_file().set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        staged.persist(to)?;
        Ok(())
    };
    if archive.ends_with(".zip") {
        let mut archive = zip::ZipArchive::new(io::Cursor::new(bytes)).map_err(io::Error::other)?;
        for index in 0..archive.len() {
            let mut file = archive.by_index(index).map_err(io::Error::other)?;
            let to = file.enclosed_name().and_then(|path| name(&path));
            if let Some(to) = to { place(&mut file, to)?; }
        }
    } else {
        for file in tar::Archive::new(flate2::read::GzDecoder::new(bytes)).entries()? {
            let mut file = file?;
            if let Some(to) = name(&file.path()?) { place(&mut file, to)?; }
        }
    }
    Ok(())
}
