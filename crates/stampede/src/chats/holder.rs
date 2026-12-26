use std::{
    collections::HashMap,
    error::Error,
    ffi::OsStr,
    fs,
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, mpsc::{self, Sender}},
    thread,
    time::{Duration, Instant},
};

use futures_util::StreamExt;
use tokio::io::AsyncWriteExt;
use tokio_util::codec::{FramedRead, LengthDelimitedCodec};

use super::{CLOSING, protocol::{self, Hello, Message}, spill::{Span, SpillStore}};
use crate::{ipc::{self, BlockingListener, BlockingStream, OwnedReadHalf, OwnedWriteHalf}, processes::{self, DescendantKind, DescendantShutdown}};

pub type Frames = FramedRead<OwnedReadHalf, LengthDelimitedCodec>;

#[derive(clap::Args)]
pub struct HoldChatArgs {
    #[arg(long, value_name = "DIR")]
    pub data_dir: PathBuf,
    #[arg(long)]
    pub id: String,
    #[arg(long, value_name = "DIR")]
    pub cwd: PathBuf,
    #[arg(last = true, required = true)]
    pub command: Vec<String>,
}

pub static SPOKEN: crate::holder::Spoken = crate::holder::Spoken::new();

pub fn socket_path(data_dir: &Path, id: &str) -> PathBuf {
    data_dir.join("chats").join(format!("{id}.sock"))
}

struct Socket(PathBuf);

impl Drop for Socket {
    fn drop(&mut self) {
        let _ = ipc::remove(&self.0);
    }
}

pub fn hold_chat(args: HoldChatArgs) -> Result<(), Box<dyn Error>> {
    processes::detach(processes::Detach::Background, args, prepare, |(listener, _socket, args)| {
        let _leases = crate::storage::inherited_leases()?;
        run(listener, &args.cwd, &args.command, &args.data_dir.join("chats").join(format!("{}.json", args.id)))?;
        Ok(0)
    }).map(drop)
}

fn prepare(args: HoldChatArgs) -> Result<(BlockingListener, Socket, HoldChatArgs), Box<dyn Error>> {
    fs::create_dir_all(args.data_dir.join("chats"))?;
    let path = socket_path(&args.data_dir, &args.id);
    let listener = BlockingListener::bind(&path)?;
    Ok((listener, Socket(path), args))
}

const TICK: Duration = Duration::from_millis(250);
/// Outlasts a holder's grace: on exit it deletes its socket's path, even one another holder has since bound.
pub const RELEASED: Duration = CLOSING.saturating_add(Duration::from_secs(1));
const HELPER_STACK: usize = 256 << 10;

fn spawn_helper<F: FnOnce() + Send + 'static>(f: F) {
    let _ = thread::Builder::new().stack_size(HELPER_STACK).spawn(f);
}

enum Event {
    Line(Vec<u8>),
    Exited,
    Connected(BlockingStream),
    Received(Message),
    Closed(u64),
}

fn run(listener: BlockingListener, cwd: &Path, command: &[String], record: &Path) -> Result<(), Box<dyn Error>> {
    processes::adopt_orphans();
    let mut agent_command = Command::new(crate::programs::resolve(&command[0], None));
    agent_command.args(&command[1..])
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let (mut child, mut closing) = processes::spawn_agent(&mut agent_command)?;
    let agent = child.id();
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();

    let (events, received) = mpsc::channel();
    let tx = events.clone();
    spawn_helper(move || {
        for line in BufReader::new(stdout).split(b'\n') {
            let Ok(line) = line else { break };
            if tx.send(Event::Line(line)).is_err() {
                return;
            }
        }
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
    let mut input = Some(input);
    spawn_helper(move || {
        for mut line in pending {
            line.push(b'\n');
            if stdin.write_all(&line).is_err() {
                break;
            }
        }
    });

    let mut conns: HashMap<u64, Sender<Vec<u8>>> = HashMap::new();
    let mut next_id = 0;
    let mut buffer = Replay::default();
    let mut retained: Option<Vec<u8>> = None;
    let mut exited = false;
    let mut dirty = false;
    let mut ticks: u32 = 0;
    let mut next_tick = Instant::now() + TICK;
    let mut missing = false;
    loop {
        let timeout = next_tick.saturating_duration_since(Instant::now());
        match received.recv_timeout(timeout) {
            Ok(Event::Line(line)) => {
                let frame = protocol::encode(&Message::Line(line));
                for conn in conns.values() {
                    let _ = conn.send(frame.clone());
                }
                buffer.push(frame);
                dirty = true;
            }
            Ok(Event::Exited) if !closing.closing() || !closing.alive() => break,
            Ok(Event::Exited) => exited = true,
            Ok(Event::Connected(stream)) => {
                next_id += 1;
                if let Ok(conn) = accept(next_id, stream, events.clone(), &buffer) {
                    conns.insert(next_id, conn);
                }
            }
            Ok(Event::Received(Message::Input(line))) => {
                buffer.push(protocol::encode(&Message::Input(line.clone())));
                if let Some(input) = &input { let _ = input.send(line); }
                dirty = true;
            }
            Ok(Event::Received(Message::Retain(line))) => {
                retained = Some(protocol::encode(&Message::Line(line)));
            }
            Ok(Event::Received(Message::TurnEnded)) => {
                buffer.push(protocol::encode(&Message::TurnEnded));
                dirty = true;
            }
            Ok(Event::Received(Message::Forget)) => {
                buffer = Replay::default();
                if let Some(frame) = &retained {
                    buffer.push(frame.clone());
                }
                crate::memory::trim();
                dirty = false;
            }
            Ok(Event::Received(Message::Hangup)) => close(&mut closing, &mut input),
            Ok(Event::Received(_)) => {}
            Ok(Event::Closed(id)) => {
                conns.remove(&id);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if Instant::now() >= next_tick {
            next_tick = Instant::now() + TICK;
            processes::reap(Some(agent));
            // Windows can briefly report a record missing while a rename replaces it.
            let was_missing = std::mem::replace(&mut missing, !record.exists());
            if !closing.closing() && (was_missing && missing || !crate::holder::test_owner_alive()) {
                close(&mut closing, &mut input);
            }
            if closing.closing() && !closing.remaining() && exited {
                break;
            }
            ticks = ticks.wrapping_add(1);
            if dirty && ticks.is_multiple_of(120) {
                crate::memory::trim();
                dirty = false;
            }
        }
    }
    Ok(())
}

#[derive(Clone, Default)]
struct Replay {
    frames: usize,
    store: Arc<SpillStore>,
    chunks: Vec<Span>,
    tail: Vec<u8>,
    failed: bool,
}

impl Replay {
    fn push(&mut self, frame: Vec<u8>) {
        self.frames += 1;
        if self.tail.is_empty() {
            self.tail = frame;
        } else {
            self.tail.extend_from_slice(&frame);
        }
        if !self.failed && self.tail.len() >= 16 << 10 {
            if let Some(span) = self.store.write(&self.tail) {
                self.chunks.push(span);
                self.tail = Vec::new();
            } else {
                self.failed = true;
            }
        }
    }

    fn send(self, writer: &mut impl Write) -> io::Result<()> {
        let hello = Hello {
            protocol: protocol::VERSION,
            holder_version: env!("CARGO_PKG_VERSION").into(),
            buffered: self.frames,
        };
        writer.write_all(&protocol::encode(&Message::Hello(hello)))?;
        for span in self.chunks {
            let bytes = self.store.read_bytes(span).ok_or_else(|| io::Error::other("cannot read Chat replay"))?;
            writer.write_all(&bytes)?;
        }
        writer.write_all(&self.tail)
    }
}

fn close(closing: &mut DescendantShutdown, input: &mut Option<Sender<Vec<u8>>>) {
    closing.begin(DescendantKind::Agent, CLOSING);
    // Windows has no signal to ask a process to exit, so closing its input asks Claude Code instead.
    if cfg!(windows) { input.take(); }
}

fn accept(id: u64, stream: BlockingStream, events: Sender<Event>, buffer: &Replay) -> io::Result<Sender<Vec<u8>>> {
    let mut reader = stream.try_clone()?;
    let mut writer = stream;
    let (frames, pending) = mpsc::channel::<Vec<u8>>();
    // Leaves closing the socket to the reader or to process exit, so the server sees EOF only once this holder's
    // environment and leases no longer pin the Chat's scratch.
    let replay = buffer.clone();
    spawn_helper(move || {
        if replay.send(&mut writer).is_err() {
            let _ = writer.shutdown(std::net::Shutdown::Both);
            return;
        }
        for frame in pending {
            if writer.write_all(&frame).is_err() {
                break;
            }
        }
    });
    spawn_helper(move || {
        while let Ok(Some(message)) = protocol::read(&mut reader) {
            if events.send(Event::Received(message)).is_err() {
                return;
            }
        }
        let _ = events.send(Event::Closed(id));
    });
    Ok(frames)
}

pub async fn spawn<'a>(
    data_dir: &Path,
    id: &str,
    cwd: &Path,
    env: impl IntoIterator<Item = (&'a str, &'a str)>,
    command: impl IntoIterator<Item = impl AsRef<OsStr>>,
) -> io::Result<()> {
    let status = tokio::process::Command::new(crate::processes::executable()?)
        .arg("hold-chat")
        .arg("--data-dir")
        .arg(data_dir)
        .arg("--id")
        .arg(id)
        .arg("--cwd")
        .arg(cwd)
        .arg("--")
        .args(command)
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await?;
    if !status.success() {
        return Err(io::Error::other(format!("chat holder {status}")));
    }
    Ok(())
}

/// Ends a Chat's holder, if it has one, and waits for its socket to go.
pub async fn end(data_dir: &Path, id: &str) -> io::Result<()> {
    let (mut frames, mut writer, _) = match connect(data_dir, id).await {
        Err(error) if ipc::gone(&error) => return Ok(()),
        connected => connected?,
    };
    writer.write_all(&protocol::encode(&Message::Hangup)).await?;
    Ok(tokio::time::timeout(RELEASED, async { while let Some(Ok(_)) = frames.next().await {} }).await?)
}

/// Connects to a Chat holder, returning how many buffered frames it replays before streaming live.
pub async fn connect(data_dir: &Path, id: &str) -> io::Result<(Frames, OwnedWriteHalf, usize)> {
    let socket = ipc::connect(&socket_path(data_dir, id)).await?;
    let (reader, writer) = socket.into_split();
    let codec = LengthDelimitedCodec::builder().max_frame_length(crate::protocol::MAX_FRAME).new_codec();
    let mut frames = FramedRead::new(reader, codec);
    let hello = match frames.next().await {
        Some(frame) => protocol::decode(&frame?)?,
        None => None,
    };
    match hello {
        Some(Message::Hello(hello)) if (protocol::OLDEST..=protocol::VERSION).contains(&hello.protocol) => {
            SPOKEN.insert(socket_path(data_dir, id), hello.protocol);
            Ok((frames, writer, hello.buffered))
        }
        Some(Message::Hello(hello)) => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("chat holder {id} speaks protocol {}, outside {}..={}", hello.protocol, protocol::OLDEST, protocol::VERSION),
        )),
        _ => Err(io::Error::other(format!("chat holder {id} did not say hello"))),
    }
}
