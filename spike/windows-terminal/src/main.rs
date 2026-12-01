use std::{
    error::Error,
    io::{Read, Write},
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use libghostty_vt::{Terminal, fmt::Formatter, mode::Mode, screen::Screen};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};

const MARKER: &str = "stampede-spike-ok";
const CPR_QUERY: &[u8] = b"\x1b[6n";
const DEC_CPR_QUERY: &[u8] = b"\x1b[?6n";

enum Event {
    Output(Vec<u8>),
    ReadError(String),
    Eof,
    Exited(Result<u32, String>),
}

fn plain(terminal: &mut Terminal) -> Result<String, libghostty_vt::Error> {
    fn format(terminal: &Terminal) -> Result<Vec<u8>, libghostty_vt::Error> {
        Ok(Formatter::new(terminal)?
            .set_unwrap(true)?
            .format_alloc(None)?
            .to_vec())
    }

    let active = format(terminal)?;
    let mut text = Vec::new();
    if terminal.active_screen()? == Screen::Alternate {
        terminal.vt_write(if terminal.mode(Mode::ALT_SCREEN_SAVE)? {
            b"\x1b[?1049l"
        } else {
            b"\x1b[?47l"
        });
        text = format(terminal)?;
        text.push(b'\n');
    }
    text.extend_from_slice(&active);
    Ok(String::from_utf8_lossy(&text).trim_end().to_owned())
}

fn find_new_occurrences(haystack: &[u8], prev_len: usize, needle: &[u8]) -> Vec<usize> {
    if haystack.len() < needle.len() {
        return Vec::new();
    }
    let search_start = prev_len.saturating_sub(needle.len() - 1);
    let mut found = Vec::new();
    for pos in search_start..=haystack.len() - needle.len() {
        let end = pos + needle.len();
        if end > prev_len && &haystack[pos..end] == needle {
            found.push(pos);
        }
    }
    found
}

fn run() -> Result<ExitCode, Box<dyn Error>> {
    let start = Instant::now();
    let pty = native_pty_system().openpty(PtySize {
        rows: 24,
        cols: 80,
        pixel_width: 0,
        pixel_height: 0,
    })?;
    eprintln!("[+{:?}] opened 80x24 pty", start.elapsed());

    let (events_tx, events_rx) = mpsc::channel::<Event>();
    let mut reader = pty.master.try_clone_reader()?;
    let tx = events_tx.clone();
    thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if tx.send(Event::Output(buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
                Err(err) => {
                    let _ = tx.send(Event::ReadError(err.to_string()));
                    break;
                }
            }
        }
        let _ = tx.send(Event::Eof);
    });

    let (input_tx, input_rx) = mpsc::channel::<Vec<u8>>();
    let mut writer = pty.master.take_writer()?;
    thread::spawn(move || {
        for bytes in input_rx {
            if writer.write_all(&bytes).is_err() || writer.flush().is_err() {
                break;
            }
        }
    });

    let mut command = CommandBuilder::new("powershell.exe");
    command.args([
        "-NoLogo",
        "-NoProfile",
        "-Command",
        "Write-Output stampede-spike-ok",
    ]);
    let mut child = pty.slave.spawn_command(command)?;
    eprintln!("[+{:?}] spawned powershell.exe", start.elapsed());
    drop(pty.slave);

    let tx = events_tx.clone();
    thread::spawn(move || {
        let status = child.wait().map(|s| s.exit_code()).map_err(|e| e.to_string());
        let _ = tx.send(Event::Exited(status));
    });

    let replies = Arc::new(AtomicUsize::new(0));
    let mut terminal = Terminal::new(80, 24)?;
    terminal
        .set_scrollback_max_bytes(Some(usize::MAX))?
        .set_scrollback_max_lines(None)?
        .on_pty_write({
            let input_tx = input_tx.clone();
            let replies = Arc::clone(&replies);
            move |_, data| {
                let n = replies.fetch_add(1, Ordering::Relaxed) + 1;
                eprintln!(
                    "[+{:?}] pty reply #{n}: {}",
                    start.elapsed(),
                    data.escape_ascii()
                );
                let _ = input_tx.send(data.to_vec());
            }
        })?;

    let mut master = Some(pty.master);
    let mut raw = Vec::new();
    let mut cpr_queries = 0usize;
    let mut dec_cpr_queries = 0usize;
    let mut saw_marker_raw = false;
    let mut exited = false;
    let mut eof = false;

    loop {
        let wait = if exited {
            Duration::from_secs(5)
        } else {
            Duration::from_secs(60)
        };
        let event = match events_rx.recv_timeout(wait) {
            Ok(event) => event,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                eprintln!(
                    "[+{:?}] timed out waiting for {} (exited={exited}, eof={eof})",
                    start.elapsed(),
                    if exited { "EOF" } else { "child exit" }
                );
                break;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        match event {
            Event::Output(bytes) => {
                let prev_len = raw.len();
                raw.extend_from_slice(&bytes);
                if !saw_marker_raw
                    && raw.windows(MARKER.len()).any(|w| w == MARKER.as_bytes())
                {
                    saw_marker_raw = true;
                    eprintln!(
                        "[+{:?}] marker appeared in raw stream at byte {prev_len}..{}",
                        start.elapsed(),
                        raw.len()
                    );
                }
                for pos in find_new_occurrences(&raw, prev_len, CPR_QUERY) {
                    cpr_queries += 1;
                    eprintln!(
                        "[+{:?}] cursor-position query #{cpr_queries} (ESC [ 6 n) at byte {pos} (marker_seen={saw_marker_raw}, exited={exited})",
                        start.elapsed()
                    );
                }
                for pos in find_new_occurrences(&raw, prev_len, DEC_CPR_QUERY) {
                    dec_cpr_queries += 1;
                    eprintln!(
                        "[+{:?}] extended cursor-position query #{dec_cpr_queries} (ESC [ ? 6 n) at byte {pos} (marker_seen={saw_marker_raw}, exited={exited})",
                        start.elapsed()
                    );
                }
                terminal.vt_write(&bytes);
            }
            Event::ReadError(err) => {
                eprintln!("[+{:?}] pty read ended with error: {err}", start.elapsed());
            }
            Event::Eof => {
                eprintln!("[+{:?}] pty output EOF", start.elapsed());
                eof = true;
            }
            Event::Exited(status) => {
                eprintln!("[+{:?}] child exited: {status:?}", start.elapsed());
                exited = true;
                if let Some(m) = master.take() {
                    thread::spawn(move || drop(m));
                }
            }
        }
        if exited && eof {
            break;
        }
    }

    drop(master);
    drop(input_tx);

    let text = plain(&mut terminal)?;
    println!("{text}");

    let total_cpr = cpr_queries + dec_cpr_queries;
    eprintln!(
        "cursor-position query seen: {} (count={total_cpr}, standard={cpr_queries}, extended={dec_cpr_queries})",
        total_cpr > 0
    );
    eprintln!(
        "raw bytes: {}, pty replies sent: {}, exited: {exited}, eof: {eof}",
        raw.len(),
        replies.load(Ordering::Relaxed)
    );

    if text.contains(MARKER) {
        Ok(ExitCode::SUCCESS)
    } else {
        eprintln!("FAIL: rendered text did not contain {MARKER:?}");
        Ok(ExitCode::FAILURE)
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}
