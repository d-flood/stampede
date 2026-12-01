use std::{fmt::Display, fs, io, os::windows::{ffi::OsStrExt, io::{AsRawHandle, FromRawHandle, OwnedHandle}}, path::{Path, PathBuf}, process::Command, ptr, time::{Duration, Instant}};
use windows_sys::Win32::{
    Foundation::{ERROR_ACCESS_DENIED, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        Environment::GetCommandLineW,
        Threading::{CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS, CreateProcessW, GetExitCodeProcess, INFINITE, PROCESS_INFORMATION, STARTUPINFOW, TerminateProcess, WaitForSingleObject},
    },
};

pub fn executable() -> io::Result<PathBuf> { std::env::current_exe() }
pub fn pids() -> Vec<u32> { Vec::new() }
pub fn parents() -> Vec<(u32, u32)> { Vec::new() }
pub fn children(_: u32) -> Vec<u32> { Vec::new() }
pub fn arguments(_: u32) -> Option<Vec<u8>> { None }
pub fn cwd(_: u32) -> Option<PathBuf> { None }
pub fn environment(_: u32) -> Vec<Vec<u8>> { Vec::new() }
pub fn started(pid: u32) -> Option<String> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::{FILETIME, STILL_ACTIVE},
        System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, GetExitCodeProcess},
    };
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() { return None; }
        let _process = OwnedHandle::from_raw_handle(process);
        let mut code = 0;
        if GetExitCodeProcess(process, &mut code) == 0 || code != STILL_ACTIVE as u32 { return None; }
        let (mut created, mut exited, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        if GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) == 0 { return None; }
        Some(((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime)).to_string())
    }
}
pub(crate) fn adopt_orphans() {}
pub(crate) fn reap(_: Option<u32>) {}

fn unsupported() -> io::Error { crate::windows_unsupported("Process control") }

pub(crate) enum Detach { Background, Wait }
pub(crate) fn detach<A, T, E: From<io::Error> + Display>(
    mode: Detach, args: A, prepare: fn(A) -> Result<T, E>, run: fn(T) -> Result<i32, E>,
) -> Result<i32, E> {
    const READY: &str = "STAMPEDE_HOLDER_READY";
    if let Some(ready) = std::env::var_os(READY) {
        // Do not pass the one-shot handshake to the shell.
        unsafe { std::env::remove_var(READY); }
        let ready = PathBuf::from(ready);
        let prepared = prepare(args);
        let result = match &prepared {
            Ok(_) => String::new(),
            Err(error) => error.to_string(),
        };
        let tmp = ready.with_extension("tmp");
        fs::write(&tmp, result)?;
        fs::rename(tmp, ready)?;
        return run(prepared?);
    }
    let directory = tempfile::tempdir()?;
    let ready = directory.path().join("ready");
    unsafe { std::env::set_var(READY, &ready); }
    let child = spawn_detached();
    unsafe { std::env::remove_var(READY); }
    let child = child?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let status = child_status(&child, 10)?;
        match fs::read_to_string(&ready) {
            Ok(reason) if !reason.is_empty() => return Err(io::Error::other(reason).into()),
            Ok(_) => return Ok(match mode {
                Detach::Background => 0,
                Detach::Wait => child_status(&child, INFINITE)?.unwrap_or(1),
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        if let Some(code) = status {
            return Err(io::Error::other(format!("holder exited before becoming ready: exit code {code}")).into());
        }
        if Instant::now() >= deadline {
            if unsafe { TerminateProcess(child.as_raw_handle(), 1) } != 0 {
                let _ = child_status(&child, INFINITE);
            }
            return Err(io::Error::new(io::ErrorKind::TimedOut, "holder did not become ready").into());
        }
    }
}

fn spawn_detached() -> io::Result<OwnedHandle> {
    let exe: Vec<u16> = executable()?.as_os_str().encode_wide().chain([0]).collect();
    let startup = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut process = PROCESS_INFORMATION::default();
    let flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
    // Reuse the original command line without re-quoting it, and inherit no handles.
    let mut spawn = |flags| unsafe {
        let original = GetCommandLineW();
        let len = (0..).take_while(|&i| *original.add(i) != 0).count();
        let mut command = std::slice::from_raw_parts(original, len + 1).to_vec();
        if CreateProcessW(exe.as_ptr(), command.as_mut_ptr(), ptr::null(), ptr::null(),
            0, flags, ptr::null(), ptr::null(), &startup, &mut process) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let _thread = OwnedHandle::from_raw_handle(process.hThread);
        Ok(OwnedHandle::from_raw_handle(process.hProcess))
    };
    match spawn(flags | CREATE_BREAKAWAY_FROM_JOB) {
        Err(error) if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => spawn(flags),
        result => result,
    }
}

fn child_status(child: &OwnedHandle, wait: u32) -> io::Result<Option<i32>> {
    unsafe {
        match WaitForSingleObject(child.as_raw_handle(), wait) {
            WAIT_TIMEOUT => Ok(None),
            WAIT_OBJECT_0 => {
                let mut code = 0;
                if GetExitCodeProcess(child.as_raw_handle(), &mut code) == 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(Some(code as i32))
            }
            _ => Err(io::Error::last_os_error()),
        }
    }
}
pub(crate) enum Group { Independent, WithoutTerminal }
pub(crate) fn spawn_grouped(_: &mut Command, _: Group) -> io::Result<std::process::Child> { Err(unsupported()) }
pub(crate) fn spawn_grouped_async(_: &mut tokio::process::Command, _: Group) -> io::Result<tokio::process::Child> { Err(unsupported()) }
pub(crate) async fn end_group(_: &mut tokio::process::Child, _: Option<u32>, _: Duration) {}
pub(crate) enum DescendantKind { Terminal, Agent }
#[derive(Default)]
pub(crate) struct DescendantShutdown;
impl DescendantShutdown {
    pub(crate) fn begin(&mut self, _: DescendantKind, _: Duration) {}
    pub(crate) fn closing(&self) -> bool { false }
    pub(crate) fn alive(&self) -> bool { false }
    pub(crate) fn remaining(&self) -> bool { false }
}
pub(crate) fn lower_priority() {}
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Holder {
    pub(crate) chat: bool,
    pub(crate) id: String,
}
pub(crate) fn holders(_: &Path) -> Vec<Holder> { Vec::new() }
pub(crate) fn end_holders(_: &[Holder], _: Duration) {}
