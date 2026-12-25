//! Short Python a user approved, evaluated by Monty in a process of its own, which can only ask this Host for what that approval names.

use std::{io::{self, BufRead, Write}, process::Stdio, thread, time::Duration};

use futures_util::StreamExt;
use monty::{MontyRun, RunProgress};
use monty_types::{CallArgs, CompileOptions, DateTimeSource, ExcType, MontyException, MontyObject, NameLookupResult, ObjectRef, OsFunctionCall, OsPolicy, PrintWriter, ResourceLimits, ResourceTracker, SandboxTimeZone, SleepMode};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, process::{Child, ChildStdin, ChildStdout, Command}, time::{Instant, timeout}};
use tokio_util::codec::{FramedRead, LinesCodec};

use crate::{assistants::{calls::cut, integrations::deceptive}, memory, processes};

pub const CODE_BYTES: usize = 16 * 1024;
/// The most one input may hold.
pub const INPUT_BYTES: usize = 64 * 1024;
const STATE_BYTES: usize = 16 * 1024;
const NOTICE_CHARS: usize = 500;
pub const TITLE_CHARS: usize = 80;
/// The most tools it may read, and the most it may use.
pub const TOOLS: usize = 8;
const NAME_BYTES: usize = 32;
/// The most it may ask of the Host, whatever for.
const REQUESTS: usize = 100;
const LINE_BYTES: usize = 128 * 1024;
const REASON_BYTES: usize = 500;
const DEPTH: usize = 32;
/// Python sees the first limit; the process ends at the second.
const MEMORY: usize = 64 * 1024 * 1024;
const HEAP: usize = MEMORY + 16 * 1024 * 1024;
/// What Monty's own worker uses, as 1,000 nested calls overflow the main thread's stack on Windows.
const STACK: usize = 16 * 1024 * 1024;
const COMPILING: Duration = Duration::from_secs(10);
/// Python sees the first limit; the Host ends the process at the second. Neither counts time spent waiting for the Host.
const RUNNING: Duration = Duration::from_secs(2);
const STUCK: Duration = Duration::from_secs(5);

const SAVE: &str = "save";
const NOTIFY: &str = "notify";
const STATE: &str = "state";
const FAULT: &str = "The sandbox stopped unexpectedly.";
const MEMORY_SPENT: &str = "It used more than the 64 MiB of memory it may have.";
const TIME_SPENT: &str = "It ran for longer than it may.";

/// What a user approved to decide for them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Logic {
    pub name: String,
    pub code: String,
    /// What the code calls each answer it reads, in the order of the steps that read them.
    pub inputs: Vec<String>,
    /// What it calls each tool it may use, likewise.
    pub actions: Vec<String>,
}

impl Logic {
    pub fn new(name: &str, code: String, inputs: Vec<String>, actions: Vec<String>) -> Result<Self, String> {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() || name.chars().count() > TITLE_CHARS { return Err(format!("Give the logic a `name` of 1–{TITLE_CHARS} characters.")); }
        if code.trim().is_empty() || code.len() > CODE_BYTES { return Err("Provide up to 16 KiB of `code`.".to_owned()); }
        if name.chars().chain(code.chars()).any(deceptive) { return Err("The `logic` contains hidden or direction-changing characters. Remove them.".to_owned()); }
        if inputs.len().max(actions.len()) > TOOLS { return Err(format!("Give the logic at most {TOOLS} `inputs` and {TOOLS} `actions`.")); }
        check_names(inputs.iter().chain(&actions))?;
        Ok(Self { name, code, inputs, actions })
    }
}

/// What a worker is given to evaluate.
#[derive(Serialize, Deserialize)]
pub struct Job {
    pub code: String,
    pub inputs: Map<String, Value>,
    pub state: Value,
    /// The names of the tools it may use.
    pub actions: Vec<String>,
    /// The time it sees, in seconds since the epoch, and its zone's offset from UTC.
    pub now: i64,
    pub offset: i32,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Said {
    Compiled,
    /// Python called one of the names it was given, and waits for an empty line.
    Wants { name: String, given: Option<Value> },
    Ended,
    Failed(String),
}

fn say(said: &Said) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{}", serde_json::to_string(said)?)?;
    stdout.flush()
}

/// Runs as `stampede run-logic`: evaluates the one job on stdin, asking for each call on stdout.
pub fn run_logic() -> i32 {
    memory::cap(HEAP);
    processes::lower_priority();
    let ended = thread::Builder::new().stack_size(STACK).spawn(|| -> io::Result<()> {
        let mut lines = io::stdin().lock().lines();
        let job = serde_json::from_str(&lines.next().ok_or(io::ErrorKind::UnexpectedEof)??)?;
        let ended = evaluate(job, |name, given| {
            say(&Said::Wants { name, given })?;
            lines.next().ok_or(io::ErrorKind::UnexpectedEof)?.map(|_| ())
        });
        match ended {
            Ok(()) => say(&Said::Ended),
            Err(Stopped::Python(error)) => say(&Said::Failed(explain(&error))),
            Err(Stopped::Host(error)) => Err(error),
        }
    }).map(thread::JoinHandle::join);
    if matches!(ended, Ok(Ok(Ok(())))) { 0 } else { 1 }
}

enum Stopped {
    Python(MontyException),
    Host(io::Error),
}

impl From<MontyException> for Stopped {
    fn from(error: MontyException) -> Self { Self::Python(error) }
}

impl From<io::Error> for Stopped {
    fn from(error: io::Error) -> Self { Self::Host(error) }
}

fn explain(error: &MontyException) -> String {
    let summary = error.summary();
    if summary.starts_with("TimeoutError: feed time limit") { return TIME_SPENT.to_owned(); }
    if summary.starts_with("MemoryError: memory limit") { return MEMORY_SPENT.to_owned(); }
    match error.traceback().last() {
        Some(frame) => format!("Line {}: {summary}", frame.start.line),
        None => summary,
    }
}

fn refused(kind: ExcType, reason: impl Into<String>) -> MontyException {
    MontyException::new(kind, Some(reason.into()))
}

fn evaluate(job: Job, mut ask: impl FnMut(String, Option<Value>) -> io::Result<()>) -> Result<(), Stopped> {
    let (mut names, mut values): (Vec<_>, Vec<_>) = job.inputs.into_iter().map(|(name, value)| (name, object(value))).unzip();
    names.push(STATE.to_owned());
    values.push(object(job.state));
    for name in job.actions.into_iter().chain([SAVE, NOTIFY].map(str::to_owned)) {
        values.push(MontyObject::function(name.clone(), None));
        names.push(name);
    }
    // Nothing here may wait or read this computer's own clock.
    let policy = OsPolicy {
        datetime: DateTimeSource::Fixed { unix_seconds: job.now, microsecond: 0 },
        timezone: SandboxTimeZone::Fixed { offset_seconds: job.offset, name: None },
        sleep: SleepMode::CallHost, ..OsPolicy::default()
    };
    let run = MontyRun::new(job.code, "automation.py", names, CompileOptions::default())?.with_os_policy(policy);
    say(&Said::Compiled)?;
    let limits = ResourceLimits::default().max_feed_duration(RUNNING).max_memory(MEMORY);
    let mut progress = run.start(values, ResourceTracker::new(limits), PrintWriter::Disabled)?;
    loop {
        progress = match progress {
            RunProgress::Complete(_) => return Ok(()),
            RunProgress::FunctionCall(call) => match given(&call.function_name, &call.args) {
                Ok(given) => {
                    ask(call.function_name.clone(), given)?;
                    call.resume(MontyObject::none(), PrintWriter::Disabled)?
                }
                Err(error) => call.abort(error, PrintWriter::Disabled)?,
            },
            RunProgress::NameLookup(lookup) => lookup.resume(NameLookupResult::Undefined, PrintWriter::Disabled)?,
            RunProgress::OsCall(call) => {
                let error = match &call.function_call {
                    OsFunctionCall::Import(import) => refused(ExcType::ModuleNotFoundError, format!("{} isn't available to an Automation's logic. Use a Host program for that.", import.module)),
                    other => refused(ExcType::PermissionError, format!("{} isn't available to an Automation's logic.", <&str>::from(other))),
                };
                call.abort(error, PrintWriter::Disabled)?
            }
            RunProgress::ResolveFutures(waiting) => waiting.abort(refused(ExcType::RuntimeError, "Nothing here can be awaited."), PrintWriter::Disabled)?,
        };
    }
}

/// What a call passes on: one value to keep, one message, or nothing at all to a tool, whose arguments were approved already.
fn given(name: &str, args: &CallArgs) -> Result<Option<Value>, MontyException> {
    let mut values = args.args();
    let (value, extra) = (values.next(), values.next().is_some() || args.kwargs().next().is_some());
    match (name, value, extra) {
        (SAVE, Some(value), false) => json(value, DEPTH).map(Some).ok_or_else(|| refused(ExcType::TypeError, "save() takes one value made of None, bool, int, float, str, list and dict with str keys.")),
        (NOTIFY, Some(value), false) if value.as_str().is_some() => Ok(value.as_str().map(Value::from)),
        (SAVE, ..) => Err(refused(ExcType::TypeError, "save() takes one value.")),
        (NOTIFY, ..) => Err(refused(ExcType::TypeError, "notify() takes one str.")),
        (_, None, false) => Ok(None),
        _ => Err(refused(ExcType::TypeError, format!("{name}() takes no arguments. It always uses the ones the user approved."))),
    }
}

fn object(value: Value) -> MontyObject {
    match value {
        Value::Null => MontyObject::none(),
        Value::Bool(value) => MontyObject::bool(value),
        Value::Number(value) => value.as_i64().map_or_else(|| MontyObject::float(value.as_f64().unwrap_or(f64::NAN)), MontyObject::int),
        Value::String(value) => MontyObject::string(value),
        Value::Array(values) => MontyObject::list(values.into_iter().map(object)),
        Value::Object(fields) => MontyObject::dict(fields.into_iter().map(|(name, value)| (MontyObject::string(name), object(value)))),
    }
}

fn json(value: ObjectRef, depth: usize) -> Option<Value> {
    let depth = depth.checked_sub(1)?;
    match value.type_name() {
        "NoneType" => Some(Value::Null),
        "bool" => value.as_bool().map(Value::Bool),
        "int" => value.as_int().map(Value::from),
        "float" => value.as_float().and_then(Number::from_f64).map(Value::Number),
        "str" => value.as_str().map(Value::from),
        "list" | "tuple" => value.items()?.into_iter().map(|item| json(item, depth)).collect(),
        "dict" => value.pairs()?.into_iter().map(|(name, value)| Some((name.as_str()?.to_owned(), json(value, depth)?))).collect::<Option<Map<_, _>>>().map(Value::Object),
        _ => None,
    }
}

/// Whether `names` can all be given to Python along with those every job has.
fn check_names<'a>(names: impl Iterator<Item = &'a String>) -> Result<(), String> {
    let mut taken = vec![SAVE, NOTIFY, STATE];
    for name in names {
        let plain = name.len() <= NAME_BYTES && name.starts_with(|ch: char| ch.is_ascii_lowercase()) && name.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_');
        if !plain { return Err(format!("Name each input and action like porch_light, in up to {NAME_BYTES} characters.")); }
        if taken.contains(&name.as_str()) { return Err(format!("The name {name} is already taken.")); }
        taken.push(name);
    }
    Ok(())
}

/// What the Host must do before Python goes on.
pub enum Next {
    Use(String),
    /// It ended, with what to keep for next time and what to tell the user, if it said.
    Done { state: Option<Value>, notice: Option<String> },
}

/// A process evaluating one job, which ends with it.
pub struct Worker {
    child: Child,
    input: ChildStdin,
    output: FramedRead<ChildStdout, LinesCodec>,
    left: Duration,
    requests: usize,
    state: Option<Value>,
    notice: String,
}

impl Worker {
    /// Starts evaluating a job, or says why its code can't be.
    pub async fn start(job: &Job) -> Result<Self, String> {
        let mut command = Command::new(processes::executable().map_err(|error| error.to_string())?);
        command.arg("run-logic").env_clear().current_dir(std::env::temp_dir()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        #[cfg(windows)]
        command.envs(std::env::var_os("SYSTEMROOT").map(|root| ("SYSTEMROOT", root))).creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        let mut child = command.spawn().map_err(|error| format!("The sandbox couldn't start: {error}."))?;
        let (input, output) = (child.stdin.take().expect("piped stdin"), child.stdout.take().expect("piped stdout"));
        let mut worker = Self { child, input, output: FramedRead::new(output, LinesCodec::new_with_max_length(LINE_BYTES)), left: COMPILING, requests: 0, state: None, notice: String::new() };
        worker.tell(&serde_json::to_string(job).map_err(|error| error.to_string())?).await?;
        match worker.hear().await? {
            Said::Compiled => worker.left = STUCK,
            Said::Failed(error) => return Err(cut(&error, REASON_BYTES)),
            _ => return Err(FAULT.to_owned()),
        }
        Ok(worker)
    }

    /// Lets Python go on until it needs the Host.
    pub async fn next(&mut self) -> Result<Next, String> {
        loop {
            let (name, given) = match self.hear().await? {
                Said::Wants { name, given } => (name, given),
                Said::Ended => return Ok(Next::Done { state: self.state.take(), notice: Some(std::mem::take(&mut self.notice)).filter(|notice| !notice.is_empty()) }),
                Said::Failed(error) => return Err(cut(&error, REASON_BYTES)),
                Said::Compiled => return Err(FAULT.to_owned()),
            };
            self.requests += 1;
            if self.requests > REQUESTS { return Err(format!("It asked for more than {REQUESTS} things.")); }
            match (name.as_str(), given) {
                (SAVE, Some(state)) => {
                    if state.to_string().len() > STATE_BYTES { return Err("It tried to keep more than 16 KiB for next time.".to_owned()); }
                    self.state = Some(state);
                }
                (NOTIFY, Some(Value::String(text))) => {
                    let text = cut(&text, NOTICE_CHARS * 4);
                    if !self.notice.is_empty() && !text.is_empty() { self.notice.push('\n'); }
                    self.notice.push_str(&text);
                    if self.notice.chars().count() > NOTICE_CHARS { return Err(format!("It tried to tell you more than {NOTICE_CHARS} characters.")); }
                }
                (_, None) => return Ok(Next::Use(name)),
                _ => return Err(FAULT.to_owned()),
            }
            self.go_on().await?;
        }
    }

    /// Answers the call Python waits on.
    pub async fn go_on(&mut self) -> Result<(), String> {
        self.tell("").await
    }

    async fn tell(&mut self, line: &str) -> Result<(), String> {
        let sent = timeout(self.left, async { self.input.write_all(format!("{line}\n").as_bytes()).await?; self.input.flush().await }).await;
        if matches!(sent, Ok(Ok(()))) { Ok(()) } else { Err(self.fault().await) }
    }

    async fn hear(&mut self) -> Result<Said, String> {
        let started = Instant::now();
        let Ok(line) = timeout(self.left, self.output.next()).await else {
            let _ = self.child.kill().await;
            return Err(TIME_SPENT.to_owned());
        };
        self.left = self.left.saturating_sub(started.elapsed());
        match line {
            Some(Ok(line)) => serde_json::from_str(&line).map_err(|_| FAULT.to_owned()),
            Some(Err(_)) => Err("It passed Stampede too much at once.".to_owned()),
            None => Err(self.fault().await),
        }
    }

    /// Why the process ended without a word.
    async fn fault(&mut self) -> String {
        let _ = self.child.start_kill();
        let mut printed = Vec::new();
        if let Some(errors) = self.child.stderr.take() { let _ = timeout(STUCK, errors.take(4096).read_to_end(&mut printed)).await; }
        let status = self.child.wait().await.ok();
        // Rust reports an allocation the cap refused this way as it aborts.
        if String::from_utf8_lossy(&printed).contains("memory allocation of") { return MEMORY_SPENT.to_owned(); }
        status.map_or_else(|| FAULT.to_owned(), |status| format!("The sandbox stopped unexpectedly: {status}."))
    }
}
