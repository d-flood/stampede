use std::{
    borrow::Cow,
    collections::HashMap,
    fs::File,
    io,
    sync::{Arc, Mutex},
};

use super::{BRIEF, CommandStatus, Item, Status};

const SPILL_THRESHOLD: usize = 4 << 10;

/// How an item in `Transcript` is backed by `Spill`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stored {
    /// All fields live in memory.
    InMemory,
    /// Only elided fields (`Command`/`Shell` output or finished `Subagent` items) were spilled; the in-memory `Item` is already brief.
    ElidedOnly,
    /// A field shown even in brief view (`Command`/`Shell` command, `Edit` diff, `Thinking` text, or `Html`) was spilled.
    NeedsBrief,
}

#[derive(Clone, Copy)]
pub(super) struct Span {
    offset: u64,
    len: u32,
}

enum Entry {
    Command { command: Option<Span>, output: Option<Span> },
    Shell { command: Option<Span>, output: Option<Span> },
    Edit(Span),
    Thinking(Span),
    Html(Span),
    Subagent(Span),
}

/// Shared unlinked temp file that can back a Chat or all of its Subagents with a single file descriptor.
#[derive(Default)]
pub(super) struct SpillStore {
    inner: Mutex<Option<(Arc<File>, u64)>>,
}

impl SpillStore {
    pub(super) fn write(&self, bytes: &[u8]) -> Option<Span> {
        let len = u32::try_from(bytes.len()).ok()?;
        let (file, offset) = {
            let mut guard = self.inner.lock().unwrap();
            let (file, written) = match guard.as_mut() {
                Some(pair) => pair,
                None => guard.insert((Arc::new(tempfile::tempfile().ok()?), 0)),
            };
            let offset = *written;
            *written = offset.checked_add(bytes.len() as u64)?;
            (Arc::clone(file), offset)
        };
        write_all_at(&file, bytes, offset).ok()?;
        Some(Span { offset, len })
    }

    pub(super) fn read_bytes(&self, span: Span) -> Option<Vec<u8>> {
        let file = self.inner.lock().unwrap().as_ref().map(|(file, _)| Arc::clone(file))?;
        let mut buf = vec![0u8; span.len as usize];
        read_exact_at(&file, &mut buf, span.offset).ok()?;
        Some(buf)
    }

    fn clear(&self) {
        *self.inner.lock().unwrap() = None;
    }
}

/// Append-only unlinked temp file holding cold large payloads for one Chat or Subagent transcript.
#[derive(Default)]
pub(super) struct Spill {
    store: Option<Arc<SpillStore>>,
    entries: HashMap<usize, Entry>,
    thinking: HashMap<usize, String>,
}

impl Spill {
    pub(super) fn put(&mut self, index: usize, item: &mut Item) -> Stored {
        self.entries.remove(&index);
        self.thinking.remove(&index);
        match item {
            Item::Command { command, status, output, elided, .. } if *status != CommandStatus::Running => {
                let cmd = if command.len() > SPILL_THRESHOLD { self.write(command.as_bytes()) } else { None };
                let out = if !*elided && output.len() > BRIEF { self.write(output.as_bytes()) } else { None };
                if cmd.is_some() {
                    command.clear();
                    command.shrink_to_fit();
                }
                if out.is_some() {
                    output.clear();
                    output.shrink_to_fit();
                    *elided = true;
                }
                if cmd.is_some() || out.is_some() {
                    self.entries.insert(index, Entry::Command { command: cmd, output: out });
                    return if cmd.is_some() { Stored::NeedsBrief } else { Stored::ElidedOnly };
                }
            }
            Item::Shell { command, status, output, elided, .. } if *status != CommandStatus::Running => {
                let cmd = if command.len() > SPILL_THRESHOLD { self.write(command.as_bytes()) } else { None };
                let out = if !*elided && output.len() > BRIEF { self.write(output.as_bytes()) } else { None };
                if cmd.is_some() {
                    command.clear();
                    command.shrink_to_fit();
                }
                if out.is_some() {
                    output.clear();
                    output.shrink_to_fit();
                    *elided = true;
                }
                if cmd.is_some() || out.is_some() {
                    self.entries.insert(index, Entry::Shell { command: cmd, output: out });
                    return if cmd.is_some() { Stored::NeedsBrief } else { Stored::ElidedOnly };
                }
            }
            Item::Edit { diff, elided: false, .. } if diff.len() > SPILL_THRESHOLD => {
                if let Some(span) = self.write(diff.as_bytes()) {
                    diff.clear();
                    diff.shrink_to_fit();
                    self.entries.insert(index, Entry::Edit(span));
                    return Stored::NeedsBrief;
                }
            }
            Item::Thinking { text: Some(text), elided: false, .. } if text.len() > SPILL_THRESHOLD => {
                // Each delta replaces the entire block. Spill only the final version.
                self.thinking.insert(index, std::mem::take(text));
                return Stored::NeedsBrief;
            }
            Item::Html { html, elided: false, .. } if html.len() > SPILL_THRESHOLD => {
                if let Some(span) = self.write(html.as_bytes()) {
                    html.clear();
                    html.shrink_to_fit();
                    self.entries.insert(index, Entry::Html(span));
                    return Stored::NeedsBrief;
                }
            }
            Item::Subagent { status: Status::Done, items, elided, .. } if !*elided && !items.is_empty() => {
                if let Ok(encoded) = serde_json::to_vec(items)
                    && let Some(span) = self.write(&encoded)
                {
                    *items = items
                        .iter()
                        .filter(|child| matches!(child, Item::Subagent { .. }))
                        .map(|child| child.brief().into_owned())
                        .collect();
                    items.shrink_to_fit();
                    *elided = true;
                    self.entries.insert(index, Entry::Subagent(span));
                    return Stored::ElidedOnly;
                }
            }
            _ => {}
        }
        Stored::InMemory
    }

    pub(super) fn finish_thinking(&mut self) {
        for (index, text) in std::mem::take(&mut self.thinking) {
            if let Some(span) = self.write(text.as_bytes()) {
                self.entries.insert(index, Entry::Thinking(span));
            } else {
                self.thinking.insert(index, text);
            }
        }
    }

    pub(super) fn brief<'a>(&self, index: usize, item: &'a Item) -> Cow<'a, Item> {
        match self.entries.get(&index) {
            None if matches!(item, Item::Thinking { .. }) => {
                if self.thinking.contains_key(&index) {
                    Cow::Owned(self.full(index, item))
                } else {
                    Cow::Borrowed(item)
                }
            }
            None => item.brief(),
            Some(Entry::Subagent(_))
            | Some(Entry::Command { command: None, .. })
            | Some(Entry::Shell { command: None, .. }) => Cow::Borrowed(item),
            Some(Entry::Command { command: Some(cmd), .. }) => {
                let mut hydrated = item.clone();
                if let Item::Command { command, .. } = &mut hydrated {
                    *command = self.read_string(*cmd);
                }
                Cow::Owned(hydrated.brief().into_owned())
            }
            Some(Entry::Shell { command: Some(cmd), .. }) => {
                let mut hydrated = item.clone();
                if let Item::Shell { command, .. } = &mut hydrated {
                    *command = self.read_string(*cmd);
                }
                Cow::Owned(hydrated.brief().into_owned())
            }
            Some(Entry::Edit(_) | Entry::Thinking(_) | Entry::Html(_)) => Cow::Owned(self.full(index, item)),
        }
    }

    pub(super) fn full(&self, index: usize, item: &Item) -> Item {
        if let Item::Thinking { seconds, .. } = item
            && let Some(text) = self.thinking.get(&index)
        {
            return Item::Thinking { elided: false, seconds: *seconds, text: Some(text.clone()) };
        }
        let Some(entry) = self.entries.get(&index) else {
            return item.clone();
        };
        let mut hydrated = item.clone();
        match (entry, &mut hydrated) {
            (Entry::Command { command: cmd, output: out }, Item::Command { command, output, elided, .. }) => {
                if let Some(span) = cmd {
                    *command = self.read_string(*span);
                }
                if let Some(span) = out {
                    *output = self.read_string(*span);
                    *elided = false;
                }
            }
            (Entry::Shell { command: cmd, output: out }, Item::Shell { command, output, elided, .. }) => {
                if let Some(span) = cmd {
                    *command = self.read_string(*span);
                }
                if let Some(span) = out {
                    *output = self.read_string(*span);
                    *elided = false;
                }
            }
            (Entry::Edit(span), Item::Edit { diff, .. }) => {
                *diff = self.read_string(*span);
            }
            (Entry::Thinking(span), Item::Thinking { text, .. }) => {
                *text = Some(self.read_string(*span));
            }
            (Entry::Html(span), Item::Html { html, .. }) => {
                *html = self.read_string(*span);
            }
            (Entry::Subagent(span), Item::Subagent { items, elided, .. }) => {
                if let Some(bytes) = self.read_bytes(*span)
                    && let Ok(restored) = serde_json::from_slice(&bytes)
                {
                    *items = restored;
                    *elided = false;
                }
            }
            _ => {}
        }
        hydrated
    }

    pub(super) fn truncate(&mut self, len: usize) {
        if len == 0 {
            self.clear();
        } else {
            self.entries.retain(|&index, _| index < len);
            self.thinking.retain(|&index, _| index < len);
        }
    }

    pub(super) fn clear(&mut self) {
        self.thinking.clear();
        self.entries.clear();
        self.entries.shrink_to_fit();
        if let Some(store) = &self.store
            && Arc::strong_count(store) == 1
        {
            store.clear();
        }
    }

    fn write(&mut self, bytes: &[u8]) -> Option<Span> {
        let store = self.store.get_or_insert_with(|| Arc::new(SpillStore::default()));
        store.write(bytes)
    }

    fn read_bytes(&self, span: Span) -> Option<Vec<u8>> {
        self.store.as_ref()?.read_bytes(span)
    }

    fn read_string(&self, span: Span) -> String {
        self.read_bytes(span).and_then(|bytes| String::from_utf8(bytes).ok()).unwrap_or_default()
    }
}

#[cfg(unix)]
fn write_all_at(file: &File, buf: &[u8], offset: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.write_all_at(buf, offset)
}

#[cfg(windows)]
fn write_all_at(file: &File, mut buf: &[u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        let written = file.seek_write(buf, offset)?;
        if written == 0 {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "failed to write spill file"));
        }
        buf = &buf[written..];
        offset += written as u64;
    }
    Ok(())
}

#[cfg(unix)]
fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.read_exact_at(buf, offset)
}

#[cfg(windows)]
fn read_exact_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        let read = file.seek_read(buf, offset)?;
        if read == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "truncated spill file"));
        }
        buf = &mut buf[read..];
        offset += read as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_command_is_cut_short_until_expanded() {
        let command = format!("printf {}", "é".repeat(SPILL_THRESHOLD));
        let mut spill = Spill::default();
        let mut item = Item::Command { elided: false, command: command.clone(), status: CommandStatus::Ok, output: "done".to_owned(), started_at: None, powershell: false };
        let whole = item.clone();
        spill.put(0, &mut item);
        let brief = spill.brief(0, &item).into_owned();
        assert!(matches!(&brief, Item::Command { elided: true, command: shown, output, .. } if shown.len() < BRIEF + 8 && output == "done"), "{brief:?}");
        assert_eq!(spill.full(0, &item), whole);
    }

    #[test]
    fn streamed_thinking_writes_only_the_last_version() {
        let mut spill = Spill::default();
        let mut text = "x".repeat(SPILL_THRESHOLD);
        let mut item = Item::Thinking { elided: false, seconds: 0, text: None };
        for _ in 0..128 {
            text.push_str("thinking");
            item = Item::Thinking { elided: false, seconds: 0, text: Some(text.clone()) };
            let expected = item.clone();
            spill.put(0, &mut item);
            assert_eq!(spill.brief(0, &item).as_ref(), &expected);
        }
        spill.finish_thinking();
        let len = text.len();
        assert_eq!(spill.full(0, &item), Item::Thinking { elided: false, seconds: 0, text: Some(text) });
        let store = spill.store.as_ref().unwrap().inner.lock().unwrap();
        let (file, _) = store.as_ref().unwrap();
        assert_eq!(file.metadata().unwrap().len(), len as u64);
    }
}
