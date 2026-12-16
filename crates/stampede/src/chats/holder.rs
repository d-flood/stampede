use std::{
    collections::HashMap,
    error::Error,
    ffi::OsStr,
    fs,
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{self, Sender},
    thread,
};

use futures_util::StreamExt;
use tokio_util::codec::{FramedRead, LengthDelimitedCodec};

use super::{CLOSING, protocol::{self, Hello, Message}};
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

enum Event {
    Line(Vec<u8>),
    Exited,
    Connected(BlockingStream),
    Received(Message),
    Closed(u64),
    Tick,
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
    thread::spawn(move || {
        while tx.send(Event::Tick).is_ok() { thread::sleep(std::time::Duration::from_millis(250)); }
    });
    let tx = events.clone();
    thread::spawn(move || {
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
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            if tx.send(Event::Connected(stream)).is_err() {
                break;
            }
        }
    });
    let (input, pending) = mpsc::channel::<Vec<u8>>();
    let mut input = Some(input);
    thread::spawn(move || {
        for mut line in pending {
            line.push(b'\n');
            if stdin.write_all(&line).is_err() {
                break;
            }
        }
    });

    let mut conns: HashMap<u64, Sender<Vec<u8>>> = HashMap::new();
    let mut next_id = 0;
    let mut buffer: Vec<(Vec<u8>, DeltaKind)> = Vec::new();
    let mut exited = false;
    let mut dirty = false;
    let mut ticks: u32 = 0;
    for event in received {
        match event {
            Event::Line(line) => {
                let kind = classify_line(&line);
                let frame = protocol::encode(&Message::Line(line));
                for conn in conns.values() {
                    let _ = conn.send(frame.clone());
                }
                match kind {
                    LineKind::TopAssistant => {
                        buffer.retain(|(_, delta)| *delta != DeltaKind::Top);
                        buffer.push((frame, DeltaKind::Keep));
                    }
                    LineKind::TurnResult => {
                        buffer.retain(|(_, delta)| *delta == DeltaKind::Keep);
                        buffer.push((frame, DeltaKind::Keep));
                        buffer.shrink_to_fit();
                        crate::memory::trim();
                        dirty = false;
                    }
                    LineKind::TopDelta => {
                        buffer.push((frame, DeltaKind::Top));
                        dirty = true;
                    }
                    LineKind::SubDelta => {
                        buffer.push((frame, DeltaKind::Sub));
                        dirty = true;
                    }
                    LineKind::Other => {
                        buffer.push((frame, DeltaKind::Keep));
                        dirty = true;
                    }
                }
            }
            Event::Exited if !closing.closing() || !closing.alive() => break,
            Event::Exited => exited = true,
            Event::Tick => {
                processes::reap(Some(agent));
                if !closing.closing() && (!record.exists() || !crate::holder::test_owner_alive()) {
                    close(&mut closing, &mut input);
                }
                if closing.closing() && !closing.remaining() && exited
                {
                    break;
                }
                ticks = ticks.wrapping_add(1);
                if dirty && ticks.is_multiple_of(120) {
                    crate::memory::trim();
                    dirty = false;
                }
            }
            Event::Connected(stream) => {
                next_id += 1;
                if let Ok(conn) = accept(next_id, stream, events.clone(), &buffer) {
                    conns.insert(next_id, conn);
                }
            }
            Event::Received(Message::Input(line)) => {
                buffer.push((protocol::encode(&Message::Input(line.clone())), DeltaKind::Keep));
                if let Some(input) = &input { let _ = input.send(line); }
                dirty = true;
            }
            Event::Received(Message::Forget) => {
                buffer.clear();
                buffer.shrink_to_fit();
                crate::memory::trim();
                dirty = false;
            }
            Event::Received(Message::Hangup) => close(&mut closing, &mut input),
            Event::Received(_) => {}
            Event::Closed(id) => {
                conns.remove(&id);
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DeltaKind {
    Keep,
    Top,
    Sub,
}

#[derive(Clone, Copy)]
enum LineKind {
    TopAssistant,
    TurnResult,
    TopDelta,
    SubDelta,
    Other,
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|window| window == needle)
}

/// Identifies disposable streaming deltas superseded by complete assistant/result messages.
fn classify_line(line: &[u8]) -> LineKind {
    if contains(line, b"\"type\":\"stream_event\"") {
        // Keep `message_start` because it carries cache usage and TTFT metadata.
        if contains(line, b"\"type\":\"message_start\"") {
            return LineKind::Other;
        }
        return if contains(line, b"\"parent_tool_use_id\":null") || !contains(line, b"\"parent_tool_use_id\":\"") {
            LineKind::TopDelta
        } else {
            LineKind::SubDelta
        };
    }
    if contains(line, b"\"type\":\"result\"") && !contains(line, b"\"parent_tool_use_id\":\"") {
        return LineKind::TurnResult;
    }
    if contains(line, b"\"type\":\"assistant\"")
        && (contains(line, b"\"parent_tool_use_id\":null") || !contains(line, b"\"parent_tool_use_id\":\""))
    {
        return LineKind::TopAssistant;
    }
    LineKind::Other
}

fn close(closing: &mut DescendantShutdown, input: &mut Option<Sender<Vec<u8>>>) {
    closing.begin(DescendantKind::Agent, CLOSING);
    // Windows has no signal to ask a process to exit, so closing its input asks Claude Code instead.
    if cfg!(windows) { input.take(); }
}

fn accept(id: u64, stream: BlockingStream, events: Sender<Event>, buffer: &[(Vec<u8>, DeltaKind)]) -> io::Result<Sender<Vec<u8>>> {
    let mut reader = stream.try_clone()?;
    let mut writer = stream;
    let (frames, pending) = mpsc::channel::<Vec<u8>>();
    // Leaves closing the socket to the reader or to process exit, so the server sees EOF only once this holder's
    // environment and leases no longer pin the Chat's scratch.
    thread::spawn(move || {
        for frame in pending {
            if writer.write_all(&frame).is_err() {
                break;
            }
        }
    });
    thread::spawn(move || {
        while let Ok(Some(message)) = protocol::read(&mut reader) {
            if events.send(Event::Received(message)).is_err() {
                return;
            }
        }
        let _ = events.send(Event::Closed(id));
    });
    let hello = Hello {
        protocol: protocol::VERSION,
        holder_version: env!("CARGO_PKG_VERSION").into(),
        buffered: buffer.len(),
    };
    let _ = frames.send(protocol::encode(&Message::Hello(hello)));
    for (frame, _) in buffer {
        let _ = frames.send(frame.clone());
    }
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
