use std::{
    cell::Cell,
    collections::{BTreeMap, HashMap},
    error::Error,
    fs,
    io::{self, Read, Write},
    net::Shutdown,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Sender, SyncSender},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use libghostty_vt::{
    Terminal,
    fmt::{Extras, Format, Formatter},
    mode::Mode,
    screen::Screen,
    snapshot::Decoder,
};
use portable_pty::{Child, MasterPty, PtySize, native_pty_system};
#[cfg(unix)]
use portable_pty::CommandBuilder;
use serde::{Deserialize, Serialize};

use crate::{ipc::{self, BlockingListener, BlockingStream}, processes::{self, DescendantKind, DescendantShutdown}, protocol::{self, Hello, Message, Size, Title}};

const MAX_CONTINUATION: usize = 1 << 20;
const FOREGROUND_POLL: Duration = Duration::from_millis(150);
const SAVE_INTERVAL: Duration = Duration::from_secs(2);
const CLOSING: Duration = Duration::from_secs(5);
const QUEUED_EVENTS: usize = 16;
const QUEUED_BYTES: usize = 4 << 20;
const HELPER_STACK: usize = 256 << 10;
pub const PRINTED_EVERY: Duration = Duration::from_secs(30);

fn spawn_helper<F: FnOnce() + Send + 'static>(f: F) {
    let _ = thread::Builder::new().stack_size(HELPER_STACK).spawn(f);
}

#[derive(clap::Args)]
pub struct HoldArgs {
    #[arg(long, value_name = "DIR")]
    pub data_dir: PathBuf,
    #[arg(long)]
    pub id: String,
    #[arg(long, value_name = "DIR")]
    pub cwd: Option<PathBuf>,
    #[arg(long)]
    pub project: Option<String>,
    #[arg(long, value_name = "LINES")]
    pub scrollback: usize,
    #[arg(last = true, required = true)]
    pub command: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Owner {
    Project(String),
    Assistant(String),
    #[default]
    Drawer,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    #[serde(default)]
    pub owner: Owner,
    #[serde(default)]
    pub created: u128,
    pub cwd: PathBuf,
    pub command: Vec<String>,
    pub size: Size,
    pub protocol: u16,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closing: bool,
}

pub static SPOKEN: Spoken = Spoken::new();

/// The protocol each holder this server reached said it speaks, kept while it can still be reached.
pub struct Spoken(Mutex<BTreeMap<PathBuf, u16>>);

impl Spoken {
    pub const fn new() -> Self {
        Self(Mutex::new(BTreeMap::new()))
    }

    pub fn insert(&self, socket: PathBuf, protocol: u16) {
        self.0.lock().unwrap().insert(socket, protocol);
    }

    pub async fn oldest(&self) -> Option<u16> {
        let spoken = self.0.lock().unwrap().clone();
        let mut oldest = None;
        for (socket, protocol) in spoken {
            if ipc::alive(&socket).await {
                oldest = Some(oldest.map_or(protocol, |current: u16| current.min(protocol)));
            } else {
                self.0.lock().unwrap().remove(&socket);
            }
        }
        oldest
    }
}

pub fn socket_path(data_dir: &Path, id: &str) -> PathBuf {
    data_dir.join("terminals").join(format!("{id}.sock"))
}

pub fn record_path(data_dir: &Path, id: &str) -> PathBuf {
    data_dir.join("terminals").join(format!("{id}.json"))
}

pub fn scrollback_path(data_dir: &Path, id: &str) -> PathBuf {
    data_dir.join("terminals").join(format!("{id}.scrollback"))
}

pub fn test_owner_alive() -> bool {
    let Ok(owner) = std::env::var("STAMPEDE_TEST_OWNER") else { return true };
    let Some((pid, started)) = owner.split_once(':') else { return false };
    pid.parse().ok().and_then(crate::processes::started).is_some_and(|actual| actual == started)
}

#[cfg(unix)]
fn running(shell: Option<u32>) -> Vec<String> {
    let Some(shell) = shell else { return Vec::new() };
    crate::processes::children(shell).into_iter().filter_map(|child| {
        let command = crate::processes::command(child)?;
        let command: String = command.trim().chars().take(200).collect();
        (!command.is_empty()).then_some(command)
    }).collect()
}

struct Files {
    socket: PathBuf,
    record: PathBuf,
    scrollback: PathBuf,
}

impl Files {
    fn write_record(&self, record: &Record) -> io::Result<()> {
        let tmp = self.record.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec(record)?)?;
        fs::rename(tmp, &self.record)
    }

    fn write_scrollback(&self, snapshot: &[u8]) -> io::Result<()> {
        let tmp = self.scrollback.with_extension("scrollback.tmp");
        fs::write(&tmp, snapshot)?;
        fs::rename(tmp, &self.scrollback)
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = ipc::remove(&self.socket);
        let _ = fs::remove_file(&self.record);
        let _ = fs::remove_file(&self.scrollback);
    }
}

pub fn hold(args: HoldArgs) -> Result<(), Box<dyn Error>> {
    #[cfg(unix)]
    let prepare = prepare;
    #[cfg(windows)]
    let prepare = |args| {
        let (listener, files, record, scrollback) = prepare(args)?;
        let pty = open_pty(&record)?;
        Ok::<_, Box<dyn Error>>((listener, files, record, scrollback, pty))
    };
    processes::detach(processes::Detach::Background, args, prepare, |prepared| {
        #[cfg(unix)]
        let (listener, files, mut record, scrollback) = prepared;
        #[cfg(unix)]
        let pty = open_pty(&record)?;
        #[cfg(windows)]
        let (listener, files, mut record, scrollback, pty) = prepared;
        run(listener, &files, &mut record, scrollback, pty)?;
        Ok(0)
    }).map(drop)
}

fn prepare(args: HoldArgs) -> Result<(BlockingListener, Files, Record, usize), Box<dyn Error>> {
    fs::create_dir_all(args.data_dir.join("terminals"))?;
    let listener = BlockingListener::bind(&socket_path(&args.data_dir, &args.id))?;
    let files = Files {
        socket: socket_path(&args.data_dir, &args.id),
        record: record_path(&args.data_dir, &args.id),
        scrollback: scrollback_path(&args.data_dir, &args.id),
    };
    let record = Record {
        cwd: match args.cwd {
            Some(cwd) => cwd,
            None => std::env::current_dir()?,
        },
        id: args.id,
        owner: args.project.map_or(Owner::Drawer, Owner::Project),
        created: SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(),
        command: args.command,
        size: Size { cols: 80, rows: 24 },
        protocol: protocol::VERSION,
        closing: false,
    };
    files.write_record(&record)?;
    Ok((listener, files, record, args.scrollback))
}

enum Event {
    Output(Vec<u8>),
    Exited,
    Connected(BlockingStream),
    Received(u64, Message),
    Closed(u64),
}

struct Conn {
    frames: Sender<Vec<u8>>,
    queued: Arc<AtomicUsize>,
    limit: usize,
    attached: bool,
}

impl Conn {
    /// A connection too far behind is dropped rather than queued for without end.
    fn send(&self, frame: Vec<u8>) -> bool {
        self.queued.fetch_add(frame.len(), Ordering::Relaxed) < self.limit && self.frames.send(frame).is_ok()
    }
}

struct Pty {
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    #[cfg(windows)]
    job: processes::Job,
}

#[cfg(windows)]
fn load_bundled_conpty() -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    let exe = std::env::current_exe()?;
    let directory = exe.parent().ok_or_else(|| io::Error::other("program has no directory"))?;
    let missing: Vec<_> = ["conpty.dll", "OpenConsole.exe"].into_iter()
        .filter(|name| !directory.join(name).is_file()).collect();
    if !missing.is_empty() {
        return Err(io::Error::other(format!("missing bundled ConPTY files beside the program: {}", missing.join(", "))));
    }
    let path: Vec<u16> = directory.join("conpty.dll").as_os_str().encode_wide().chain([0]).collect();
    // Keep the absolute-path module loaded so portable-pty's name-only load cannot fall back.
    let library = unsafe { LoadLibraryW(path.as_ptr()) };
    if library.is_null() {
        return Err(io::Error::other(format!("cannot load bundled conpty.dll: {}", io::Error::last_os_error())));
    }
    for name in [c"CreatePseudoConsole", c"ResizePseudoConsole", c"ClosePseudoConsole"] {
        if unsafe { GetProcAddress(library, name.as_ptr().cast()) }.is_none() {
            return Err(io::Error::other(format!("bundled conpty.dll lacks {}", name.to_string_lossy())));
        }
    }
    Ok(())
}

fn open_pty(record: &Record) -> Result<Pty, Box<dyn Error>> {
    #[cfg(windows)]
    load_bundled_conpty()?;
    let pty = native_pty_system().openpty(pty_size(record.size))?;
    #[cfg(unix)]
    let mut command = {
        let mut command = CommandBuilder::new(&record.command[0]);
        command.args(&record.command[1..]);
        command
    };
    #[cfg(windows)]
    let (job, mut command) = processes::Job::terminal(&record.command)?;
    let cwd = record.cwd.as_path();
    #[cfg(windows)]
    let cwd = cwd.to_str().and_then(|path| path.strip_prefix(r"\\?\"))
        .filter(|path| path.as_bytes().get(1) == Some(&b':')).map(Path::new).unwrap_or(cwd);
    command.cwd(cwd);
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    processes::adopt_orphans();
    let child = pty.slave.spawn_command(command)?;
    drop(pty.slave);
    Ok(Pty {
        master: pty.master, child,
        #[cfg(windows)]
        job,
    })
}

fn run(
    listener: BlockingListener,
    files: &Files,
    record: &mut Record,
    scrollback: usize,
    Pty {
        master, mut child,
        #[cfg(windows)]
        job,
    }: Pty,
) -> Result<(), Box<dyn Error>> {
    let pid = child.process_id();

    // A bounded queue stops the reader, so the PTY holds back output the terminal cannot take in yet.
    let (events, received) = mpsc::sync_channel(QUEUED_EVENTS);
    let mut reader = master.try_clone_reader()?;
    let tx = events.clone();
    spawn_helper(move || {
        let mut buf = vec![0; 1 << 16];
        while let Ok(n @ 1..) = reader.read(&mut buf) {
            if tx.send(Event::Output(buf[..n].to_vec())).is_err() {
                break;
            }
        }
    });
    let tx = events.clone();
    spawn_helper(move || {
        let _ = child.wait();
        let _ = tx.send(Event::Exited);
    });
    let tx = events.clone();
    spawn_helper(move || {
        for stream in listener.incoming().flatten() {
            if tx.send(Event::Connected(stream)).is_err() {
                break;
            }
        }
    });
    let (input, pending) = mpsc::channel::<Vec<u8>>();
    let mut writer = master.take_writer()?;
    spawn_helper(move || {
        for bytes in pending {
            if writer.write_all(&bytes).is_err() {
                break;
            }
        }
    });

    // ConPTY may wait for a cursor report during resize; keep consuming output.
    #[cfg(windows)]
    let (resizes, sizes) = mpsc::channel::<Option<Size>>();
    #[cfg(windows)]
    spawn_helper(move || {
        for size in sizes {
            let Some(size) = size else { break };
            let _ = master.resize(pty_size(size));
        }
    });
    #[cfg(windows)]
    let mut queries = CursorQueries::default();
    let titled = Cell::new(false);
    let mut terminal = Terminal::new(record.size.cols, record.size.rows)?;
    terminal
        // The default byte cap (10 KB) would prune long before the line cap.
        .set_scrollback_max_bytes(Some(usize::MAX))?
        .set_scrollback_max_lines(Some(scrollback))?
        .set_continuation_max_bytes(MAX_CONTINUATION)?
        .on_pty_write({
            let input = input.clone();
            move |_, data| {
                let _ = input.send(data.to_vec());
            }
        })?
        .on_title_changed(|_| titled.set(true))?;

    let mut titles = Titles {
        root: pid.map(|pid| pid as i32),
        foreground: None,
        setter: None,
        current: Title {
            title: None,
            cwd: record.cwd.clone(),
            running: Vec::new(),
        },
    };
    let mut reported = titles.current.clone();
    let mut conns: HashMap<u64, Conn> = HashMap::new();
    let mut next_id = 0;
    let mut changed = false;
    let mut saved = Instant::now();
    #[cfg(unix)]
    let mut closing = DescendantShutdown::default();
    #[cfg(windows)]
    let mut closing = DescendantShutdown::with_job(job);
    let mut exited = false;
    let mut printed: Option<Instant> = None;
    let mut trimmed = Instant::now();
    let mut trim_pending = false;
    let mut next_tick = Instant::now() + FOREGROUND_POLL;
    let mut missing = false;
    loop {
        let timeout = next_tick.saturating_duration_since(Instant::now());
        match received.recv_timeout(timeout) {
            Ok(Event::Output(bytes)) => {
                #[cfg(windows)]
                let bytes = queries.write(&mut terminal, bytes);
                #[cfg(unix)]
                terminal.vt_write(&bytes);
                changed = true;
                if titled.replace(false) {
                    let title = std::str::from_utf8(terminal.title().unwrap_or_default()).unwrap_or_default();
                    #[cfg(unix)]
                    let leader = processes::foreground(&*master);
                    #[cfg(windows)]
                    let leader = titles.windows_foreground(pid);
                    #[cfg(unix)]
                    titles.set(title, leader);
                    #[cfg(windows)]
                    if leader != titles.root && leader.is_some() {
                        titles.set(title, leader);
                    }
                }
                #[cfg(windows)]
                if let Some(cwd) = terminal.pwd().ok().and_then(processes::terminal_cwd) {
                    titles.current.cwd = cwd;
                }
                let frame = protocol::encode(&Message::Output(bytes));
                conns.retain(|_, conn| !conn.attached || conn.send(frame.clone()));
                if printed.is_none_or(|at| at.elapsed() >= PRINTED_EVERY) {
                    printed = Some(Instant::now());
                    let frame = protocol::encode(&Message::Printed);
                    conns.retain(|_, conn| conn.attached || conn.send(frame.clone()));
                }
            }
            Ok(Event::Exited) if !closing.closing() || !closing.alive() => break,
            Ok(Event::Exited) => exited = true,
            Ok(Event::Connected(stream)) => {
                next_id += 1;
                if let Ok(conn) = connect(next_id, stream, events.clone()) {
                    conn.send(protocol::encode(&Message::TitleChanged(reported.clone())));
                    conns.insert(next_id, conn);
                }
            }
            Ok(Event::Received(id, Message::Attach)) => match snapshot(&mut terminal) {
                Ok(bytes) => {
                    let len = bytes.len();
                    if let Some(conn) = conns.get_mut(&id) {
                        // However long the scrollback, output queued behind it keeps its whole share.
                        conn.limit = QUEUED_BYTES + len;
                        conn.send(protocol::encode(&Message::Snapshot(bytes)));
                        conn.attached = true;
                    }
                    if len >= 64 << 10 {
                        trim_pending = true;
                    }
                }
                Err(_) => {
                    conns.remove(&id);
                }
            },
            Ok(Event::Received(_, Message::Input(bytes))) => {
                let _ = input.send(bytes);
            }
            Ok(Event::Received(_, Message::Resize(size))) => {
                #[cfg(unix)]
                let resized = resize(&mut terminal, &*master, size).is_ok();
                #[cfg(windows)]
                let resized = terminal.resize(size.cols, size.rows, 0, 0).is_ok() && resizes.send(Some(size)).is_ok();
                if resized {
                    record.size = size;
                    changed = true;
                    let _ = files.write_record(record);
                }
            }
            Ok(Event::Received(_, Message::Scrollback(lines))) => {
                terminal.set_scrollback_max_lines(Some(lines))?;
                changed = true;
            }
            Ok(Event::Received(_, Message::Hangup)) => {
                let started = closing.closing();
                closing.begin(DescendantKind::Terminal, CLOSING);
                if !started {
                    #[cfg(windows)]
                    let _ = resizes.send(None);
                    record.closing = true;
                    let _ = files.write_record(record);
                }
            }
            Ok(Event::Received(..)) => {}
            Ok(Event::Closed(id)) => {
                conns.remove(&id);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if Instant::now() >= next_tick {
            next_tick = Instant::now() + FOREGROUND_POLL;
            processes::reap(pid);
            #[cfg(windows)]
            if !test_owner_alive() { break; }
            // Windows can briefly report a record missing while a rename replaces it.
            let was_missing = std::mem::replace(&mut missing, !files.record.exists());
            if !closing.closing() && (was_missing && missing || !test_owner_alive()) {
                closing.begin(DescendantKind::Terminal, CLOSING);
                #[cfg(windows)]
                let _ = resizes.send(None);
            }
            if closing.closing() && !closing.remaining() && exited {
                break;
            }
            if changed && saved.elapsed() >= SAVE_INTERVAL {
                changed = false;
                saved = Instant::now();
                if let Ok(bytes) = snapshot(&mut terminal) {
                    let _ = files.write_scrollback(&bytes);
                }
                trim_pending = true;
            }
            if trim_pending && trimmed.elapsed() >= Duration::from_secs(30) {
                trim_pending = false;
                trimmed = Instant::now();
                crate::memory::trim();
            }
            #[cfg(unix)]
            if let Some(leader) = processes::foreground(&*master) {
                titles.foreground(leader);
            }
            #[cfg(unix)]
            { titles.current.running = running(pid); }
            #[cfg(windows)]
            titles.windows_foreground(pid);
        }
        if titles.current != reported {
            reported = titles.current.clone();
            let frame = protocol::encode(&Message::TitleChanged(reported.clone()));
            conns.retain(|_, conn| conn.send(frame.clone()));
        }
    }
    Ok(())
}

/// A title holds while the process group that set it keeps the foreground. One the root shell set
/// itself also holds through the job it starts next, as a zsh preexec title does, until the root
/// shell takes the foreground back.
struct Titles {
    root: Option<i32>,
    foreground: Option<i32>,
    setter: Option<i32>,
    current: Title,
}

impl Titles {
    #[cfg(windows)]
    fn windows_foreground(&mut self, launcher: Option<u32>) -> Option<i32> {
        let (root, foreground, running) = launcher.map(processes::terminal_status).unwrap_or_default();
        self.root = root;
        if let Some(foreground) = foreground {
            self.foreground(foreground);
        }
        self.current.running = running;
        foreground
    }

    fn foreground(&mut self, leader: i32) {
        if self.foreground == Some(leader) {
            return;
        }
        self.foreground = Some(leader);
        if self.setter != self.root || self.root == Some(leader) {
            self.current.title = None;
        }
        if let Some(cwd) = self.root.and_then(|root| crate::processes::cwd(root as u32)) {
            self.current.cwd = cwd;
        }
    }

    fn set(&mut self, title: &str, leader: Option<i32>) {
        if let Some(leader) = leader {
            self.foreground(leader);
        }
        self.setter = self.foreground;
        self.current.title = (!title.is_empty()).then(|| title.to_owned());
    }
}

fn pty_size(size: Size) -> PtySize {
    PtySize {
        cols: size.cols,
        rows: size.rows,
        pixel_width: 0,
        pixel_height: 0,
    }
}

#[cfg(unix)]
fn resize(terminal: &mut Terminal, pty: &dyn MasterPty, size: Size) -> Result<(), Box<dyn Error>> {
    terminal.resize(size.cols, size.rows, 0, 0)?;
    pty.resize(pty_size(size))?;
    Ok(())
}

#[cfg(windows)]
#[derive(Default)]
struct CursorQueries {
    pending: Vec<u8>,
}

#[cfg(windows)]
impl CursorQueries {
    fn write(&mut self, terminal: &mut Terminal, bytes: Vec<u8>) -> Vec<u8> {
        const QUERIES: [&[u8]; 2] = [b"\x1b[6n", b"\x1b[?6n"];
        let mut bytes = if self.pending.is_empty() {
            bytes
        } else {
            self.pending.extend(bytes);
            std::mem::take(&mut self.pending)
        };
        // Keep split queries out of both the forwarded stream and snapshot continuation.
        let trailing = (1..=bytes.len().min(4)).rev().find(|&n| {
            QUERIES.iter().any(|query| n < query.len() && query.starts_with(&bytes[bytes.len() - n..]))
        }).unwrap_or(0);
        if trailing != 0 {
            self.pending = bytes.split_off(bytes.len() - trailing);
        }
        terminal.vt_write(&bytes);
        if !QUERIES.iter().any(|query| bytes.windows(query.len()).any(|window| window == *query)) {
            return bytes;
        }
        let mut out = Vec::with_capacity(bytes.len());
        let mut rest = bytes.as_slice();
        while !rest.is_empty() {
            if let Some(query) = QUERIES.iter().find(|query| rest.starts_with(query)) {
                rest = &rest[query.len()..];
            } else {
                out.push(rest[0]);
                rest = &rest[1..];
            }
        }
        out
    }
}

fn connect(id: u64, stream: BlockingStream, events: SyncSender<Event>) -> io::Result<Conn> {
    let mut reader = stream.try_clone()?;
    let mut writer = stream;
    let (frames, pending) = mpsc::channel::<Vec<u8>>();
    let queued = Arc::new(AtomicUsize::new(0));
    let written = Arc::clone(&queued);
    spawn_helper(move || {
        for frame in pending {
            if writer.write_all(&frame).is_err() {
                break;
            }
            written.fetch_sub(frame.len(), Ordering::Relaxed);
        }
        let _ = writer.shutdown(Shutdown::Both);
    });
    spawn_helper(move || {
        while let Ok(Some(message)) = protocol::read(&mut reader) {
            if events.send(Event::Received(id, message)).is_err() {
                return;
            }
        }
        let _ = events.send(Event::Closed(id));
    });
    let hello = Hello {
        protocol: protocol::VERSION,
        holder_version: env!("CARGO_PKG_VERSION").into(),
    };
    let conn = Conn {
        frames,
        queued,
        limit: QUEUED_BYTES,
        attached: false,
    };
    conn.send(protocol::encode(&Message::Hello(hello)));
    Ok(conn)
}

fn snapshot(terminal: &mut Terminal) -> Result<Vec<u8>, libghostty_vt::Error> {
    let mut out = Vec::new();
    if terminal.active_screen()? == Screen::Alternate {
        // The formatter only reaches the active screen, so the primary screen
        // comes from a copy switched back to it.
        let mut encoded = Vec::new();
        terminal.encode_snapshot(&mut encoded)?;
        let mut primary = Decoder::new_buf(&encoded)?.decode()?;
        primary.vt_write(if primary.mode(Mode::ALT_SCREEN_SAVE)? {
            b"\x18\x1b[?1049l"
        } else {
            b"\x18\x1b[?47l"
        });
        out.extend_from_slice(&format(&primary, false)?);
    }
    out.extend_from_slice(&format(terminal, true)?);
    if let Ok(Some(continuation)) = terminal.continuation_alloc(None) {
        out.extend_from_slice(&continuation);
    }
    Ok(out)
}

fn format(terminal: &Terminal, terminal_state: bool) -> Result<Vec<u8>, libghostty_vt::Error> {
    let mut extras = Extras::CURSOR | Extras::STYLE | Extras::HYPERLINK | Extras::PROTECTION
        | Extras::KITTY_KEYBOARD | Extras::CHARSETS;
    if terminal_state {
        extras |= Extras::MODES | Extras::SCROLLING_REGION | Extras::TABSTOPS | Extras::PWD | Extras::KEYBOARD;
    }
    let mut formatter = Formatter::new(terminal)?;
    formatter.set_format(Format::Vt)?.set_unwrap(true)?.set_trim(false)?.set_extras(extras)?;
    Ok(formatter.format_alloc(None)?.to_vec())
}
