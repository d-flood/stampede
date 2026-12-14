use super::*;
use std::process::Stdio;

pub(super) fn committed(root: &Path) -> HashMap<String, String> {
    if !root.ancestors().any(|dir| dir.join(".git").exists()) { return HashMap::new(); }
    let output = crate::git::command().current_dir(root)
        .args(["--no-replace-objects", "ls-tree", "-rz", "HEAD", "--", "."]).output();
    let Some(output) = output.ok().filter(|result| result.status.success()) else { return HashMap::new() };
    output.stdout.split(|byte| *byte == 0).filter_map(|line| {
        let (entry, path) = std::str::from_utf8(line).ok()?.split_once('\t')?;
        let blob = entry.strip_prefix("100644 blob ").or_else(|| entry.strip_prefix("100755 blob "))?;
        Some((path.to_owned(), blob.to_owned()))
    }).collect()
}

// Filters and line endings can make a clean checkout differ from its blob.
pub(super) fn matches(path: &Path, size: u64, blob: &str) -> io::Result<bool> {
    let prefix = format!("blob {size}\0");
    Ok(match blob.len() {
        40 => digest::<sha1::Sha1>(path, size, prefix.as_bytes())? == blob,
        64 => digest::<Sha256>(path, size, prefix.as_bytes())? == blob,
        _ => false,
    })
}

pub(super) fn materialize(root: &Path, dir: &Path, blob: &str, size: u64) -> io::Result<tempfile::TempPath> {
    if !matches!(blob.len(), 40 | 64) || !blob.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::Error::other("Invalid Snapshot blob."));
    }
    let file = tempfile::NamedTempFile::new_in(dir)?;
    let status = crate::git::command().current_dir(root).env("GIT_NO_LAZY_FETCH", "1")
        .args(["--no-replace-objects", "cat-file", "blob", blob])
        .stdout(file.reopen()?).stderr(Stdio::null()).status()?;
    if !status.success() || file.as_file().metadata()?.len() != size {
        return Err(io::Error::other("The Snapshot's Git object is unavailable."));
    }
    Ok(file.into_temp_path())
}
