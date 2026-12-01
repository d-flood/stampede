use crate::common;

use std::time::Duration;

use common::{Server, View, shell_command, shell_prompt};
#[cfg(unix)]
use common::leftovers;
use tokio::time::{Instant, sleep};

#[tokio::test]
async fn a_running_terminal_says_so_and_closing_it_stops_what_escaped_its_session() {
    let server = Server::start("close").await;
    let mut view = View::open(server.port, "device", None).await;
    view.settle(shell_prompt).await;
    assert_eq!(view.running, Vec::<String>::new());

    view.send(shell_command("setsid sleep 600 & sleep 700\r",
        "$p = Start-Process ping.exe -ArgumentList '-t 127.0.0.1' -PassThru; Set-Content detached.pid $p.Id; ping.exe -t 127.0.0.1\r")).await;
    view.wait(|view| if cfg!(windows) { view.running.len() == 2 && view.running.iter().all(|name| name.eq_ignore_ascii_case("ping.exe")) } else { view.running == ["sleep 700"] }).await;
    #[cfg(windows)]
    let pids: Vec<_> = {
        let detached: u32 = std::fs::read_to_string(server.root.path().join("home/detached.pid")).unwrap().trim().parse().unwrap();
        let parent = stampede::processes::parents().into_iter().find(|(pid, _)| *pid == detached).unwrap().1;
        let pids = stampede::processes::children(parent);
        assert!(pids.contains(&detached));
        assert!(pids.iter().any(|&pid| pid != detached && stampede::processes::command(pid).is_some_and(|name| name.eq_ignore_ascii_case("ping.exe"))));
        pids.into_iter().map(|pid| (pid, stampede::processes::started(pid).unwrap())).collect()
    };
    view.close().await;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        #[cfg(unix)]
        let running: Vec<_> = leftovers(server.root.path()).into_iter().filter(|process| process.starts_with("sleep ")).collect();
        #[cfg(windows)]
        let running: Vec<_> = pids.iter().filter(|(pid, started)| stampede::processes::started(*pid).as_ref() == Some(started)).collect();
        if running.is_empty() {
            break;
        }
        assert!(Instant::now() < deadline, "left running: {running:?}");
        sleep(Duration::from_millis(50)).await;
    }
}
