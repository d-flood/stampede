use std::{os::fd::OwnedFd, process::Stdio};
#[cfg(target_os = "macos")]
use std::os::fd::AsRawFd;

use tokio::process::{Child, Command};

use super::{Failure, upstream};

pub(super) fn spawn_serve(port: u16) -> Result<(Child, Option<OwnedFd>), Failure> {
    let (mut command, guard): (Command, Option<(OwnedFd, OwnedFd)>) = {
        #[cfg(target_os = "macos")]
        {
            let (read, write) = std::io::pipe().map_err(|error| upstream(format!("Tailscale Serve: {error}")))?;
            let (read, write) = (OwnedFd::from(read), OwnedFd::from(write));
            let read_fd = read.as_raw_fd();
            let mut command = Command::new("/bin/sh");
            // Do not set kill_on_drop: killing the supervising shell would skip forwarding SIGTERM to tailscale.
            // Dropping `write` (or server death) closes fd 3, waking the watchdog to terminate tailscale and reap it.
            command
                .args([
                    "-c",
                    "\"$@\" 3<&- &\nchild=$!\n(IFS= read -r _ <&3; kill -TERM \"$child\" 2>/dev/null) >/dev/null 2>&1 &\nwatcher=$!\nexec 3<&-\nwait \"$child\"\nstatus=$?\nkill \"$watcher\" 2>/dev/null\nexit \"$status\"",
                    "sh",
                    "tailscale",
                    "serve",
                    "--yes",
                    &format!("--https={port}"),
                    &format!("http://127.0.0.1:{port}"),
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            unsafe {
                command.pre_exec(move || {
                    if read_fd != 3 {
                        if nix::libc::dup2(read_fd, 3) < 0 {
                            return Err(std::io::Error::last_os_error());
                        }
                    } else if nix::libc::fcntl(3, nix::libc::F_SETFD, 0) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            (command, Some((read, write)))
        }
        #[cfg(not(target_os = "macos"))]
        {
            let mut command = Command::new("tailscale");
            command
                .args([
                    "serve",
                    "--yes",
                    &format!("--https={port}"),
                    &format!("http://127.0.0.1:{port}"),
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            #[cfg(target_os = "linux")]
            unsafe {
                command.pre_exec(|| {
                    nix::sys::prctl::set_pdeathsig(nix::sys::signal::Signal::SIGTERM)
                        .map_err(std::io::Error::from)
                });
            }
            (command, None)
        }
    };
    let child = command
        .spawn()
        .map_err(|error| upstream(format!("Tailscale Serve: {error}")))?;
    let guard = guard.map(|(_read, write)| write);
    Ok((child, guard))
}
