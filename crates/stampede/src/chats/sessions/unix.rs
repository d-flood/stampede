use std::{fs, os::unix::fs::MetadataExt};

pub(super) fn fingerprint(_: &std::path::Path, metadata: &fs::Metadata) -> String {
    format!("{}:{}:{}:{}:{}:{}", metadata.len(), metadata.mtime(), metadata.mtime_nsec(), metadata.ino(), metadata.ctime(), metadata.ctime_nsec())
}
