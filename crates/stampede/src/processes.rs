pub use platform::{arguments, children, cwd, environment, executable, parents, pids, started};

pub(crate) use platform::{adopt_orphans, reap};
#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub(crate) use unix::*;
#[cfg(windows)]
#[path = "processes/windows.rs"]
mod platform;
#[cfg(windows)]
pub(crate) use platform::{Job, end_remaining, owned_group, terminal_status, terminal_cwd, Detach, detach, create_detached, Group, spawn_agent, spawn_grouped_async, end_group, DescendantKind, DescendantShutdown, lower_priority, Holder, holders, end_holders};

#[cfg(target_os = "linux")]
#[path = "processes/linux.rs"]
mod platform;

#[cfg(target_os = "macos")]
#[path = "processes/macos.rs"]
mod platform;

/// The command line on Unix, or program name on Windows.
pub fn command(pid: u32) -> Option<String> {
    #[cfg(unix)]
    { Some(String::from_utf8_lossy(&platform::arguments(pid)?).replace('\0', " ")) }
    #[cfg(windows)]
    { platform::command(pid) }
}

#[cfg(windows)]
pub use platform::terminal_shell;

#[derive(clap::Args)]
pub struct EndHoldersArgs {
    #[arg(long, value_name = "DIR", default_value_os_t = crate::data_dir())]
    data_dir: std::path::PathBuf,
}

/// Ends every Terminal and Chat holder of the Host whose data directory is given, with their Agents.
pub fn end_all(args: EndHoldersArgs) {
    end_holders(&holders(&args.data_dir), std::time::Duration::from_secs(5));
}

#[cfg(unix)]
pub(crate) type AgentChild = tokio::process::Child;
#[cfg(windows)]
pub(crate) type AgentChild = platform::Grouped<tokio::process::Child>;

pub(crate) fn spawn_agent_async(command: &mut tokio::process::Command) -> std::io::Result<AgentChild> {
    #[cfg(unix)]
    { command.spawn() }
    #[cfg(windows)]
    { spawn_grouped_async(command, Group::WithoutTerminal) }
}
