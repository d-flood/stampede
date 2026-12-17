use std::{env, process::Stdio, time::Duration};

use tokio::{process::Command, sync::watch, time::{Instant, sleep, sleep_until, timeout}};

use crate::cloud_setup::Run;

/// How long a Terminal's output keeps a Cloud Host awake.
pub const QUIET: Duration = Duration::from_secs(10 * 60);
const RENEW_EVERY: Duration = Duration::from_secs(60);

/// Whether a Cloud Host must hold itself awake. A Device showing it needs nothing from this: its connection is enough.
pub fn keep_awake(chats: bool, setup: Option<&Run>, printed: Option<Duration>, quiet: Duration) -> bool {
    chats || setup.is_some_and(Run::running) || printed.is_some_and(|since| since < quiet)
}

/// Holds the Sprite's keep-awake lease while `keep_awake` holds, and reports its value through `busy`.
pub fn spawn(busy: watch::Sender<bool>, mut chats: watch::Receiver<bool>, mut setup: watch::Receiver<Option<Run>>, mut printed: watch::Receiver<Option<Instant>>) {
    let quiet = env::var("STAMPEDE_TERMINAL_QUIET_MS").ok().and_then(|ms| ms.parse().ok()).map_or(QUIET, Duration::from_millis);
    tokio::spawn(hold_lease(busy.subscribe()));
    tokio::spawn(async move {
        loop {
            let now = Instant::now();
            let last = *printed.borrow_and_update();
            let awake = keep_awake(*chats.borrow_and_update(), setup.borrow_and_update().as_ref(), last.map(|at| now - at), quiet);
            busy.send_if_modified(|current| std::mem::replace(current, awake) != awake);
            let lapse = last.map(|at| at + quiet).filter(|lapse| *lapse > now);
            tokio::select! {
                Ok(()) = chats.changed() => {}
                Ok(()) = setup.changed() => {}
                Ok(()) = printed.changed() => {}
                () = sleep_until(lapse.unwrap_or(now)), if lapse.is_some() => {}
                else => return,
            }
        }
    });
}

/// Runs apart from `busy`'s updates: a slow `sprite-env` would leave it stale, and the Home Host drops its link to an idle Cloud Host.
async fn hold_lease(mut busy: watch::Receiver<bool>) {
    let mut lease = Lease::default();
    loop {
        let awake = *busy.borrow_and_update();
        if awake { lease.hold().await } else { lease.release().await }
        tokio::select! {
            changed = busy.changed() => if changed.is_err() { return },
            () = sleep(RENEW_EVERY), if awake => {}
        }
    }
}

/// The Sprite's keep-awake lease.
#[derive(Default)]
struct Lease {
    renewed: Option<Instant>,
}

impl Lease {
    async fn hold(&mut self) {
        if self.renewed.is_some_and(|at| at.elapsed() < RENEW_EVERY) { return; }
        self.renewed = keep_awake_command(&["--for", "5m"]).await.then(Instant::now);
    }

    async fn release(&mut self) {
        if self.renewed.take().is_some() {
            keep_awake_command(&["--release"]).await;
        }
    }
}

async fn keep_awake_command(args: &[&str]) -> bool {
    let output = timeout(Duration::from_secs(10), Command::new("sprite-env").arg("keep-awake").args(args).stdin(Stdio::null()).kill_on_drop(true).output()).await;
    let error = match output {
        Ok(Ok(output)) if output.status.success() => return true,
        Ok(Ok(output)) => String::from_utf8_lossy(&output.stderr).trim_end().to_owned(),
        Ok(Err(error)) => error.to_string(),
        Err(_) => "timed out".to_owned(),
    };
    eprintln!("sprite-env keep-awake {}: {error}", args.join(" "));
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{chats::{Status, working}, cloud_hosts::Setup};

    #[test]
    fn keep_awake_holds_for_work_and_never_for_an_idle_host() {
        let run = |state| Run { project_id: String::new(), command: String::new(), skipped: Vec::new(), state, status: None, terminal_id: String::new(), started_at: 0 };
        let minutes = |minutes: u64| Some(Duration::from_secs(minutes * 60));
        assert!(keep_awake(working(Status::Working, false), None, None, QUIET));
        assert!(keep_awake(working(Status::Done, true), None, None, QUIET));
        assert!(!keep_awake(working(Status::Waiting, false), None, None, QUIET));
        assert!(keep_awake(false, Some(&run(Setup::Running)), None, QUIET));
        assert!(!keep_awake(false, Some(&run(Setup::Ready)), None, QUIET));
        assert!(keep_awake(false, None, minutes(9), QUIET));
        assert!(!keep_awake(false, None, minutes(11), QUIET));
    }
}
