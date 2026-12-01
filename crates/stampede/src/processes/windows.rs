use std::{fmt::Display, fs, io, os::windows::process::CommandExt, path::{Path, PathBuf}, process::{Command, Stdio}, thread, time::{Duration, Instant}};
use windows_sys::Win32::{Foundation::ERROR_ACCESS_DENIED, System::Threading::{CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS}};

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
    let mut command = Command::new(executable()?);
    let flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
    command.args(std::env::args_os().skip(1))
        .env(READY, &ready)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .creation_flags(flags | CREATE_BREAKAWAY_FROM_JOB);
    let mut child = match command.spawn() {
        Err(error) if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => {
            command.creation_flags(flags).spawn()?
        }
        result => result?,
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match fs::read_to_string(&ready) {
            Ok(reason) if !reason.is_empty() => return Err(io::Error::other(reason).into()),
            Ok(_) => return Ok(match mode {
                Detach::Background => 0,
                Detach::Wait => child.wait()?.code().unwrap_or(1),
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        if let Some(status) = child.try_wait()? {
            return Err(io::Error::other(format!("holder exited before becoming ready: {status}")).into());
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(io::ErrorKind::TimedOut, "holder did not become ready").into());
        }
        thread::sleep(Duration::from_millis(10));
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
