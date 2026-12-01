use std::{fs, io, os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle}, path::Path, ptr};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, FILE_STANDARD_INFO, FileStandardInfo,
    GetDiskFreeSpaceExW, GetFileInformationByHandleEx,
};

pub(super) fn free_space(path: &Path) -> io::Result<u64> {
    let path = std::path::absolute(path)?;
    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut available = 0;
    if unsafe { GetDiskFreeSpaceExW(name.as_ptr(), &mut available, ptr::null_mut(), ptr::null_mut()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(available)
}

pub(super) fn disk_usage(path: &Path, _: &fs::Metadata) -> io::Result<u64> {
    let file = fs::OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(path)?;
    let mut info = FILE_STANDARD_INFO::default();
    if unsafe { GetFileInformationByHandleEx(file.as_raw_handle(), FileStandardInfo, (&mut info as *mut FILE_STANDARD_INFO).cast(), size_of::<FILE_STANDARD_INFO>() as u32) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info.AllocationSize.max(0) as u64)
}
