use std::{fs, os::windows::{fs::{MetadataExt, OpenOptionsExt}, io::AsRawHandle}, path::Path};
use windows_sys::Win32::Storage::FileSystem::{FILE_BASIC_INFO, FILE_READ_ATTRIBUTES, FileBasicInfo, GetFileInformationByHandleEx};

pub(super) fn fingerprint(path: &Path, metadata: &fs::Metadata) -> String {
    let changed = fs::OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES).open(path).ok().and_then(|file| {
        let mut info = FILE_BASIC_INFO::default();
        let ok = unsafe { GetFileInformationByHandleEx(file.as_raw_handle(), FileBasicInfo, (&mut info as *mut FILE_BASIC_INFO).cast(), size_of::<FILE_BASIC_INFO>() as u32) };
        (ok != 0).then_some(info.ChangeTime)
    });
    format!("{}:{}:{}:{changed:?}", metadata.file_size(), metadata.last_write_time(), metadata.creation_time())
}

pub(super) fn identity(path: &Path) -> std::io::Result<String> {
    use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, GetFileInformationByHandle};
    let file = fs::OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 { return Err(std::io::Error::last_os_error()); }
    Ok(format!("{}:{}:{}:{}", info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow, file.metadata()?.creation_time()))
}
