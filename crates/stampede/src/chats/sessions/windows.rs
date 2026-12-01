use std::{fs, os::windows::fs::MetadataExt};

pub(super) fn fingerprint(metadata: &fs::Metadata) -> String {
    format!("{}:{}:{}", metadata.file_size(), metadata.last_write_time(), metadata.creation_time())
}
