use std::{
    cell::Cell,
    collections::{BTreeMap, HashMap},
    error::Error,
    fs,
    io::{self, Read, Write},
    net::Shutdown,
    os::unix::net::{UnixListener, UnixStream},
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
use nix::{
    sys::{
        prctl,
        signal::{Signal, kill},
        wait::{Id, WaitPidFlag, waitid, waitpid},
    },
    unistd::{ForkResult, Pid, fork, setsid},
};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::{Deserialize, Serialize};

use crate::protocol::{self, Hello, Message, Size, Title};

const MAX_CONTINUATION: usize = 1 << 20;
const FOREGROUND_POLL: Duration = Duration::from_millis(100);
const SAVE_INTERVAL: Duration = Duration::from_secs(2);
const CLOSING: Duration = Duration::from_secs(5);
const QUEUED_EVENTS: usize = 16;
const QUEUED_BYTES: usize = 4 << 20;
pub const PRINTED_EVERY: Duration = Duration::from_secs(30);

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

/// The protocol each holder this server reached said it speaks, kept while its socket exists.
pub struct Spoken(Mutex<BTreeMap<PathBuf, u16>>);

impl Spoken {
    pub const fn new() -> Self {
        Self(Mutex::new(BTreeMap::new()))
    }

    pub fn insert(&self, socket: PathBuf, protocol: u16) {
        self.0.lock().unwrap().insert(socket, protocol);
    }

    pub fn oldest(&self) -> Option<u16> {
        let mut spoken = self.0.lock().unwrap();
        spoken.retain(|socket, _| socket.exists());
        spoken.values().min().copied()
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
    if !pid.bytes().all(|byte| byte.is_ascii_digit()) { return false }
    fs::read_to_string(format!("/proc/{pid}/stat")).ok().is_some_and(|stat| {
        stat.rsplit_once(") ").is_some_and(|(_, fields)| {
            !fields.starts_with('Z') && fields.split_whitespace().nth(19) == Some(started)
        })
    })
}

/// Makes processes orphaned beneath this holder its children rather than init's, so closing still reaches them.
pub fn adopt_orphans() {
    let _ = prctl::set_child_subreaper(true);
}

/// Reaps adopted orphans that have exited, leaving `child` to its own waiter.
pub fn reap(child: Option<Pid>) {
    while let Ok(status) = waitid(Id::All, WaitPidFlag::WEXITED | WaitPidFlag::WNOHANG | WaitPidFlag::WNOWAIT) {
        let Some(pid) = status.pid().filter(|pid| Some(*pid) != child) else { break };
        let _ = waitpid(pid, Some(WaitPidFlag::WNOHANG));
    }
}

/// Sends `signal` to every live process descended from this one, returning whether any remain.
pub fn signal_descendants(signal: Option<Signal>) -> bool {
    let mut children: HashMap<i32, Vec<i32>> = HashMap::new();
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse().ok()) else { continue };
        let Ok(stat) = fs::read_to_string(entry.path().join("stat")) else { continue };
        let Some((_, fields)) = stat.rsplit_once(") ") else { continue };
        let mut fields = fields.split(' ');
        if let (Some(state), Some(Ok(parent))) = (fields.next(), fields.next().map(str::parse)) && state != "Z" {
            children.entry(parent).or_default().push(pid);
        }
    }
    let mut parents = vec![std::process::id() as i32];
    let mut found = false;
    while let Some(parent) = parents.pop() {
        for &pid in children.get(&parent).into_iter().flatten() {
            let _ = kill(Pid::from_raw(pid), signal);
            parents.push(pid);
            found = true;
        }
    }
    found
}

fn running(shell: Option<u32>) -> Vec<String> {
    let Some(shell) = shell else { return Vec::new() };
    let children = fs::read_to_string(format!("/proc/{shell}/task/{shell}/children")).unwrap_or_default();
    children.split_whitespace().filter_map(|child| {
        let command = String::from_utf8_lossy(&fs::read(format!("/proc/{child}/cmdline")).ok()?).replace('\0', " ");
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
        let _ = fs::remove_file(&self.socket);
        let _ = fs::remove_file(&self.record);
        let _ = fs::remove_file(&self.scrollback);
    }
}

pub fn hold(args: HoldArgs) -> Result<(), Box<dyn Error>> {
    fs::create_dir_all(args.data_dir.join("terminals"))?;
    let address = crate::unix::path(&socket_path(&args.data_dir, &args.id))?;
    let listener = UnixListener::bind(&address)?;
    let files = Files {
        socket: socket_path(&args.data_dir, &args.id),
        record: record_path(&args.data_dir, &args.id),
        scrollback: scrollback_path(&args.data_dir, &args.id),
    };
    let mut record = Record {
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
    // SAFETY: no other threads exist yet.
    if let ForkResult::Parent { .. } = unsafe { fork() }? {
        // The detached child owns `files` now, so skip their Drop.
        std::process::exit(0);
    }
    setsid()?;
    run(listener, &files, &mut record, args.scrollback)
}

enum Event {
    Output(Vec<u8>),
    Exited,
    Connected(UnixStream),
    Received(u64, Message),
    Closed(u64),
    Tick,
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

fn run(
    listener: UnixListener,
    files: &Files,
    record: &mut Record,
    scrollback: usize,
) -> Result<(), Box<dyn Error>> {
    let pty = native_pty_system().openpty(pty_size(record.size))?;
    let mut command = CommandBuilder::new(&record.command[0]);
    command.args(&record.command[1..]);
    command.cwd(&record.cwd);
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    adopt_orphans();
    let mut child = pty.slave.spawn_command(command)?;
    let pid = child.process_id();
    drop(pty.slave);

    // A bounded queue stops the reader, so the PTY holds back output the terminal cannot take in yet.
    let (events, received) = mpsc::sync_channel(QUEUED_EVENTS);
    let mut reader = pty.master.try_clone_reader()?;
    let tx = events.clone();
    thread::spawn(move || {
        let mut buf = vec![0; 1 << 16];
        while let Ok(n @ 1..) = reader.read(&mut buf) {
            if tx.send(Event::Output(buf[..n].to_vec())).is_err() {
                break;
            }
        }
    });
    let tx = events.clone();
    thread::spawn(move || {
        let _ = child.wait();
        let _ = tx.send(Event::Exited);
    });
    let tx = events.clone();
    thread::spawn(move || {
        while tx.send(Event::Tick).is_ok() {
            thread::sleep(FOREGROUND_POLL);
        }
    });
    let tx = events.clone();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            if tx.send(Event::Connected(stream)).is_err() {
                break;
            }
        }
    });
    let (input, pending) = mpsc::channel::<Vec<u8>>();
    let mut writer = pty.master.take_writer()?;
    thread::spawn(move || {
        for bytes in pending {
            if writer.write_all(&bytes).is_err() {
                break;
            }
        }
    });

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
    let mut deadline = None;
    let mut exited = false;
    let mut printed: Option<Instant> = None;
    for event in received {
        match event {
            Event::Output(bytes) => {
                terminal.vt_write(&bytes);
                changed = true;
                if titled.replace(false) {
                    let title = std::str::from_utf8(terminal.title().unwrap_or_default()).unwrap_or_default();
                    titles.set(title, pty.master.process_group_leader());
                }
                let frame = protocol::encode(&Message::Output(bytes));
                conns.retain(|_, conn| !conn.attached || conn.send(frame.clone()));
                if printed.is_none_or(|at| at.elapsed() >= PRINTED_EVERY) {
                    printed = Some(Instant::now());
                    let frame = protocol::encode(&Message::Printed);
                    conns.retain(|_, conn| conn.attached || conn.send(frame.clone()));
                }
            }
            Event::Exited if deadline.is_none() || !signal_descendants(None) => break,
            Event::Exited => exited = true,
            Event::Connected(stream) => {
                next_id += 1;
                if let Ok(conn) = connect(next_id, stream, events.clone()) {
                    conn.send(protocol::encode(&Message::TitleChanged(reported.clone())));
                    conns.insert(next_id, conn);
                }
            }
            Event::Received(id, Message::Attach) => match snapshot(&mut terminal) {
                Ok(bytes) => {
                    if let Some(conn) = conns.get_mut(&id) {
                        // However long the scrollback, output queued behind it keeps its whole share.
                        conn.limit = QUEUED_BYTES + bytes.len();
                        conn.send(protocol::encode(&Message::Snapshot(bytes)));
                        conn.attached = true;
                    }
                }
                Err(_) => {
                    conns.remove(&id);
                }
            },
            Event::Received(_, Message::Input(bytes)) => {
                let _ = input.send(bytes);
            }
            Event::Received(_, Message::Resize(size)) => {
                if resize(&mut terminal, &*pty.master, size).is_ok() {
                    record.size = size;
                    changed = true;
                    let _ = files.write_record(record);
                }
            }
            Event::Received(_, Message::Scrollback(lines)) => {
                terminal.set_scrollback_max_lines(Some(lines))?;
                changed = true;
            }
            Event::Received(_, Message::Hangup) => {
                signal_descendants(Some(Signal::SIGHUP));
                if deadline.is_none() {
                    deadline = Some(Instant::now() + CLOSING);
                    record.closing = true;
                    let _ = files.write_record(record);
                }
            }
            Event::Received(..) => {}
            Event::Closed(id) => {
                conns.remove(&id);
            }
            Event::Tick => {
                reap(pid.map(|pid| Pid::from_raw(pid as i32)));
                if deadline.is_none() && (!files.record.exists() || !test_owner_alive()) {
                    signal_descendants(Some(Signal::SIGHUP));
                    deadline = Some(Instant::now() + CLOSING);
                }
                if let Some(deadline) = deadline
                    && !signal_descendants((Instant::now() >= deadline).then_some(Signal::SIGKILL))
                    && exited
                {
                    break;
                }
                if changed && saved.elapsed() >= SAVE_INTERVAL {
                    changed = false;
                    saved = Instant::now();
                    if let Ok(bytes) = snapshot(&mut terminal) {
                        let _ = files.write_scrollback(&bytes);
                    }
                }
                if let Some(leader) = pty.master.process_group_leader() {
                    titles.foreground(leader);
                }
                titles.current.running = running(pid);
            }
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
    fn foreground(&mut self, leader: i32) {
        if self.foreground == Some(leader) {
            return;
        }
        self.foreground = Some(leader);
        if self.setter != self.root || self.root == Some(leader) {
            self.current.title = None;
        }
        if let Some(cwd) = self.root.and_then(|root| fs::read_link(format!("/proc/{root}/cwd")).ok()) {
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

fn resize(terminal: &mut Terminal, pty: &dyn MasterPty, size: Size) -> Result<(), Box<dyn Error>> {
    terminal.resize(size.cols, size.rows, 0, 0)?;
    pty.resize(pty_size(size))?;
    Ok(())
}

fn connect(id: u64, stream: UnixStream, events: SyncSender<Event>) -> io::Result<Conn> {
    let mut reader = stream.try_clone()?;
    let mut writer = stream;
    let (frames, pending) = mpsc::channel::<Vec<u8>>();
    let queued = Arc::new(AtomicUsize::new(0));
    let written = Arc::clone(&queued);
    thread::spawn(move || {
        for frame in pending {
            if writer.write_all(&frame).is_err() {
                break;
            }
            written.fetch_sub(frame.len(), Ordering::Relaxed);
        }
        let _ = writer.shutdown(Shutdown::Both);
    });
    thread::spawn(move || {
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
