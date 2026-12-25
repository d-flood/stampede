use std::{fmt::Display, fs, io, os::windows::{ffi::OsStrExt, io::{AsRawHandle, FromRawHandle, OwnedHandle}}, path::{Path, PathBuf}, process::{Command, Output}, ops::{Deref, DerefMut}, os::windows::process::CommandExt, ptr, sync::{OnceLock, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant}};
use windows_sys::Win32::{
    Foundation::{ERROR_ACCESS_DENIED, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT, HANDLE},
    System::{
        Environment::GetCommandLineW,
        Console::{CTRL_C_EVENT, CTRL_BREAK_EVENT, GenerateConsoleCtrlEvent, GetConsoleProcessList, SetConsoleCtrlHandler},
        Diagnostics::ToolHelp::*,
        JobObjects::*,
        SystemServices::{JOB_OBJECT_ASSIGN_PROCESS, JOB_OBJECT_TERMINATE},
        Threading::{CREATE_SUSPENDED, CREATE_NO_WINDOW, GetCurrentProcess, OpenThread, ResumeThread, THREAD_SUSPEND_RESUME, CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS, CreateProcessW, GetExitCodeProcess, INFINITE, PROCESS_INFORMATION, STARTUPINFOW, TerminateProcess, WaitForSingleObject},
    },
};

pub fn executable() -> io::Result<PathBuf> { std::env::current_exe() }
fn snapshot(flags: u32) -> io::Result<OwnedHandle> {
    unsafe {
        let handle = CreateToolhelp32Snapshot(flags, 0);
        if handle == INVALID_HANDLE_VALUE { return Err(io::Error::last_os_error()); }
        Ok(OwnedHandle::from_raw_handle(handle))
    }
}

fn table() -> Vec<PROCESSENTRY32W> {
    let Ok(snapshot) = snapshot(TH32CS_SNAPPROCESS) else { return Vec::new() };
    let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    let mut entries = Vec::new();
    unsafe {
        if Process32FirstW(snapshot.as_raw_handle(), &mut entry) != 0 {
            loop {
                entries.push(entry);
                if Process32NextW(snapshot.as_raw_handle(), &mut entry) == 0 { break; }
            }
        }
    }
    entries
}

fn name(entry: &PROCESSENTRY32W) -> String {
    let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
    String::from_utf16_lossy(&entry.szExeFile[..len])
}

pub fn pids() -> Vec<u32> { table().iter().map(|entry| entry.th32ProcessID).collect() }
pub fn parents() -> Vec<(u32, u32)> {
    table().iter().map(|entry| (entry.th32ProcessID, entry.th32ParentProcessID)).collect()
}
pub fn children(pid: u32) -> Vec<u32> {
    table().iter().filter(|entry| entry.th32ParentProcessID == pid).map(|entry| entry.th32ProcessID).collect()
}
pub fn command(pid: u32) -> Option<String> {
    table().iter().find(|entry| entry.th32ProcessID == pid).map(name)
}

pub(crate) fn terminal_status(launcher: u32) -> (Option<i32>, Option<i32>, Vec<String>) {
    let entries = table();
    let Some(launched) = started(launcher) else { return (None, None, Vec::new()) };
    // Windows reuses PIDs, so an older process may name the launcher's as its long-gone parent's.
    let Some((shell_started, shell)) = entries.iter().filter(|entry| entry.th32ParentProcessID == launcher)
        .filter_map(|entry| Some((started(entry.th32ProcessID)?, entry.th32ProcessID)))
        .find(|(created, _)| *created >= launched)
    else {
        return (None, None, Vec::new());
    };
    let mut running: Vec<_> = entries.iter().filter(|entry| entry.th32ParentProcessID == shell)
        .filter_map(|entry| {
            let created = started(entry.th32ProcessID)?;
            (created >= shell_started).then_some((created, entry))
        }).collect();
    running.sort_by(|a, b| a.0.cmp(&b.0));
    let foreground = running.last().map_or(shell, |(_, entry)| entry.th32ProcessID);
    (Some(shell as i32), Some(foreground as i32), running.iter().map(|(_, entry)| name(entry)).collect())
}

pub(crate) fn terminal_cwd(pwd: &[u8]) -> Option<PathBuf> {
    let pwd = std::str::from_utf8(pwd).ok()?;
    let path = reqwest::Url::parse(pwd).ok().and_then(|mut url| {
        // Shells report file://HOSTNAME/C:/..., which to_file_path reads as a UNC share on HOSTNAME.
        let drive = url.path().as_bytes();
        if drive.len() >= 3 && drive[0] == b'/' && drive[1].is_ascii_alphabetic() && drive[2] == b':' {
            url.set_host(None).ok()?;
        }
        url.to_file_path().ok()
    }).unwrap_or_else(|| PathBuf::from(pwd));
    path.is_absolute().then_some(path)
}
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
    let child = spawn_detached(matches!(mode, Detach::Wait));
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

fn spawn_detached(wait: bool) -> io::Result<OwnedHandle> {
    if wait {
        use std::{os::windows::io::IntoRawHandle, process::Stdio};
        let mut command = Command::new(executable()?);
        command.args(std::env::args_os().skip(1)).stdin(Stdio::null())
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB);
        let child = match command.spawn() {
            Err(error) if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => {
                command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP).spawn()?
            }
            result => result?,
        };
        return Ok(unsafe { OwnedHandle::from_raw_handle(child.into_raw_handle()) });
    }
    let command = unsafe {
        let original = GetCommandLineW();
        let len = (0..).take_while(|&i| *original.add(i) != 0).count();
        std::slice::from_raw_parts(original, len)
    };
    create_detached(&executable()?, command)
}

pub(crate) fn create_detached(program: &Path, command_line: &[u16]) -> io::Result<OwnedHandle> {
    let exe: Vec<u16> = program.as_os_str().encode_wide().chain([0]).collect();
    let startup = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut process = PROCESS_INFORMATION::default();
    let flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
    // Inherited pipes would keep callers waiting for EOF until the detached process exits.
    let mut spawn = |flags| unsafe {
        let mut command = command_line.to_vec();
        command.push(0);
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
pub(crate) struct Job(OwnedHandle);

fn wide(text: &str) -> Vec<u16> { text.encode_utf16().chain([0]).collect() }

impl Job {
    fn new(name: Option<&str>) -> io::Result<Self> {
        let name = name.map(wide);
        unsafe {
            let handle = CreateJobObjectW(ptr::null(), name.as_ref().map_or(ptr::null(), |name| name.as_ptr()));
            if handle.is_null() { return Err(io::Error::last_os_error()); }
            let job = Self(OwnedHandle::from_raw_handle(handle));
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            // Lets stampede update, which asks to break away, outlive the server it restarts.
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
            if SetInformationJobObject(handle, JobObjectExtendedLimitInformation, (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(), size_of_val(&limits) as u32) == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }
    }

    fn assign(&self, process: HANDLE) -> io::Result<()> {
        if unsafe { AssignProcessToJobObject(self.0.as_raw_handle(), process) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn terminate(&self) {
        unsafe { TerminateJobObject(self.0.as_raw_handle(), 1); }
    }

    fn alive(&self) -> bool {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        unsafe {
            QueryInformationJobObject(self.0.as_raw_handle(), JobObjectBasicAccountingInformation, (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(), size_of_val(&info) as u32, ptr::null_mut()) == 0 || info.ActiveProcesses != 0
        }
    }

    pub(crate) fn terminal(args: &[String]) -> io::Result<(Self, portable_pty::CommandBuilder)> {
        let name = format!("Stampede-{}", uuid::Uuid::new_v4());
        let job = Self::new(Some(&name))?;
        let mut command = portable_pty::CommandBuilder::new(executable()?);
        command.args(["terminal-shell", &name, "--"]);
        command.args(args);
        Ok((job, command))
    }
}

// Reopen the job by name: a held handle would keep it, and its kill-on-close, alive past the holder.
static SHELL_JOB: OnceLock<Vec<u16>> = OnceLock::new();
static SHELL_ATTACHED: AtomicBool = AtomicBool::new(false);

// The launcher joins the job before starting the shell; portable-pty cannot spawn suspended.
pub fn terminal_shell(name: &str, args: &[String]) -> io::Result<i32> {
    unsafe {
        let handle = OpenJobObjectW(JOB_OBJECT_ASSIGN_PROCESS, 0, wide(name).as_ptr());
        if handle.is_null() { return Err(io::Error::last_os_error()); }
        let job = Job(OwnedHandle::from_raw_handle(handle));
        job.assign(GetCurrentProcess())?;
        drop(job);
        let _ = SHELL_JOB.set(wide(name));
        SetConsoleCtrlHandler(Some(shell_control), 1);
    }
    let mut child = Command::new(&args[0]).args(&args[1..]).spawn()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !attached(child.id()) && child.try_wait()?.is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    SHELL_ATTACHED.store(true, Ordering::Relaxed);
    let status = child.wait()?;
    Ok(status.code().unwrap_or(1))
}

unsafe extern "system" fn shell_control(event: u32) -> i32 {
    if matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT) { return 1; }
    // A shell that has not attached yet misses the console's close and would outlive its Terminal.
    if !SHELL_ATTACHED.load(Ordering::Relaxed) && let Some(name) = SHELL_JOB.get() {
        let job = unsafe { OpenJobObjectW(JOB_OBJECT_TERMINATE, 0, name.as_ptr()) };
        if !job.is_null() { Job(unsafe { OwnedHandle::from_raw_handle(job) }).terminate(); }
    }
    0
}

fn attached(pid: u32) -> bool {
    let mut list = [0u32; 64];
    let count = unsafe { GetConsoleProcessList(list.as_mut_ptr(), list.len() as u32) } as usize;
    match list.get(..count) {
        Some([]) | None => true,
        Some(list) => list.contains(&pid),
    }
}

pub(crate) enum Group { Independent, WithoutTerminal }

pub(crate) struct Grouped<C> {
    child: C,
    job: Job,
}

impl<C> Deref for Grouped<C> {
    type Target = C;
    fn deref(&self) -> &C { &self.child }
}

impl<C> DerefMut for Grouped<C> {
    fn deref_mut(&mut self) -> &mut C { &mut self.child }
}

impl<C> Grouped<C> {
    pub(crate) fn into_parts(self) -> (C, Job) { (self.child, self.job) }
}

impl Grouped<tokio::process::Child> {
    pub(crate) async fn wait_with_output(self) -> io::Result<Output> {
        let Self { child, job } = self;
        let result = child.wait_with_output().await;
        drop(job);
        result
    }
}

fn group(command: &mut Command, mode: Group) {
    command.creation_flags(CREATE_SUSPENDED | match mode {
        Group::Independent => CREATE_NEW_PROCESS_GROUP,
        Group::WithoutTerminal => CREATE_NO_WINDOW,
    });
}

fn resume(pid: u32) -> io::Result<()> {
    let snapshot = snapshot(TH32CS_SNAPTHREAD)?;
    let mut entry = THREADENTRY32 { dwSize: size_of::<THREADENTRY32>() as u32, ..Default::default() };
    unsafe {
        if Thread32First(snapshot.as_raw_handle(), &mut entry) != 0 {
            loop {
                if entry.th32OwnerProcessID == pid {
                    let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                    if thread.is_null() { return Err(io::Error::last_os_error()); }
                    let thread = OwnedHandle::from_raw_handle(thread);
                    if ResumeThread(thread.as_raw_handle()) == u32::MAX {
                        return Err(io::Error::last_os_error());
                    }
                    return Ok(());
                }
                if Thread32Next(snapshot.as_raw_handle(), &mut entry) == 0 { break; }
            }
        }
    }
    Err(io::Error::other("suspended process has no thread"))
}

// A detached holder has no console to share, so the Agent gets a windowless one of its own.
pub(crate) fn spawn_agent(command: &mut Command) -> io::Result<(std::process::Child, DescendantShutdown)> {
    let job = Job::new(None)?;
    group(command, Group::WithoutTerminal);
    let mut child = command.spawn()?;
    if let Err(error) = job.assign(child.as_raw_handle()).and_then(|_| resume(child.id())) {
        let _ = child.kill();
        return Err(error);
    }
    Ok((child, DescendantShutdown::with_job(job)))
}

pub(crate) fn spawn_grouped_async(command: &mut tokio::process::Command, mode: Group) -> io::Result<Grouped<tokio::process::Child>> {
    let job = Job::new(None)?;
    group(command.as_std_mut(), mode);
    let mut child = command.spawn()?;
    if let Err(error) = job.assign(child.raw_handle().unwrap()).and_then(|_| resume(child.id().unwrap())) {
        let _ = child.start_kill();
        return Err(error);
    }
    Ok(Grouped { child, job })
}

pub(crate) async fn end_group(child: &mut Grouped<tokio::process::Child>, pid: Option<u32>, grace: Duration) {
    if let Some(pid) = pid {
        unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, pid); }
    }
    let deadline = Instant::now() + grace;
    while child.job.alive() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    child.job.terminate();
    let _ = child.wait().await;
}

/// Ending or dropping a group's Job object already ended all of it.
pub(crate) async fn end_remaining(_: u32, _: Duration) -> bool { true }

/// A Host that stops closes its Job objects, which ends their processes.
pub(crate) fn owned_group(_: u32, _: &str) -> bool { false }

pub(crate) enum DescendantKind { Terminal, Agent }
#[derive(Default)]
pub(crate) struct DescendantShutdown {
    job: Option<Job>,
    deadline: Option<Instant>,
}
impl DescendantShutdown {
    pub(crate) fn with_job(job: Job) -> Self { Self { job: Some(job), deadline: None } }
    pub(crate) fn begin(&mut self, _: DescendantKind, grace: Duration) {
        self.deadline.get_or_insert_with(|| Instant::now() + grace);
    }
    pub(crate) fn closing(&self) -> bool { self.deadline.is_some() }
    pub(crate) fn alive(&self) -> bool { self.job.as_ref().is_some_and(Job::alive) }
    pub(crate) fn remaining(&self) -> bool {
        if self.deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            if let Some(job) = &self.job { job.terminate(); }
        }
        self.alive()
    }
}
pub(crate) fn lower_priority() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL); }
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Holder {
    pid: u32,
    started: String,
    pub(crate) chat: bool,
    pub(crate) id: String,
}

pub(crate) fn holders(data_dir: &Path) -> Vec<Holder> {
    [false, true].into_iter().flat_map(|chat| {
        let folder = data_dir.join(if chat { "chats" } else { "terminals" });
        fs::read_dir(folder).into_iter().flatten().flatten().filter_map(move |entry| {
            let path = entry.path();
            if path.extension()?.to_str()? != "json" { return None; }
            let id = path.file_stem()?.to_str()?.to_owned();
            let pid = crate::ipc::server_pid(&path.with_extension("sock")).ok()?;
            Some(Holder { pid, started: started(pid)?, chat, id })
        })
    }).collect()
}

pub(crate) fn end_holders(holders: &[Holder], grace: Duration) {
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, PROCESS_SYNCHRONIZE};
    let processes: Vec<_> = holders.iter().filter_map(|holder| unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, holder.pid);
        if handle.is_null() { return None; }
        let handle = OwnedHandle::from_raw_handle(handle);
        if started(holder.pid).as_ref() != Some(&holder.started) { return None; }
        TerminateProcess(handle.as_raw_handle(), 1);
        Some(handle)
    }).collect();
    let deadline = Instant::now() + grace;
    for process in processes {
        unsafe { WaitForSingleObject(process.as_raw_handle(), deadline.saturating_duration_since(Instant::now()).as_millis() as u32); }
    }
}
