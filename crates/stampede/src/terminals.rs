use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
};

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::{
    io::AsyncWriteExt,
    process::Command,
    sync::{broadcast, mpsc, watch},
    time::Instant,
};
use tokio_util::codec::{FramedRead, LengthDelimitedCodec};
use uuid::Uuid;

use crate::{
    holder::{self, Owner, Record},
    ipc::{self, OwnedReadHalf, OwnedWriteHalf},
    projects::Project,
    protocol::{self, Message, Size, Title},
};

pub(crate) fn default_shell() -> [std::ffi::OsString; 2] {
    #[cfg(windows)]
    {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let shell = std::env::split_paths(&path).map(|directory| directory.join("pwsh.exe"))
            .find(|candidate| candidate.is_file())
            .and_then(|candidate| std::path::absolute(candidate).ok())
            .unwrap_or_else(|| crate::programs::resolve("powershell.exe", None));
        [shell.into_os_string(), "-NoLogo".into()]
    }
    #[cfg(unix)]
    {
        [std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into()), "-l".into()]
    }
}

#[cfg(windows)]
pub(crate) fn command_shell(setting: Option<&[String]>) -> std::ffi::OsString {
    setting.and_then(|args| args.first()).map(Into::into).unwrap_or_else(|| default_shell()[0].clone())
}

#[cfg(windows)]
pub(crate) fn shell_name(program: &std::ffi::OsStr) -> String {
    Path::new(program).file_stem().unwrap_or(program).to_string_lossy().to_ascii_lowercase()
}

pub(crate) fn shell_command(setting: Option<&[String]>, command: &str, profile: bool) -> io::Result<Command> {
    #[cfg(windows)]
    {
        let program = command_shell(setting);
        let mut builder = Command::new(&program);
        match shell_name(&program).as_str() {
            "pwsh" | "powershell" => {
                builder.args(["-NoLogo", "-NonInteractive"]);
                if !profile { builder.arg("-NoProfile"); }
                builder.args(["-Command", command]);
            }
            "cmd" => {
                if !profile { builder.arg("/D"); }
                builder.args(["/S", "/C"]);
                builder.raw_arg(format!(r#""{command}""#));
            }
            "bash" | "sh" => { builder.args([if profile { "-lc" } else { "-c" }, command]); }
            _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("Unsupported shell setting: {}", program.to_string_lossy()))),
        }
        Ok(builder)
    }
    #[cfg(unix)]
    {
        let _ = setting;
        let program = if profile { std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_owned()) } else { "sh".to_owned() };
        let mut builder = Command::new(program);
        builder.args([if profile { "-lc" } else { "-c" }, command]);
        Ok(builder)
    }
}

type Frames = FramedRead<OwnedReadHalf, LengthDelimitedCodec>;

pub struct Terminals {
    data_dir: PathBuf,
    cloud: bool,
    config: watch::Receiver<Arc<crate::config::Config>>,
    terminals: Mutex<Vec<(String, Slot)>>,
    changed: broadcast::Sender<Owner>,
    titles: broadcast::Sender<(String, String)>,
    printed: watch::Sender<Option<Instant>>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Terminal {
    pub id: String,
    pub owner: Owner,
    pub label: String,
    pub state: State,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub running: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending: Option<String>,
    pub on_offer: bool,
    #[serde(skip)]
    chat_id: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct Staged {
    chat_id: String,
    command: Option<String>,
}

enum Launch<'a> {
    Shell(Option<Staged>),
    Command { label: String, program: Vec<std::ffi::OsString>, env: &'a BTreeMap<String, String> },
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Live,
    Closing,
    Ended,
}

enum Slot {
    Live(Arc<Entry>),
    Ended(Terminal, Size),
}

struct Entry {
    terminal: Mutex<Terminal>,
    shell: String,
    fixed: Option<String>,
    title: Mutex<Title>,
    control: mpsc::UnboundedSender<Message>,
    size: watch::Sender<Size>,
    lead: Mutex<Lead>,
}

#[derive(Default)]
struct Lead {
    device: Option<String>,
    sizes: HashMap<String, Size>,
}

pub struct Attachment {
    pub size: watch::Receiver<Size>,
    pub output: Output,
}

pub enum Output {
    Live { frames: Frames, _writer: OwnedWriteHalf },
    Saved(Option<Vec<u8>>),
}

impl Output {
    pub async fn next(&mut self) -> Option<Vec<u8>> {
        match self {
            Output::Live { frames, .. } => {
                while let Some(Ok(frame)) = frames.next().await {
                    if let Ok(Some(Message::Snapshot(bytes) | Message::Output(bytes))) =
                        protocol::decode(&frame)
                    {
                        return Some(bytes);
                    }
                }
                None
            }
            Output::Saved(saved) => saved.take(),
        }
    }
}

impl Terminals {
    pub fn new(data_dir: PathBuf, cloud: bool, config: watch::Receiver<Arc<crate::config::Config>>) -> Self {
        Self {
            data_dir,
            cloud,
            config,
            terminals: Mutex::default(),
            changed: broadcast::Sender::new(64),
            titles: broadcast::Sender::new(64),
            printed: watch::Sender::default(),
        }
    }

    pub async fn restore(self: &Arc<Self>) -> io::Result<()> {
        let entries = match fs::read_dir(self.data_dir.join("terminals")) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            entries => entries?,
        };
        let mut records = Vec::new();
        for entry in entries {
            let path = entry?.path();
            if path.extension() != Some("json".as_ref()) {
                continue;
            }
            match read_record(&path) {
                Ok(record) => records.push(record),
                Err(error) => eprintln!("cannot read {}: {error}", path.display()),
            }
        }
        records.sort_by_key(|record| record.created);
        for record in records {
            match self.open(record.clone()).await {
                Ok(_) => {}
                Err(error) if ipc::gone(&error) => {
                    self.end(record)?;
                }
                Err(error) => eprintln!("cannot reattach terminal {}: {error}", record.id),
            }
        }
        Ok(())
    }

    fn end(&self, record: Record) -> io::Result<()> {
        let size = record.size;
        let (terminal, ..) = self.describe(record)?;
        let terminal = Terminal { state: State::Ended, ..terminal };
        self.terminals.lock().unwrap().push((terminal.id.clone(), Slot::Ended(terminal, size)));
        Ok(())
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Owner> {
        self.changed.subscribe()
    }

    pub fn subscribe_titles(&self) -> broadcast::Receiver<(String, String)> {
        self.titles.subscribe()
    }

    /// When any Terminal last printed, to within `holder::PRINTED_EVERY`.
    pub fn printed(&self) -> watch::Receiver<Option<Instant>> {
        self.printed.subscribe()
    }

    pub fn list(&self) -> Vec<Terminal> {
        let terminals = self.terminals.lock().unwrap();
        terminals
            .iter()
            .map(|(_, slot)| match slot {
                Slot::Live(entry) => entry.terminal.lock().unwrap().clone(),
                Slot::Ended(terminal, _) => terminal.clone(),
            })
            .collect()
    }

    pub fn owned(&self, owner: &Owner) -> Vec<Terminal> {
        self.list().into_iter().filter(|terminal| terminal.owner == *owner).collect()
    }

    pub async fn create(
        self: &Arc<Self>,
        project: Option<&Project>,
        scrollback: usize,
        device: &str,
    ) -> io::Result<Terminal> {
        let (owner, cwd) = match project {
            Some(project) => (Owner::Project(project.id.clone()), PathBuf::from(&project.path)),
            None => (Owner::Drawer, crate::home()),
        };
        self.create_at(owner, &cwd, scrollback, device, Launch::Shell(None)).await
    }

    pub async fn stage(
        self: &Arc<Self>,
        owner: Owner,
        cwd: &Path,
        chat_id: &str,
        command: String,
        scrollback: usize,
    ) -> io::Result<Terminal> {
        let staged = Staged { chat_id: chat_id.to_owned(), command: Some(command) };
        self.create_at(owner, cwd, scrollback, "", Launch::Shell(Some(staged))).await
    }

    /// Runs `command` at once in place of a shell, so the Terminal ends when the command does.
    pub async fn run(
        self: &Arc<Self>,
        owner: Owner,
        cwd: &Path,
        label: String,
        command: Vec<std::ffi::OsString>,
        env: &BTreeMap<String, String>,
        scrollback: usize,
    ) -> io::Result<Terminal> {
        self.create_at(owner, cwd, scrollback, "", Launch::Command { label, program: command, env }).await
    }

    pub async fn exited(&self, id: &str) {
        let mut changed = self.changed.subscribe();
        while self.live(id) {
            if let Err(broadcast::error::RecvError::Closed) = changed.recv().await {
                return;
            }
        }
    }

    async fn create_at(
        self: &Arc<Self>,
        owner: Owner,
        cwd: &Path,
        scrollback: usize,
        device: &str,
        launch: Launch<'_>,
    ) -> io::Result<Terminal> {
        let id = format!("{:016x}", Uuid::new_v4().as_u64_pair().1);
        let mut command = Command::new(crate::processes::executable()?);
        for key in ["STAMPEDE_HOOK_URL", "STAMPEDE_TERMINAL_ID", "STAMPEDE_DATA_DIR"] {
            command.env_remove(key);
        }
        if self.cloud { command.envs(crate::cloud_logins::Logins::read(&self.data_dir)?.environment()); }
        let (program, staged, label) = match launch {
            Launch::Shell(staged) => {
                let shell = self.config.borrow().shell.as_ref().map(|args| args.iter().map(std::ffi::OsString::from).collect::<Vec<_>>());
                (shell.unwrap_or_else(|| default_shell().to_vec()), staged, None)
            }
            Launch::Command { label, program, env } => {
                command.envs(env);
                (program, None, Some(label))
            }
        };
        command.arg("hold").arg("--data-dir").arg(&self.data_dir).arg("--id").arg(&id);
        command.arg("--scrollback").arg(scrollback.to_string());
        command.arg("--cwd").arg(cwd);
        if let Owner::Project(id) = owner { command.arg("--project").arg(id); }
        command.arg("--").args(program);
        command.stdin(Stdio::null()).stdout(Stdio::null());
        #[cfg(unix)]
        let status = command.stderr(Stdio::null()).status().await?;
        #[cfg(windows)]
        let status = {
            let output = command.stderr(Stdio::piped()).output().await?;
            if !output.status.success() {
                return Err(io::Error::other(format!("holder {}: {}", output.status, String::from_utf8_lossy(&output.stderr))));
            }
            output.status
        };
        if !status.success() {
            return Err(io::Error::other(format!("holder {status}")));
        }
        if let Some(staged) = staged { self.save_staged(&id, &staged)?; }
        if let Some(label) = label { fs::write(self.label_path(&id), label)?; }
        let record = read_record(&holder::record_path(&self.data_dir, &id))?;
        let terminal = self.open(record).await?;
        self.lead(&id, device);
        Ok(terminal)
    }

    async fn open(self: &Arc<Self>, record: Record) -> io::Result<Terminal> {
        let (mut frames, mut writer, initial) = connect(&self.data_dir, &record.id).await?;
        let (control, mut pending) = mpsc::unbounded_channel();
        let size = record.size;
        if record.closing {
            let _ = control.send(Message::Hangup);
        }
        let (mut terminal, shell, mut title) = self.describe(record)?;
        let fixed = fs::read_to_string(self.label_path(&terminal.id)).ok();
        if let Some(initial) = initial {
            title = initial;
            terminal.label = label(&shell, &title);
            terminal.running = title.running.clone();
        }
        if let Some(fixed) = &fixed { terminal.label.clone_from(fixed); }
        let entry = Arc::new(Entry {
            terminal: Mutex::new(terminal.clone()),
            shell,
            fixed,
            title: Mutex::new(title),
            control,
            size: watch::Sender::new(size),
            lead: Mutex::default(),
        });
        self.terminals.lock().unwrap().push((terminal.id.clone(), Slot::Live(Arc::clone(&entry))));
        let _ = self.changed.send(terminal.owner.clone());
        let terminals = Arc::clone(self);
        let (id, owner) = (terminal.id.clone(), terminal.owner.clone());
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    Some(message) = pending.recv() => {
                        if writer.write_all(&protocol::encode(&message)).await.is_err() {
                            break;
                        }
                    }
                    frame = frames.next() => {
                        let Some(Ok(frame)) = frame else { break };
                        match protocol::decode(&frame) {
                            Ok(Some(Message::TitleChanged(title))) => {
                                let running = title.running.clone();
                                if let Some(label) = entry.retitle(title) {
                                    let _ = terminals.titles.send((id.clone(), label));
                                }
                                if entry.running(running) {
                                    let _ = terminals.changed.send(owner.clone());
                                }
                            }
                            Ok(Some(Message::Printed)) => {
                                terminals.printed.send_replace(Some(Instant::now()));
                            }
                            _ => {}
                        }
                    }
                }
            }
            terminals.terminals.lock().unwrap().retain(|(other, _)| *other != id);
            let _ = fs::remove_file(terminals.staged_path(&id));
            let _ = fs::remove_file(terminals.label_path(&id));
            let _ = terminals.changed.send(owner);
        });
        Ok(terminal)
    }

    pub async fn attach(&self, id: &str) -> io::Result<Attachment> {
        if let Some((_, size)) = self.ended(id) {
            let saved = match tokio::fs::read(holder::scrollback_path(&self.data_dir, id)).await {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
                saved => saved?,
            };
            return Ok(Attachment {
                size: watch::channel(size).1,
                output: Output::Saved(Some(saved)),
            });
        }
        let entry = self.get(id).ok_or(io::ErrorKind::NotFound)?;
        let (frames, mut writer, _) = connect(&self.data_dir, id).await?;
        writer.write_all(&protocol::encode(&Message::Attach)).await?;
        Ok(Attachment {
            size: entry.size.subscribe(),
            output: Output::Live {
                frames,
                _writer: writer,
            },
        })
    }

    pub fn input(&self, id: &str, device: &str, bytes: Vec<u8>) {
        self.lead(id, device);
        if let Some(entry) = self.get(id) {
            let _ = entry.control.send(Message::Input(bytes));
        }
    }

    pub fn submit(&self, id: &str, device: &str, text: String) -> io::Result<()> {
        let entry = self.get(id).ok_or(io::ErrorKind::NotFound)?;
        let mut terminal = entry.terminal.lock().unwrap();
        if terminal.pending.is_none() { return Ok(()); }
        self.save_staged(id, &Staged { chat_id: terminal.chat_id.clone().unwrap(), command: None })?;
        terminal.pending = None;
        entry.control.send(Message::Input(text.into_bytes())).map_err(io::Error::other)?;
        let _ = self.changed.send(terminal.owner.clone());
        drop(terminal);
        self.lead(id, device);
        Ok(())
    }

    pub fn for_chat(&self, id: &str, chat_id: &str) -> Option<Terminal> {
        self.list().into_iter().find(|terminal| terminal.id == id && terminal.chat_id.as_deref() == Some(chat_id))
    }

    pub async fn read(&self, id: &str) -> io::Result<String> {
        let mut attachment = self.attach(id).await?;
        let size = *attachment.size.borrow();
        let bytes = tokio::time::timeout(std::time::Duration::from_secs(5), attachment.output.next())
            .await.map_err(io::Error::other)?.ok_or(io::ErrorKind::UnexpectedEof)?;
        drop(attachment);
        tokio::task::spawn_blocking(move || plain(&bytes, size)).await.map_err(io::Error::other)?
    }

    fn staged_path(&self, id: &str) -> PathBuf { self.data_dir.join("terminals").join(format!("{id}.staged")) }

    fn label_path(&self, id: &str) -> PathBuf { self.data_dir.join("terminals").join(format!("{id}.label")) }

    fn save_staged(&self, id: &str, staged: &Staged) -> io::Result<()> {
        let path = self.staged_path(id);
        let temporary = path.with_extension("staged.tmp");
        fs::write(&temporary, serde_json::to_vec(staged)?)?;
        fs::rename(temporary, path)
    }

    fn describe(&self, record: Record) -> io::Result<(Terminal, String, Title)> {
        let staged: Option<Staged> = match fs::read(self.staged_path(&record.id)) {
            Ok(bytes) => Some(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let (mut terminal, shell, title) = describe(record);
        terminal.on_offer = staged.is_none() && !self.label_path(&terminal.id).exists();
        if let Some(staged) = staged {
            terminal.pending = staged.command;
            terminal.chat_id = Some(staged.chat_id);
        }
        Ok((terminal, shell, title))
    }

    pub fn close(&self, id: &str) {
        let Some(entry) = self.get(id) else { return self.dismiss(id) };
        let mut terminal = entry.terminal.lock().unwrap();
        if terminal.state != State::Closing {
            terminal.state = State::Closing;
            let _ = self.changed.send(terminal.owner.clone());
        }
        let _ = entry.control.send(Message::Hangup);
    }

    pub fn ended(&self, id: &str) -> Option<(Terminal, Size)> {
        let terminals = self.terminals.lock().unwrap();
        terminals.iter().find_map(|(other, slot)| match slot {
            Slot::Ended(terminal, size) if other == id => Some((terminal.clone(), *size)),
            _ => None,
        })
    }

    pub fn dismiss(&self, id: &str) {
        let Some((terminal, _)) = self.ended(id) else { return };
        self.terminals.lock().unwrap().retain(|(other, _)| other != id);
        let _ = fs::remove_file(holder::record_path(&self.data_dir, id));
        let _ = ipc::remove(&holder::socket_path(&self.data_dir, id));
        let _ = fs::remove_file(holder::scrollback_path(&self.data_dir, id));
        let _ = fs::remove_file(self.staged_path(id));
        let _ = fs::remove_file(self.label_path(id));
        let _ = self.changed.send(terminal.owner);
    }

    pub fn lead(&self, id: &str, device: &str) {
        let Some(entry) = self.get(id) else { return };
        let mut lead = entry.lead.lock().unwrap();
        if lead.device.as_deref() != Some(device) {
            lead.device = Some(device.to_owned());
            if let Some(&size) = lead.sizes.get(device) {
                entry.apply(size);
            }
        }
    }

    pub fn scrollback(&self, lines: usize) {
        for (_, slot) in self.terminals.lock().unwrap().iter() {
            if let Slot::Live(entry) = slot {
                let _ = entry.control.send(Message::Scrollback(lines));
            }
        }
    }

    pub fn resize(&self, id: &str, device: &str, size: Size) {
        let Some(entry) = self.get(id) else { return };
        let mut lead = entry.lead.lock().unwrap();
        lead.sizes.insert(device.to_owned(), size);
        if lead.device.as_deref().is_none_or(|leader| leader == device) {
            entry.apply(size);
        }
    }

    pub fn live(&self, id: &str) -> bool {
        self.get(id).is_some()
    }

    fn get(&self, id: &str) -> Option<Arc<Entry>> {
        let terminals = self.terminals.lock().unwrap();
        terminals.iter().find_map(|(other, slot)| match slot {
            Slot::Live(entry) if other == id => Some(Arc::clone(entry)),
            _ => None,
        })
    }
}

impl Entry {
    fn retitle(&self, title: Title) -> Option<String> {
        let mut terminal = self.terminal.lock().unwrap();
        let mut current = self.title.lock().unwrap();
        *current = title;
        let label = self.fixed.clone().unwrap_or_else(|| label(&self.shell, &current));
        (label != terminal.label).then(|| {
            terminal.label.clone_from(&label);
            label
        })
    }

    /// Whether `running` changed the Terminal.
    fn running(&self, running: Vec<String>) -> bool {
        let mut terminal = self.terminal.lock().unwrap();
        if terminal.running == running {
            return false;
        }
        terminal.running = running;
        true
    }

    fn apply(&self, size: Size) {
        if size.cols > 0 && size.rows > 0 && *self.size.borrow() != size {
            let _ = self.control.send(Message::Resize(size));
            self.size.send_replace(size);
        }
    }
}

fn describe(record: Record) -> (Terminal, String, Title) {
    let shell = Path::new(&record.command[0]).file_name().unwrap_or_default();
    let shell = shell.to_string_lossy().into_owned();
    let title = Title {
        title: None,
        cwd: record.cwd,
        running: Vec::new(),
    };
    let terminal = Terminal {
        id: record.id,
        owner: record.owner,
        label: label(&shell, &title),
        state: if record.closing { State::Closing } else { State::Live },
        running: Vec::new(),
        pending: None,
        on_offer: true,
        chat_id: None,
    };
    (terminal, shell, title)
}

fn plain(bytes: &[u8], size: Size) -> io::Result<String> {
    use libghostty_vt::{Terminal, fmt::Formatter, mode::Mode, screen::Screen};

    fn format(terminal: &Terminal) -> Result<Vec<u8>, libghostty_vt::Error> {
        Ok(Formatter::new(terminal)?.set_unwrap(true)?.format_alloc(None)?.to_vec())
    }

    let extract = || -> Result<String, libghostty_vt::Error> {
        let mut terminal = Terminal::new(size.cols, size.rows)?;
        terminal.set_scrollback_max_bytes(Some(usize::MAX))?.set_scrollback_max_lines(None)?;
        terminal.vt_write(bytes);
        let active = format(&terminal)?;
        let mut text = Vec::new();
        if terminal.active_screen()? == Screen::Alternate {
            terminal.vt_write(if terminal.mode(Mode::ALT_SCREEN_SAVE)? { b"\x1b[?1049l" } else { b"\x1b[?47l" });
            text = format(&terminal)?;
            text.push(b'\n');
        }
        text.extend_from_slice(&active);
        Ok(String::from_utf8_lossy(&text).trim_end().to_owned())
    };
    extract().map_err(io::Error::other)
}

fn label(shell: &str, title: &Title) -> String {
    if let Some(title) = &title.title {
        return title.clone();
    }
    #[cfg(windows)]
    let shell = title.running.last().map_or(shell, String::as_str);
    format!("{shell} — {}", crate::config::abbreviate(&title.cwd).display())
}

fn read_record(path: &Path) -> io::Result<Record> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

async fn connect(data_dir: &Path, id: &str) -> io::Result<(Frames, OwnedWriteHalf, Option<Title>)> {
    let socket = ipc::connect(&holder::socket_path(data_dir, id)).await?;
    let (reader, writer) = socket.into_split();
    let codec = LengthDelimitedCodec::builder().max_frame_length(protocol::MAX_FRAME).new_codec();
    let mut frames = FramedRead::new(reader, codec);
    let hello = match frames.next().await {
        Some(frame) => protocol::decode(&frame?)?,
        None => None,
    };
    match hello {
        Some(Message::Hello(hello)) if (protocol::OLDEST..=protocol::VERSION).contains(&hello.protocol) => {
            holder::SPOKEN.insert(holder::socket_path(data_dir, id), hello.protocol);
            let initial = if hello.protocol >= 6 {
                loop {
                    let frame = frames.next().await.ok_or(io::ErrorKind::UnexpectedEof)??;
                    if let Some(Message::TitleChanged(title)) = protocol::decode(&frame)? {
                        break Some(title);
                    }
                }
            } else { None };
            Ok((frames, writer, initial))
        },
        Some(Message::Hello(hello)) => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "holder {id} speaks protocol {}, outside {}..={}; leaving it running",
                hello.protocol,
                protocol::OLDEST,
                protocol::VERSION
            ),
        )),
        _ => Err(io::Error::other(format!("holder {id} did not say hello"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readable_output_unwraps_text_and_preserves_primary_and_alternate_screens() {
        let size = Size { cols: 8, rows: 3 };
        let text = plain("\x1b[31mfirst\r\nwide 界 text\x1b[0m".as_bytes(), size).unwrap();
        assert_eq!(text, "first\nwide 界 text");
        let text = plain(b"primary\x1b[?1049h\x1b[2J\x1b[Halternate", size).unwrap();
        assert!(text.contains("primary"), "{text}");
        assert!(text.contains("alternate"), "{text}");
        assert!(!text.contains('\u{001b}'));
    }
}
