use std::{io, os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle}, process::Stdio, ptr};
use tokio::process::{Child, Command};
use windows_sys::Win32::System::{
    JobObjects::{AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, SetInformationJobObject},
    Threading::CREATE_NO_WINDOW,
};
use super::{Failure, upstream};

pub(super) fn spawn_serve(port: u16) -> Result<(Child, Option<OwnedHandle>), Failure> {
    let job = unsafe {
        let handle = CreateJobObjectW(ptr::null(), ptr::null());
        if handle.is_null() { return Err(upstream(io::Error::last_os_error())); }
        let job = OwnedHandle::from_raw_handle(handle);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(job.as_raw_handle(), JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(), size_of_val(&limits) as u32) == 0 {
            return Err(upstream(io::Error::last_os_error()));
        }
        job
    };
    let mut command = Command::new(crate::programs::resolve("tailscale", None));
    let child = command.args(["serve", "--yes", &format!("--https={port}"), &format!("http://127.0.0.1:{port}")])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW).kill_on_drop(true).spawn().map_err(upstream)?;
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.raw_handle().ok_or_else(|| upstream("Tailscale exited"))?) } == 0 {
        return Err(upstream(io::Error::last_os_error()));
    }
    Ok((child, Some(job)))
}
