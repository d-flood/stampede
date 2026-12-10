use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::{Cell, RefCell},
    fs,
    io::{self, BufReader, Read, Write},
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    process::{Command, Stdio},
    ptr,
    rc::Rc,
    sync::{
        atomic::{AtomicIsize, Ordering},
        mpsc,
    },
    time::Duration,
};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use lol_html::{HtmlRewriter, Settings, element, end_tag, text};
use quick_xml::{Reader, escape, events::{BytesRef, BytesStart, Event}};
use zip::ZipArchive;

/// Files larger than this are never read for indexing.
pub const MAX_FILE_SIZE: u64 = 50 * 1024 * 1024;
/// Upper bound on total decompressed XML bytes read from a single Office archive.
const MAX_XML_BYTES: u64 = 64 * 1024 * 1024;
/// Upper bound on extracted text stored per file.
const MAX_TEXT_BYTES: usize = 16 * 1024 * 1024;
const PDF_TIMEOUT: Duration = Duration::from_secs(60);
const PDF_HEAP: isize = 1024 * 1024 * 1024;

/// Binary document kinds served from the search index instead of plain-text grep.
pub const DOCUMENT_KINDS: &[&str] = &["pdf", "docx", "xlsx"];

/// The indexed kind of `path`, if it is one of the supported formats.
pub fn kind(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?;
    match ext.to_ascii_lowercase().as_str() {
        "pdf" => Some("pdf"),
        "docx" => Some("docx"),
        "xlsx" => Some("xlsx"),
        "csv" => Some("csv"),
        "md" => Some("md"),
        "txt" => Some("txt"),
        "html" => Some("html"),
        "htm" => Some("htm"),
        _ => None,
    }
}

pub fn is_document(path: &Path) -> bool {
    kind(path).is_some_and(|kind| DOCUMENT_KINDS.contains(&kind))
}

/// Extracts searchable text from `path`. Panics inside third-party parsers are caught and returned as errors.
pub fn extract(path: &Path, kind: &str) -> io::Result<String> {
    let result = catch_unwind(AssertUnwindSafe(|| match kind {
        "pdf" => extract_pdf(path),
        "docx" => extract_docx(path),
        "xlsx" => extract_xlsx(path),
        "html" | "htm" => extract_html(path),
        "csv" | "md" | "txt" => extract_text(path),
        _ => Err(io::Error::new(io::ErrorKind::InvalidInput, format!("unsupported kind {kind}"))),
    }));
    let mut text = match result {
        Ok(Ok(text)) => text,
        Ok(Err(error)) => return Err(error),
        Err(payload) => {
            let reason = payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("parser panicked");
            return Err(io::Error::other(format!("{kind} extractor panicked: {reason}")));
        }
    };
    if text.contains('\0') {
        text = text.replace('\0', " ");
    }
    truncate_utf8(&mut text, MAX_TEXT_BYTES);
    Ok(text)
}

fn read_bounded(path: &Path) -> io::Result<Vec<u8>> {
    let file = fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_SIZE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE_SIZE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "file exceeds 50 MB limit"));
    }
    Ok(bytes)
}

fn extract_text(path: &Path) -> io::Result<String> {
    let bytes = read_bounded(path)?;
    Ok(match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
    })
}

/// Parses in a child process because pdf-extract recurses without bound on self-drawing XObjects and lopdf inflates
/// streams without a size limit; either would take down the Host.
fn extract_pdf(path: &Path) -> io::Result<String> {
    let mut command = Command::new(crate::processes::executable()?);
    command.arg("extract-pdf").arg(path).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    let mut child = command.spawn()?;
    let stdout = child.stdout.take().expect("piped stdout");
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = sender.send(stdout.take(MAX_TEXT_BYTES as u64 + 1).read_to_end(&mut text).map(|_| text));
    });
    let read = receiver.recv_timeout(PDF_TIMEOUT);
    if !matches!(&read, Ok(Ok(text)) if text.len() <= MAX_TEXT_BYTES) {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let text = read.map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "PDF extractor timed out"))??;
    if !status.success() {
        let mut error = Vec::new();
        let _ = child.stderr.take().expect("piped stderr").take(4096).read_to_end(&mut error);
        return Err(io::Error::other(format!("PDF extractor failed ({status}): {}", String::from_utf8_lossy(&error).trim())));
    }
    Ok(String::from_utf8_lossy(&text).into_owned())
}

/// Runs as `stampede extract-pdf`, writing the text of the PDF at `path` to stdout and returning the exit code.
pub fn print_pdf_text(path: &Path) -> i32 {
    BUDGET.store(PDF_HEAP, Ordering::Relaxed);
    crate::processes::lower_priority();
    let text = read_bounded(path)
        .and_then(|bytes| pdf_extract::extract_text_from_mem(&bytes).map_err(|error| io::Error::other(error.to_string())));
    let written = text.and_then(|mut text| {
        truncate_utf8(&mut text, MAX_TEXT_BYTES);
        let mut stdout = io::stdout().lock();
        stdout.write_all(text.as_bytes())?;
        stdout.flush()
    });
    match written {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("{error}");
            1
        }
    }
}

/// Caps the heap of the `extract-pdf` child, which sets `BUDGET`; elsewhere it stays zero and each allocation costs
/// one relaxed load.
#[global_allocator]
static ALLOCATOR: Budgeted = Budgeted;
static BUDGET: AtomicIsize = AtomicIsize::new(0);
static USED: AtomicIsize = AtomicIsize::new(0);

struct Budgeted;

fn admit(size: usize) -> bool {
    let budget = BUDGET.load(Ordering::Relaxed);
    if budget == 0 {
        return true;
    }
    let size = size as isize;
    if USED.fetch_add(size, Ordering::Relaxed).saturating_add(size) <= budget {
        return true;
    }
    USED.fetch_sub(size, Ordering::Relaxed);
    false
}

fn release(size: usize) {
    if BUDGET.load(Ordering::Relaxed) != 0 {
        USED.fetch_sub(size as isize, Ordering::Relaxed);
    }
}

unsafe impl GlobalAlloc for Budgeted {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if admit(layout.size()) { unsafe { System.alloc(layout) } } else { ptr::null_mut() }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if admit(layout.size()) { unsafe { System.alloc_zeroed(layout) } } else { ptr::null_mut() }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        release(layout.size());
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if !admit(new_size) {
            return ptr::null_mut();
        }
        let moved = unsafe { System.realloc(ptr, layout, new_size) };
        release(if moved.is_null() { new_size } else { layout.size() });
        moved
    }
}

fn extract_html(path: &Path) -> io::Result<String> {
    let bytes = read_bounded(path)?;
    let out = Rc::new(RefCell::new(String::new()));
    let hidden = Rc::new(Cell::new(0usize));
    let out_block = Rc::clone(&out);
    let hidden_skip = Rc::clone(&hidden);
    let hidden_text = Rc::clone(&hidden);
    let out_text = Rc::clone(&out);
    let mut rewriter = HtmlRewriter::new(
        Settings::new()
            .append_element_content_handler(element!("script, style, noscript, template", move |el| {
                hidden_skip.set(hidden_skip.get() + 1);
                let hidden = Rc::clone(&hidden_skip);
                el.on_end_tag(end_tag!(move |_| {
                    hidden.set(hidden.get().saturating_sub(1));
                    Ok(())
                }))?;
                Ok(())
            }))
            .append_element_content_handler(element!(
                "p, div, br, li, tr, td, th, h1, h2, h3, h4, h5, h6, section, article, header, footer, nav, main, blockquote, pre, hr, dt, dd, figcaption, caption",
                move |_| {
                    let mut text = out_block.borrow_mut();
                    if !text.is_empty() && !text.ends_with(char::is_whitespace) {
                        text.push(' ');
                    }
                    Ok(())
                }
            ))
            .append_element_content_handler(text!("*", move |chunk| {
                if hidden_text.get() == 0 {
                    let mut text = out_text.borrow_mut();
                    if text.len() < MAX_TEXT_BYTES {
                        let raw = chunk.as_str();
                        if raw.contains('&') {
                            match escape::unescape_with(raw, escape::resolve_html5_entity) {
                                Ok(decoded) => text.push_str(&decoded),
                                Err(_) => text.push_str(raw),
                            }
                        } else {
                            text.push_str(raw);
                        }
                    }
                }
                Ok(())
            })),
        |_: &[u8]| {},
    );
    rewriter.write(&bytes).map_err(io::Error::other)?;
    rewriter.end().map_err(io::Error::other)?;
    Ok(Rc::try_unwrap(out).unwrap().into_inner())
}

fn extract_docx(path: &Path) -> io::Result<String> {
    let file = fs::File::open(path)?;
    let mut archive = ZipArchive::new(file).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let mut document = None;
    let mut extras = Vec::new();
    for index in 0..archive.len() {
        let Some(Ok(name)) = archive.name_for_index(index) else {
            continue;
        };
        let name = name.into_owned();
        let lower = name.to_ascii_lowercase();
        if lower == "word/document.xml" {
            document = Some(name);
        } else if lower.starts_with("word/")
            && lower.ends_with(".xml")
            && (lower.starts_with("word/header")
                || lower.starts_with("word/footer")
                || matches!(lower.as_str(), "word/footnotes.xml" | "word/endnotes.xml" | "word/comments.xml"))
        {
            extras.push(name);
        }
    }
    let Some(document) = document else {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "missing word/document.xml"));
    };
    extras.sort();
    let mut out = String::new();
    let mut budget = MAX_XML_BYTES;
    for part in std::iter::once(document).chain(extras) {
        if budget == 0 || out.len() >= MAX_TEXT_BYTES {
            break;
        }
        let entry = archive.by_name(&part).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let mut reader = Reader::from_reader(BufReader::new(entry.take(budget)));
        reader.config_mut().trim_text(false);
        reader.config_mut().check_end_names = false;
        let mut buf = Vec::new();
        let mut in_text = false;
        let mut skip_depth = 0usize;
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        loop {
            buf.clear();
            match reader.read_event_into(&mut buf) {
                Ok(Event::Start(event)) => {
                    let local = event.local_name();
                    match local.as_ref() {
                        "delText" | "instrText" | "Fallback" => skip_depth += 1,
                        _ if skip_depth > 0 => skip_depth += 1,
                        "t" => in_text = true,
                        "tab" => out.push('\t'),
                        "br" | "cr" => out.push('\n'),
                        _ => {}
                    }
                }
                Ok(Event::Empty(event)) if skip_depth == 0 => match event.local_name().as_ref() {
                    "tab" => out.push('\t'),
                    "br" | "cr" => out.push('\n'),
                    _ => {}
                },
                Ok(Event::End(event)) => {
                    if skip_depth > 0 {
                        skip_depth -= 1;
                    } else {
                        match event.local_name().as_ref() {
                            "t" => in_text = false,
                            "p" | "tr" => {
                                if !out.is_empty() && !out.ends_with('\n') {
                                    out.push('\n');
                                }
                            }
                            "tc" => {
                                if !out.is_empty() && !out.ends_with(char::is_whitespace) {
                                    out.push(' ');
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Ok(Event::Text(event)) if in_text && skip_depth == 0 => {
                    out.push_str(&event.xml10_content());
                }
                Ok(Event::CData(event)) if in_text && skip_depth == 0 => {
                    out.push_str(&event.xml10_content());
                }
                Ok(Event::GeneralRef(event)) if in_text && skip_depth == 0 => {
                    push_general_ref(&mut out, &event);
                }
                Ok(Event::Eof) => break,
                Ok(_) => {}
                Err(error) => return Err(io::Error::new(io::ErrorKind::InvalidData, error)),
            }
            if out.len() >= MAX_TEXT_BYTES {
                break;
            }
        }
        budget = reader.into_inner().into_inner().limit();
    }
    Ok(out)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CellType {
    Other,
    SharedString,
    InlineStr,
    Boolean,
}

fn cell_type(event: &BytesStart<'_>) -> CellType {
    for attr in event.attributes().flatten() {
        if attr.key.as_ref() == "t" {
            return match attr.value.as_ref() {
                "s" => CellType::SharedString,
                "inlineStr" => CellType::InlineStr,
                "b" => CellType::Boolean,
                _ => CellType::Other,
            };
        }
    }
    CellType::Other
}

fn extract_xlsx(path: &Path) -> io::Result<String> {
    let file = fs::File::open(path)?;
    let mut archive = ZipArchive::new(file).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let mut shared_name = None;
    let mut sheets = Vec::new();
    for index in 0..archive.len() {
        let Some(Ok(name)) = archive.name_for_index(index) else {
            continue;
        };
        let name = name.into_owned();
        let lower = name.to_ascii_lowercase();
        if lower == "xl/sharedstrings.xml" {
            shared_name = Some(name);
        } else if lower.starts_with("xl/worksheets/") && lower.ends_with(".xml") {
            sheets.push(name);
        }
    }
    if sheets.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "missing xl/worksheets/*.xml"));
    }
    sheets.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));

    let mut budget = MAX_XML_BYTES;
    let mut shared = Vec::new();
    if let Some(name) = shared_name {
        let entry = archive.by_name(&name).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let mut reader = Reader::from_reader(BufReader::new(entry.take(budget)));
        reader.config_mut().trim_text(false);
        reader.config_mut().check_end_names = false;
        let mut buf = Vec::new();
        let mut in_si = false;
        let mut in_t = false;
        let mut rph_depth = 0usize;
        let mut current = String::new();
        loop {
            buf.clear();
            match reader.read_event_into(&mut buf) {
                Ok(Event::Start(event)) => match event.local_name().as_ref() {
                    "si" => {
                        in_si = true;
                        current.clear();
                    }
                    "rPh" if in_si => rph_depth += 1,
                    _ if rph_depth > 0 => rph_depth += 1,
                    "t" if in_si => in_t = true,
                    _ => {}
                },
                Ok(Event::End(event)) => {
                    if rph_depth > 0 {
                        rph_depth -= 1;
                    } else {
                        match event.local_name().as_ref() {
                            "t" => in_t = false,
                            "si" if in_si => {
                                in_si = false;
                                shared.push(std::mem::take(&mut current));
                            }
                            _ => {}
                        }
                    }
                }
                Ok(Event::Text(event)) if in_si && in_t && rph_depth == 0 => {
                    current.push_str(&event.xml10_content());
                }
                Ok(Event::CData(event)) if in_si && in_t && rph_depth == 0 => {
                    current.push_str(&event.xml10_content());
                }
                Ok(Event::GeneralRef(event)) if in_si && in_t && rph_depth == 0 => {
                    push_general_ref(&mut current, &event);
                }
                Ok(Event::Eof) => break,
                Ok(_) => {}
                Err(error) => return Err(io::Error::new(io::ErrorKind::InvalidData, error)),
            }
        }
        budget = reader.into_inner().into_inner().limit();
    }

    let mut out = String::new();
    for sheet in sheets {
        if budget == 0 || out.len() >= MAX_TEXT_BYTES {
            break;
        }
        let entry = archive.by_name(&sheet).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let mut reader = Reader::from_reader(BufReader::new(entry.take(budget)));
        reader.config_mut().trim_text(false);
        reader.config_mut().check_end_names = false;
        let mut buf = Vec::new();
        let mut row_has_text = false;
        let mut in_cell = false;
        let mut kind = CellType::Other;
        let mut in_value = false;
        let mut in_inline_t = false;
        let mut rph_depth = 0usize;
        let mut cell = String::new();
        loop {
            buf.clear();
            match reader.read_event_into(&mut buf) {
                Ok(Event::Start(event)) => match event.local_name().as_ref() {
                    "row" => row_has_text = false,
                    "c" => {
                        in_cell = true;
                        kind = cell_type(&event);
                        cell.clear();
                    }
                    "rPh" if in_cell => rph_depth += 1,
                    _ if rph_depth > 0 => rph_depth += 1,
                    "v" if in_cell && kind != CellType::InlineStr => in_value = true,
                    "t" if in_cell && kind == CellType::InlineStr => in_inline_t = true,
                    _ => {}
                },
                Ok(Event::End(event)) => {
                    if rph_depth > 0 {
                        rph_depth -= 1;
                    } else {
                        match event.local_name().as_ref() {
                            "v" => in_value = false,
                            "t" => in_inline_t = false,
                            "c" if in_cell => {
                                in_cell = false;
                                let value = match kind {
                                    CellType::SharedString => cell
                                        .trim()
                                        .parse::<usize>()
                                        .ok()
                                        .and_then(|index| shared.get(index))
                                        .map(String::as_str),
                                    CellType::Boolean => match cell.trim() {
                                        "1" => Some("TRUE"),
                                        "0" => Some("FALSE"),
                                        other => Some(other),
                                    },
                                    CellType::InlineStr | CellType::Other => Some(cell.as_str()),
                                };
                                if let Some(value) = value
                                    && !value.trim().is_empty()
                                {
                                    if row_has_text {
                                        out.push(' ');
                                    }
                                    out.push_str(value);
                                    row_has_text = true;
                                }
                            }
                            "row" => {
                                if row_has_text {
                                    out.push('\n');
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Ok(Event::Text(event)) if (in_value || in_inline_t) && rph_depth == 0 => {
                    cell.push_str(&event.xml10_content());
                }
                Ok(Event::CData(event)) if (in_value || in_inline_t) && rph_depth == 0 => {
                    cell.push_str(&event.xml10_content());
                }
                Ok(Event::GeneralRef(event)) if (in_value || in_inline_t) && rph_depth == 0 => {
                    push_general_ref(&mut cell, &event);
                }
                Ok(Event::Eof) => break,
                Ok(_) => {}
                Err(error) => return Err(io::Error::new(io::ErrorKind::InvalidData, error)),
            }
            if out.len() >= MAX_TEXT_BYTES {
                break;
            }
        }
        budget = reader.into_inner().into_inner().limit();
    }
    Ok(out)
}

fn push_general_ref(out: &mut String, reference: &BytesRef<'_>) {
    if let Ok(Some(ch)) = reference.resolve_char_ref() {
        out.push(ch);
        return;
    }
    let name = reference.xml10_content();
    match name.as_ref() {
        "amp" => out.push('&'),
        "lt" => out.push('<'),
        "gt" => out.push('>'),
        "quot" => out.push('"'),
        "apos" => out.push('\''),
        _ => {
            out.push('&');
            out.push_str(&name);
            out.push(';');
        }
    }
}

fn truncate_utf8(text: &mut String, max: usize) {
    if text.len() <= max {
        return;
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
}
