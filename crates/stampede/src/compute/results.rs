//! What a job returns to its Chat: the full log and requested outputs, kept in the Chat's scratch folder.
//!
//! Each job's results live in `<Chat scratch>/compute/<job>/` as `output.log` and `files/<requested path>`.
//! They last as long as the Chat, which may keep its newest `KEEP` jobs' results; the log keeps `LOG_LIMIT`
//! bytes, and a job returns at most `Limits::default()` of files.

use std::{
    fs::{self, File},
    io::{self, BufWriter, Read, Write},
    path::{Component, Path, PathBuf},
};

use serde::Serialize;

const MIB: u64 = 1024 * 1024;
pub const LOG_LIMIT: u64 = 64 * MIB;
pub const MAX_REQUESTS: usize = 32;
const KEEP: usize = 8;

#[derive(Clone, Copy)]
pub struct Limits {
    pub bytes: u64,
    pub entries: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { bytes: 1024 * MIB, entries: 10_000 }
    }
}

/// A relative path naming something inside a tree, with no root, prefix, `.` or `..`.
fn contained(path: &Path) -> bool {
    path.components().next().is_some() && path.components().all(|component| matches!(component, Component::Normal(_)))
}

/// Validates requested output paths, which may not overlap so each lands in one place.
pub fn requests(outputs: &[String]) -> Result<Vec<(String, PathBuf)>, String> {
    if outputs.len() > MAX_REQUESTS { return Err(format!("Request at most {MAX_REQUESTS} outputs.")); }
    let mut requests: Vec<(String, PathBuf)> = Vec::with_capacity(outputs.len());
    for output in outputs {
        if output.chars().any(char::is_control) { return Err(format!("Output paths can't hold control characters; {output:?} does.")); }
        let path = crate::paths::from_wire(output.trim_end_matches(['/', '\\']));
        if !contained(&path) { return Err(format!("Give each output relative to the worktree root, without `.` or `..`; {output:?} isn't.")); }
        if let Some((other, _)) = requests.iter().find(|(_, other)| other.starts_with(&path) || path.starts_with(other)) {
            return Err(format!("Outputs {other:?} and {output:?} overlap; request one of them."));
        }
        requests.push((output.clone(), path));
    }
    Ok(requests)
}

/// One requested output as the Chat receives it: a complete local copy, absent, or why it couldn't be returned.
#[derive(Serialize)]
pub struct Returned {
    requested: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    local: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    absent: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl Returned {
    pub fn failed(&self) -> bool {
        self.error.is_some()
    }

    pub fn error(requested: &str, error: String) -> Self {
        Self { requested: requested.to_owned(), local: None, absent: false, error: Some(error) }
    }
}

/// What a destination reported for one requested output before sending it.
pub enum Verdict {
    Ok,
    Absent,
    Refused(String),
}

/// Makes a fresh results folder for a job, first dropping the Chat's oldest beyond `KEEP`, but never those of its `live` jobs.
pub fn create(chat_scratch: &Path, job_id: &str, live: &[String], min_free_gib: u64) -> io::Result<PathBuf> {
    let jobs = chat_scratch.join("compute");
    fs::create_dir_all(&jobs)?;
    let jobs = crate::paths::canonicalize(jobs)?;
    let folders = crate::storage::directories(&jobs)?;
    let excess = (folders.len() + 1).saturating_sub(KEEP);
    let mut ended: Vec<_> = folders.into_iter().filter(|path| !path.file_name().is_some_and(|name| live.iter().any(|id| name == id.as_str())))
        .map(|path| (fs::metadata(&path).and_then(|metadata| metadata.modified()).ok(), path)).collect();
    ended.sort();
    for (_, path) in ended.iter().take(excess) {
        if let Err(error) = fs::remove_dir_all(path) && error.kind() != io::ErrorKind::NotFound {
            eprintln!("cannot remove old Compute results {}: {error}", path.display());
        }
    }
    crate::storage::ensure_space(&jobs, LOG_LIMIT, min_free_gib)?;
    let folder = jobs.join(job_id);
    fs::create_dir(&folder)?;
    Ok(folder)
}

/// A job's full output as it streams, up to `LOG_LIMIT` bytes.
pub struct Log {
    path: PathBuf,
    file: Option<BufWriter<File>>,
    written: u64,
    capped: bool,
    failed: Option<io::Error>,
}

impl Log {
    pub fn create(folder: &Path) -> io::Result<Self> {
        let path = folder.join("output.log");
        let file = File::options().write(true).create_new(true).open(&path)?;
        Ok(Self { path, file: Some(BufWriter::new(file)), written: 0, capped: false, failed: None })
    }

    pub fn push(&mut self, text: &str) {
        let Some(file) = &mut self.file else { return };
        let room = usize::try_from(LOG_LIMIT - self.written).unwrap_or(usize::MAX);
        let kept = if text.len() > room { self.capped = true; &text[..text.floor_char_boundary(room)] } else { text };
        match file.write_all(kept.as_bytes()) {
            Ok(()) => self.written += kept.len() as u64,
            Err(error) => (self.failed, self.file) = (Some(error), None),
        }
    }

    /// The log's path once it holds everything it should, or why it doesn't.
    pub fn finish(mut self) -> Result<String, String> {
        let written = match (self.failed.take(), self.file.take()) {
            (Some(error), _) => Err(error),
            (None, Some(mut file)) => {
                let marker = if self.capped { format!("\n[Stampede kept the first {} MiB of output here; the result's outputTail holds its end.]\n", LOG_LIMIT / MIB) } else { String::new() };
                file.write_all(marker.as_bytes()).and_then(|()| file.into_inner().map_err(io::IntoInnerError::into_error)).and_then(|file| file.sync_all())
            }
            (None, None) => Err(io::Error::other("the log was closed early")),
        };
        match written {
            Ok(()) => Ok(self.path.to_string_lossy().into_owned()),
            Err(error) => {
                let _ = fs::remove_file(&self.path);
                Err(format!("Could not keep the full log: {error}."))
            }
        }
    }
}

/// Writes one job's returned files, refusing any name that would leave its folder.
struct Sink {
    root: PathBuf,
    min_free_gib: u64,
}

impl Sink {
    fn destination(&self, relative: &Path) -> io::Result<PathBuf> {
        if !contained(relative) { return Err(unsafe_entry(format!("{} leaves the results folder.", relative.display()))); }
        Ok(self.root.join(relative))
    }

    fn directory(&self, relative: &Path) -> io::Result<()> {
        let path = self.destination(relative)?;
        for parent in relative.ancestors().skip(1).filter(|parent| !parent.as_os_str().is_empty()).collect::<Vec<_>>().into_iter().rev() {
            match fs::create_dir(self.root.join(parent)) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists && fs::symlink_metadata(self.root.join(parent))?.is_dir() => {}
                result => result?,
            }
        }
        fs::create_dir(path)
    }

    fn ensure(&self, relative: &Path) -> io::Result<()> {
        match fs::symlink_metadata(self.destination(relative)?) {
            Ok(metadata) if metadata.is_dir() => Ok(()),
            _ => self.directory(relative),
        }
    }

    fn file(&self, relative: &Path, source: &mut impl Read, size: u64) -> io::Result<()> {
        let path = self.destination(relative)?;
        if let Some(parent) = relative.parent().filter(|parent| !parent.as_os_str().is_empty()) && !self.root.join(parent).is_dir() {
            self.directory(parent)?;
        }
        crate::storage::ensure_space(&self.root, size, self.min_free_gib)?;
        let mut file = File::options().write(true).create_new(true).open(path)?;
        let copied = io::copy(&mut source.take(size + 1), &mut file)?;
        if copied != size { return Err(io::Error::new(io::ErrorKind::Interrupted, format!("{} changed while Stampede copied it.", relative.display()))); }
        file.sync_all()
    }
}

fn unsafe_entry(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn open(path: &Path, seen: &fs::Metadata) -> io::Result<File> {
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags((nix::fcntl::OFlag::O_NOFOLLOW | nix::fcntl::OFlag::O_NONBLOCK).bits());
    }
    let file = options.open(path)?;
    let opened = file.metadata()?;
    if !opened.is_file() || !same(&opened, seen) { return Err(io::Error::new(io::ErrorKind::Interrupted, "it was replaced while Stampede copied it")); }
    Ok(file)
}

#[cfg(unix)]
fn same(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

#[cfg(not(unix))]
fn same(_: &fs::Metadata, _: &fs::Metadata) -> bool { true }

/// Copies each requested path from a job's private source copy into `folder/files`, whatever the command's exit.
pub fn collect(source: &Path, folder: &Path, requests: &[(String, PathBuf)], limits: Limits, min_free_gib: u64) -> Vec<Returned> {
    let sink = Sink { root: folder.join("files"), min_free_gib };
    let prepared = if requests.is_empty() { Ok(()) } else { fs::create_dir(&sink.root) };
    let mut left = limits;
    requests.iter().map(|(requested, relative)| {
        let returned = |local: Option<String>, absent, error| Returned { requested: requested.clone(), local, absent, error };
        if let Err(error) = &prepared { return returned(None, false, Some(format!("Could not create the results folder: {error}."))); }
        match copy(source, relative, &sink, &mut left, limits) {
            Ok(true) => returned(Some(sink.root.join(relative).to_string_lossy().into_owned()), false, None),
            Ok(false) => returned(None, true, None),
            Err(error) => returned(None, false, Some(discard(&sink.root, relative, error.to_string()))),
        }
    }).collect()
}

/// Removes an output's partial copy, adding to `message` if that fails too.
fn discard(root: &Path, relative: &Path, mut message: String) -> String {
    let partial = root.join(relative);
    let removed = match fs::symlink_metadata(&partial) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(&partial),
        Ok(_) => fs::remove_file(&partial),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    };
    if let Err(cleanup) = removed { message.push_str(&format!(" Stampede also couldn't remove the partial copy at {}: {cleanup}.", partial.display())); }
    message
}

/// Unpacks the archive a destination returned into `folder/files`, accepting only files and directories under the outputs it reported as sent.
pub fn unpack(archive: &Path, folder: &Path, requests: &[(String, PathBuf)], verdicts: &[Verdict], missing: &str, limits: Limits, min_free_gib: u64) -> Vec<Returned> {
    let sink = Sink { root: folder.join("files"), min_free_gib };
    let sent: Vec<bool> = (0..requests.len()).map(|index| matches!(verdicts.get(index), Some(Verdict::Ok))).collect();
    let mut errors: Vec<Option<String>> = (0..requests.len()).map(|index| match verdicts.get(index) {
        Some(Verdict::Ok | Verdict::Absent) => None,
        Some(Verdict::Refused(reason)) => Some(reason.clone()),
        None => Some(missing.to_owned()),
    }).collect();
    let mut seen = vec![false; requests.len()];
    if sent.contains(&true) {
        let unpacked = fs::create_dir(&sink.root).map_err(|error| io::Error::new(error.kind(), format!("Could not create the results folder: {error}.")))
            .and_then(|()| extract(archive, &sink, requests, &sent, &mut errors, &mut seen, limits));
        if let Err(error) = unpacked {
            for (index, error_slot) in errors.iter_mut().enumerate() {
                if sent[index] && error_slot.is_none() { *error_slot = Some(error.to_string()); }
            }
        }
    }
    requests.iter().enumerate().map(|(index, (requested, relative))| {
        let returned = |local: Option<String>, absent, error| Returned { requested: requested.clone(), local, absent, error };
        match errors[index].take() {
            Some(error) if sent[index] => returned(None, false, Some(discard(&sink.root, relative, error))),
            Some(error) => returned(None, false, Some(error)),
            None if !sent[index] => returned(None, true, None),
            None if seen[index] => returned(Some(sink.root.join(relative).to_string_lossy().into_owned()), false, None),
            None => returned(None, false, Some(missing.to_owned())),
        }
    }).collect()
}

fn extract(archive: &Path, sink: &Sink, requests: &[(String, PathBuf)], sent: &[bool], errors: &mut [Option<String>], seen: &mut [bool], limits: Limits) -> io::Result<()> {
    let mut archive = tar::Archive::new(io::BufReader::new(File::open(archive)?));
    let mut left = limits;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let raw = entry.path()?.into_owned();
        let relative: PathBuf = raw.components().filter(|component| !matches!(component, Component::CurDir)).collect();
        let index = contained(&relative).then(|| requests.iter().position(|(_, path)| relative.starts_with(path))).flatten().filter(|index| sent[*index]);
        let Some(index) = index else {
            return Err(unsafe_entry(format!("The returned files included {}, which Stampede didn't ask for, so it kept none of them.", raw.display())));
        };
        if errors[index].is_some() { continue; }
        seen[index] = true;
        let over = || io::Error::new(io::ErrorKind::FileTooLarge, format!("{} is over the {} MiB and {}-entry limit for a job's outputs.", requests[index].0, limits.bytes / MIB, limits.entries));
        let kind = entry.header().entry_type();
        let size = entry.size();
        let written = left.entries.checked_sub(1).ok_or_else(over).and_then(|entries| {
            left.entries = entries;
            match kind {
                tar::EntryType::Directory => sink.ensure(&relative).map_err(|error| write_error(&relative, error)),
                tar::EntryType::Regular | tar::EntryType::Continuous => {
                    left.bytes = left.bytes.checked_sub(size).ok_or_else(over)?;
                    sink.file(&relative, &mut entry, size).map_err(|error| write_error(&relative, error))
                }
                _ => Err(unsafe_entry(format!("{} is a link or special file, which Compute doesn't return.", relative.display()))),
            }
        });
        if let Err(error) = written { errors[index] = Some(error.to_string()); }
    }
    Ok(())
}

/// Copies one requested path, returning whether it existed.
fn copy(source: &Path, requested: &Path, sink: &Sink, left: &mut Limits, limits: Limits) -> io::Result<bool> {
    let over = || io::Error::new(io::ErrorKind::FileTooLarge, format!("{} is over the {} MiB and {}-entry limit for a job's outputs.", requested.display(), limits.bytes / MIB, limits.entries));
    let link = |path: &Path| unsafe_entry(format!("{} is a link, which Compute doesn't follow or return.", path.display()));
    for parent in requested.ancestors().skip(1).filter(|parent| !parent.as_os_str().is_empty()).collect::<Vec<_>>().into_iter().rev() {
        match fs::symlink_metadata(source.join(parent)) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(metadata) if metadata.is_symlink() => return Err(link(parent)),
            Ok(_) => return Ok(false),
            Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => return Ok(false),
            Err(error) => return Err(read_error(parent, error)),
        }
    }
    let mut pending = vec![requested.to_owned()];
    let mut first = true;
    while let Some(relative) = pending.pop() {
        let path = source.join(&relative);
        let metadata = match fs::symlink_metadata(&path) {
            Err(error) if first && matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => return Ok(false),
            result => result.map_err(|error| read_error(&relative, error))?,
        };
        first = false;
        left.entries = left.entries.checked_sub(1).ok_or_else(over)?;
        if metadata.is_symlink() { return Err(link(&relative)); }
        if metadata.is_dir() {
            sink.directory(&relative).map_err(|error| write_error(&relative, error))?;
            let mut names = fs::read_dir(&path).and_then(|entries| entries.map(|entry| entry.map(|entry| entry.file_name())).collect::<io::Result<Vec<_>>>())
                .map_err(|error| read_error(&relative, error))?;
            names.sort_by(|a, b| b.cmp(a));
            pending.extend(names.into_iter().map(|name| relative.join(name)));
        } else if metadata.is_file() {
            left.bytes = left.bytes.checked_sub(metadata.len()).ok_or_else(over)?;
            let mut file = open(&path, &metadata).map_err(|error| read_error(&relative, error))?;
            sink.file(&relative, &mut file, metadata.len()).map_err(|error| write_error(&relative, error))?;
        } else {
            return Err(unsafe_entry(format!("{} is neither a file nor a directory.", relative.display())));
        }
    }
    Ok(true)
}

fn read_error(path: &Path, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("Could not read {}: {error}.", path.display()))
}

fn write_error(path: &Path, error: io::Error) -> io::Error {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::InvalidInput | io::ErrorKind::Interrupted => error,
        _ => io::Error::new(error.kind(), format!("Could not save {}: {error}.", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_absent_output_differs_from_one_over_the_limit() {
        let root = tempfile::tempdir().unwrap();
        let (source, folder) = (root.path().join("source"), root.path().join("results"));
        fs::create_dir_all(source.join("report/data")).unwrap();
        fs::write(source.join("report/data/trace.zip"), [0u8; 64]).unwrap();
        fs::write(source.join("small.png"), [1u8; 8]).unwrap();
        fs::create_dir(&folder).unwrap();
        let requests = requests(&["missing.png".to_owned(), "report/".to_owned(), "small.png".to_owned()]).unwrap();
        let returned = collect(&source, &folder, &requests, Limits { bytes: 32, entries: 10 }, 0);
        let returned = serde_json::to_value(returned).unwrap();
        assert_eq!(returned[0], serde_json::json!({ "requested": "missing.png", "absent": true }));
        assert!(returned[1]["error"].as_str().unwrap().contains("report is over the"), "{returned}");
        assert!(!folder.join("files/report").exists());
        assert_eq!(fs::read(returned[2]["local"].as_str().unwrap()).unwrap(), [1u8; 8]);
    }
}
