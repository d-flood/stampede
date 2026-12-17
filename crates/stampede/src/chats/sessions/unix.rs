use std::{fs, os::unix::fs::MetadataExt};

pub(super) fn fingerprint(_: &std::path::Path, metadata: &fs::Metadata) -> String {
    format!("{}:{}:{}:{}:{}:{}", metadata.len(), metadata.mtime(), metadata.mtime_nsec(), metadata.ino(), metadata.ctime(), metadata.ctime_nsec())
}

pub(super) fn identity(path: &std::path::Path) -> std::io::Result<String> {
    let metadata = fs::metadata(path)?;
    let created = metadata.created().ok().and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos());
    Ok(format!("{}:{}:{created:?}", metadata.dev(), metadata.ino()))
}
