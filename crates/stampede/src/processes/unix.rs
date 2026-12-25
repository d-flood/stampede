use std::{
    collections::HashMap,
    io,
    os::unix::{ffi::OsStrExt, process::CommandExt},
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

use nix::{
    sys::{
        signal::{Signal, kill, killpg},
        wait::{WaitStatus, waitpid},
    },
    unistd::{ForkResult, Pid, fork, setsid},
};

use super::{arguments, parents, pids, started};

pub(crate) enum Detach {
    Background,
    Wait,
}

/// Call at program entry, before starting threads. Both callbacks can run from a fresh process start.
pub(crate) fn detach<A, T, E: From<io::Error>>(
    mode: Detach,
    args: A,
    prepare: fn(A) -> Result<T, E>,
    run: fn(T) -> Result<i32, E>,
) -> Result<i32, E> {
    let prepared = prepare(args)?;
    // SAFETY: call at program entry, before starting threads.
    match unsafe { fork() }.map_err(io::Error::from)? {
        ForkResult::Parent { child } => match mode {
            Detach::Background => std::process::exit(0),
            Detach::Wait => Ok(match waitpid(child, None) {
                Ok(WaitStatus::Exited(_, code)) => code,
                _ => 1,
            }),
        },
        ForkResult::Child => {
            let session = setsid();
            if matches!(mode, Detach::Background) {
                session.map_err(io::Error::from)?;
            }
            run(prepared)
        }
    }
}

pub(crate) enum Group {
    Independent,
    WithoutTerminal,
}

fn group(command: &mut Command, group: Group) {
    match group {
        Group::Independent => { command.process_group(0); }
        // Without a controlling terminal, ssh cannot wait on a passphrase or host key prompt.
        Group::WithoutTerminal => unsafe {
            command.pre_exec(|| setsid().map(drop).map_err(io::Error::from));
        },
    }
}

pub(crate) fn spawn_agent(command: &mut Command) -> io::Result<(std::process::Child, DescendantShutdown)> {
    group(command, Group::Independent);
    Ok((command.spawn()?, DescendantShutdown::default()))
}

pub(crate) fn spawn_grouped_async(command: &mut tokio::process::Command, mode: Group) -> io::Result<tokio::process::Child> {
    group(command.as_std_mut(), mode);
    command.spawn()
}

pub(crate) async fn end_group(child: &mut tokio::process::Child, pid: Option<u32>, grace: Duration) {
    let group = pid.map(|pid| Pid::from_raw(pid as i32));
    for signal in [Signal::SIGTERM, Signal::SIGKILL] {
        if let Some(group) = group { let _ = killpg(group, signal); }
        if tokio::time::timeout(grace, child.wait()).await.is_ok() { break; }
    }
}

/// Kills whatever remains of a process group this Host started, then reports whether none of it remains.
pub(crate) async fn end_remaining(group: u32, grace: Duration) -> bool {
    let group = Pid::from_raw(group as i32);
    let _ = killpg(group, Signal::SIGKILL);
    let deadline = Instant::now() + grace;
    while killpg(group, None) != Err(nix::errno::Errno::ESRCH) {
        if Instant::now() >= deadline { return false; }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    true
}

/// Whether a process group recorded before a restart can still be this Host's: no process may take its id while a member lives.
pub(crate) fn owned_group(leader: u32, started_at: &str) -> bool {
    started(leader).is_none_or(|now| now == started_at)
}

fn signal_descendants(signal: Option<Signal>) -> bool {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for (pid, parent) in parents() {
        children.entry(parent).or_default().push(pid);
    }
    let mut parents = vec![std::process::id()];
    let mut found = false;
    while let Some(parent) = parents.pop() {
        for &pid in children.get(&parent).into_iter().flatten() {
            let _ = kill(Pid::from_raw(pid as i32), signal);
            parents.push(pid);
            found = true;
        }
    }
    found
}

pub(crate) enum DescendantKind {
    Terminal,
    Agent,
}

#[derive(Default)]
pub(crate) struct DescendantShutdown {
    deadline: Option<Instant>,
}

impl DescendantShutdown {
    pub(crate) fn begin(&mut self, kind: DescendantKind, grace: Duration) {
        signal_descendants(Some(match kind {
            DescendantKind::Terminal => Signal::SIGHUP,
            DescendantKind::Agent => Signal::SIGTERM,
        }));
        self.deadline.get_or_insert_with(|| Instant::now() + grace);
    }

    pub(crate) fn closing(&self) -> bool {
        self.deadline.is_some()
    }

    pub(crate) fn alive(&self) -> bool {
        signal_descendants(None)
    }

    pub(crate) fn remaining(&self) -> bool {
        self.deadline.is_some_and(|deadline| {
            signal_descendants((Instant::now() >= deadline).then_some(Signal::SIGKILL))
        })
    }
}

pub(crate) fn foreground(pty: &dyn portable_pty::MasterPty) -> Option<i32> {
    pty.process_group_leader()
}

pub(crate) fn lower_priority() {
    unsafe { nix::libc::nice(10); }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Holder {
    pid: u32,
    started: String,
    pub(crate) chat: bool,
    pub(crate) id: String,
}

pub(crate) fn holders(data_dir: &Path) -> Vec<Holder> {
    let data_dir = data_dir.as_os_str().as_bytes();
    pids().into_iter().filter_map(|pid| {
        let cmdline = arguments(pid)?;
        let args: Vec<&[u8]> = cmdline.split(|byte| *byte == 0).collect();
        let chat = match *args.get(1)? {
            b"hold" => false,
            b"hold-chat" => true,
            _ => return None,
        };
        let value = |flag: &[u8]| args.windows(2).find(|pair| pair[0] == flag).map(|pair| pair[1]);
        if value(b"--data-dir") != Some(data_dir) {
            return None;
        }
        let id = String::from_utf8(value(b"--id")?.to_vec()).ok()?;
        Some(Holder { pid, started: started(pid)?, chat, id })
    }).collect()
}

pub(crate) fn end_holders(holders: &[Holder], grace: Duration) {
    let pids: Vec<u32> = holders.iter().filter(|holder| started(holder.pid).as_ref() == Some(&holder.started)).map(|holder| holder.pid).collect();
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for (pid, parent) in parents() {
        children.entry(parent).or_default().push(pid);
    }
    let mut found = pids.clone();
    let mut index = 0;
    while let Some(&parent) = found.get(index) {
        found.extend(children.get(&parent).into_iter().flatten());
        index += 1;
    }
    // Spares this updater, which descends from the holder of a Terminal it was typed in.
    for pid in found.into_iter().filter(|pid| *pid != std::process::id()) {
        let _ = kill(Pid::from_raw(pid as i32), Signal::SIGKILL);
    }
    let deadline = Instant::now() + grace;
    while pids.iter().any(|pid| started(*pid).is_some()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
}
