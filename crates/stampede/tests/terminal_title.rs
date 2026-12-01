use crate::common;

use common::{Server, View, shell_command, shell_prompt};

#[tokio::test]
async fn a_title_set_by_a_program_clears_when_the_shell_takes_the_foreground_back() {
    let server = Server::start("title").await;
    let mut view = View::open(server.port, "device", None).await;
    view.settle(shell_prompt).await;
    let shell = view.label.clone();
    if cfg!(unix) { assert_eq!(shell, "bash — ~"); }
    else { assert!(shell.starts_with("pwsh.exe — ") || shell.starts_with("powershell.exe — "), "{shell}"); }

    view.send(shell_command("sh -c 'printf \"\\033]0;PROGRAM\\007\"; read -r _'\r",
        "cmd.exe /d /c 'title PROGRAM& pause >nul'\r")).await;
    view.wait(|view| {
        let title = &view.label;
        if cfg!(windows) {
            title.strip_prefix("Administrator:").unwrap_or(title).trim() == "PROGRAM"
        } else {
            title == "PROGRAM"
        }
    }).await;
    view.send("\r").await;
    view.wait(|view| view.label == shell).await;

    #[cfg(unix)]
    {
        view.send("printf '\\033]0;SHELL\\007'; head -n 1\r").await;
        view.wait(|view| view.label == "SHELL").await;
        view.send("\r").await;
        view.wait(|view| view.label == shell).await;
    }
}
