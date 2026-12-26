//! One program already on this Host, run for an Automation outside Stampede's sandbox, exactly as the user approved it.

use std::{collections::BTreeMap, path::{Path, PathBuf}, process::Stdio, sync::{Arc, Mutex}, time::Duration};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::{io::{AsyncRead, AsyncReadExt}, process::Command, time::{sleep, timeout}};

use super::{Assistants, calls::{Barred, Concern, Pinned, cut, held, permitted, stale, unmoved}, integrations, private_dir, runtimes::elevates, servers::{Address, digest}};
use crate::{chats::sessions::{Known, Proof}, mcp_client, processes};

const RUNNING: Duration = Duration::from_secs(10 * 60);
const GRACE: Duration = Duration::from_secs(2);
const PRINTED_BYTES: usize = 4 * 1024;
const NEEDS: usize = 12;

/// What to run, as asked.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wanted {
    /// Its name on PATH or its absolute path.
    pub path: String,
    #[serde(default)]
    pub arguments: Vec<String>,
    /// The names on PATH of other programs it can't work without.
    #[serde(default)]
    pub requires: Vec<String>,
}

/// An exact command, with all that identifies what it would run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Program {
    #[serde(flatten)]
    program: Pinned,
    arguments: Vec<String>,
    /// The files its arguments name, such as the script it runs.
    files: Vec<Pinned>,
    /// The other programs it needs, by their names on PATH.
    requires: BTreeMap<String, Pinned>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project: Option<Concern>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thread: Option<String>,
    /// Which directories it concerned when the user reviewed it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    checkouts: Vec<Proof>,
}

/// What came of a program that was started.
pub struct Ran {
    /// Why it didn't succeed, in Stampede's words alone.
    pub failed: Option<String>,
    /// Whether it was stopped partway, so what it did is unknown.
    pub uncertain: bool,
    pub printed: String,
}

impl Program {
    pub fn label(&self) -> String {
        let named = self.files.first().unwrap_or(&self.program);
        format!("Run {}", named.path.file_name().unwrap_or(named.path.as_os_str()).to_string_lossy())
    }

    /// The Thread whose target it is held to, if any.
    pub fn thread(&self) -> Option<&str> {
        self.thread.as_deref()
    }

    /// The same command, the Project it concerns and the Thread whose target it is held to, to be bound to what it would run now.
    pub fn wanted(&self) -> (Wanted, Option<String>, Option<String>) {
        let wanted = Wanted { path: self.program.path.to_string_lossy().into_owned(), arguments: self.arguments.clone(), requires: self.requires.keys().cloned().collect() };
        (wanted, self.project.as_ref().filter(|_| self.thread.is_none()).map(|project| project.id.clone()), self.thread.clone())
    }

    fn values(&self) -> Vec<Value> {
        self.arguments.iter().cloned().chain([self.program.path.to_string_lossy().into_owned()]).map(Value::from).collect()
    }

    /// Whether everything it would run is still what the user approved.
    pub async fn verify(&self) -> Result<(), Barred> {
        let program = self.clone();
        tokio::task::spawn_blocking(move || {
            for (name, pinned) in &program.requires {
                let found = integrations::program(name).ok_or_else(|| held(format!("This Host doesn't have {name}, which {} needs.", program.program.path.display())))?;
                if found != pinned.path { return Err(stale(format!("{name} is now {}, not the {} this was approved with.", found.display(), pinned.path.display()))); }
            }
            for Pinned { path, digest: approved } in [&program.program].into_iter().chain(&program.files).chain(program.requires.values()) {
                if !path.is_file() { return Err(held(format!("{} is no longer on this Host.", path.display()))); }
                if digest(path).map_err(|error| held(format!("Cannot read {}: {error}.", path.display())))? != *approved { return Err(stale(format!("{} changed since this was approved.", path.display()))); }
            }
            let unseen = program.arguments.iter().map(Path::new).find(|path| path.is_absolute() && path.is_file() && [&program.program].into_iter().chain(&program.files).all(|pinned| pinned.path != **path));
            if let Some(path) = unseen { return Err(stale(format!("{} wasn't there when this was approved.", path.display()))); }
            Ok(())
        }).await.unwrap_or_else(|error| Err(held(error.to_string())))
    }
}

impl Assistants {
    /// Finds exactly what a command would run now, so the user can approve that and nothing else.
    pub async fn pin_program(&self, assistant: &str, wanted: Wanted, project: Option<String>, thread: Option<String>, known: &[Known]) -> Result<Program, String> {
        let Wanted { path, arguments, requires } = wanted;
        if elevates(&path) || arguments.iter().any(|argument| elevates(argument)) { return Err("An Automation can't run anything as an administrator. That is for the user to do.".to_owned()); }
        if path.is_empty() || !Path::new(&path).is_absolute() && Path::new(&path).components().count() != 1 { return Err("Provide the program's `path` as a name on PATH or an absolute path.".to_owned()); }
        if requires.len() > NEEDS || requires.iter().any(|name| name.is_empty() || Path::new(name).components().count() != 1) { return Err(format!("Name at most {NEEDS} programs in `requires`, each as it would be found on PATH.")); }
        let (program, requires, files, arguments) = tokio::task::spawn_blocking(move || {
            let Address::Stdio { program, arguments, files } = Address::local(path, arguments)? else { return Err("Provide a program on this Host.".to_owned()) };
            let pin = |name: &str| {
                let path = integrations::program(name).ok_or_else(|| format!("This Host doesn't have {name}. Ask the user to install it first."))?;
                Pinned::read(path)
            };
            let requires = requires.into_iter().map(|name| Ok((pin(&name)?, name))).map(|found| found.map(|(pinned, name)| (name, pinned))).collect::<Result<BTreeMap<_, _>, String>>()?;
            let program = pin(&program)?;
            let files = files.into_iter().map(|(path, digest)| Pinned { path: PathBuf::from(path), digest }).filter(|file| file.path != program.path).collect();
            Ok((program, requires, files, arguments))
        }).await.map_err(|error| error.to_string())??;
        let mut program = Program { program, arguments, files, requires, project: None, thread, checkouts: Vec::new() };
        (program.project, program.checkouts) = self.concern(project, program.thread.as_deref(), &program.values(), known).await?;
        self.permits(assistant, &program, known).map_err(|barred| barred.reason)?;
        Ok(program)
    }

    /// Whether what a program concerns is as it was, and the user still lets its Assistant act on it.
    pub fn permits(&self, assistant: &str, program: &Program, known: &[Known]) -> Result<(), Barred> {
        unmoved(&program.checkouts, self.host())?;
        permitted(&self.db.lock().unwrap(), assistant, program.project.as_ref(), &program.values(), known)
    }

    /// Runs a program once and only once, with no secret of this Host's in its environment.
    pub async fn run(&self, assistant: &str, program: &Program) -> Result<Ran, String> {
        let folder = self.dir.join(assistant).join("programs");
        private_dir(&folder).map_err(|error| error.to_string())?;
        let path = &program.program.path;
        let mut command = Command::new(path);
        command.args(&program.arguments).current_dir(folder).env_clear().envs(mcp_client::environment())
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        let mut child = processes::spawn_grouped_async(&mut command, processes::Group::WithoutTerminal).map_err(|error| format!("{} couldn't start: {error}.", path.display()))?;
        let pid = child.id();
        let printed = [child.stdout.take().map(|stream| keep(stream, false)), child.stderr.take().map(|stream| keep(stream, true))];
        let ended = timeout(RUNNING, child.wait()).await;
        if ended.is_err() { processes::end_group(&mut child, pid, GRACE).await; }
        if let Some(pid) = pid { processes::end_remaining(pid, GRACE).await; }
        // The last of what it printed can arrive after it exits.
        sleep(Duration::from_millis(50)).await;
        let printed = printed.into_iter().flatten().map(|kept| cut(&String::from_utf8_lossy(&kept.lock().unwrap()), PRINTED_BYTES)).filter(|text| !text.is_empty()).collect::<Vec<_>>().join("\n");
        let (failed, uncertain) = match ended {
            Ok(Ok(status)) if status.success() => (None, false),
            Ok(Ok(status)) => (Some(format!("{} failed ({status}).", path.display())), false),
            Ok(Err(error)) => (Some(format!("Stampede lost track of {}: {error}.", path.display())), true),
            Err(_) => (Some(format!("{} was still running after 10 minutes, so Stampede stopped it. It may have done part of its work.", path.display())), true),
        };
        Ok(Ran { failed, uncertain, printed })
    }
}

/// Reads all a program prints so it never waits, keeping only the start of it, or the end.
fn keep(mut stream: impl AsyncRead + Send + Unpin + 'static, end: bool) -> Arc<Mutex<Vec<u8>>> {
    let kept = Arc::new(Mutex::new(Vec::new()));
    let shared = Arc::clone(&kept);
    tokio::spawn(async move {
        let mut chunk = [0; 4096];
        while let Ok(read @ 1..) = stream.read(&mut chunk).await {
            let mut kept = shared.lock().unwrap();
            if end || kept.len() <= PRINTED_BYTES { kept.extend_from_slice(&chunk[..read]); }
            if end { let extra = kept.len().saturating_sub(PRINTED_BYTES); kept.drain(..extra); }
        }
    });
    kept
}
