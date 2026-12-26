use std::error::Error;

use clap::{Parser, Subcommand};
use stampede::{ChatToolsArgs, CliCommand, GetUvArgs, HoldArgs, HoldChatArgs, InstallArgs, RunScriptArgs, ServiceArgs, ServeArgs, SetupStepArgs, UninstallArgs, UpdateArgs};

#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Serve(ServeArgs),
    Hold(HoldArgs),
    #[cfg(windows)]
    #[command(hide = true)]
    TerminalShell {
        job: String,
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    HoldChat(HoldChatArgs),
    ChatTools(ChatToolsArgs),
    #[command(hide = true)]
    SetupStep(SetupStepArgs),
    #[command(hide = true)]
    RunScript(RunScriptArgs),
    #[command(hide = true)]
    GetUv(GetUvArgs),
    #[command(hide = true)]
    ExtractPdf { path: std::path::PathBuf },
    #[command(hide = true)]
    RunLogic,
    Install(InstallArgs),
    /// Show the desktop tray for the installed service
    Tray {
        #[arg(long, hide = true)]
        login: bool,
        #[arg(long, hide = true)]
        open: bool,
    },
    #[cfg(not(target_os = "linux"))]
    #[command(hide = true)]
    Desktop {
        #[arg(long)]
        login: bool,
        #[arg(long)]
        uninstall: bool,
    },
    Uninstall(UninstallArgs),
    /// Start the installed service
    Start(ServiceArgs),
    /// Stop the installed service
    Stop(ServiceArgs),
    /// Show service status and Toolkit gaps
    Status(ServiceArgs),
    /// Open Stampede in a browser
    Open(ServiceArgs),
    /// Update the installed service to the newest Release
    Update(UpdateArgs),
    #[command(hide = true)]
    ReleaseInfo,
    #[command(hide = true)]
    EndHolders(stampede::processes::EndHoldersArgs),
    #[command(flatten)]
    Cli(CliCommand),
}

fn serve_runtime() -> std::io::Result<tokio::runtime::Runtime> {
    let workers = std::env::var("TOKIO_WORKER_THREADS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|&count| count > 0)
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(|count| count.get().clamp(2, 4))
                .unwrap_or(2)
        });
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .max_blocking_threads(16)
        .thread_keep_alive(std::time::Duration::from_secs(5))
        .enable_all()
        .build()
}

fn main() -> Result<(), Box<dyn Error>> {
    stampede::memory::configure();
    match Cli::parse().command {
        Command::Serve(args) => {
            Ok(serve_runtime()?.block_on(stampede::serve(args))?)
        }
        Command::Hold(args) => stampede::hold(args),
        #[cfg(windows)]
        Command::TerminalShell { job, command } => std::process::exit(stampede::processes::terminal_shell(&job, &command)?),
        Command::HoldChat(args) => stampede::hold_chat(args),
        Command::ChatTools(args) => Ok(stampede::chat_tools(args)?),
        Command::SetupStep(args) => Ok(stampede::setup_step(args)?),
        Command::RunScript(args) => Ok(stampede::run_script(args)?),
        Command::GetUv(args) => Ok(stampede::get_uv(args)?),
        Command::ExtractPdf { path } => std::process::exit(stampede::print_pdf_text(&path)),
        Command::RunLogic => std::process::exit(stampede::run_logic()),
        Command::Tray { login, open } => stampede::tray(login, open),
        #[cfg(not(target_os = "linux"))]
        Command::Desktop { login, uninstall } => stampede::desktop(login, uninstall),
        Command::Install(args) => Ok(stampede::install(args)?),
        Command::Uninstall(args) => Ok(stampede::uninstall(args)?),
        Command::Start(args) => Ok(stampede::start(args)?),
        Command::Stop(args) => Ok(stampede::stop(args)?),
        Command::Status(args) => {
            let code = tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(stampede::status(args))?;
            std::process::exit(code);
        }
        Command::Open(args) => Ok(stampede::open(args)?),
        Command::Update(args) => std::process::exit(stampede::update(args)),
        Command::ReleaseInfo => {
            println!("{}", stampede::release_info());
            Ok(())
        }
        Command::EndHolders(args) => {
            stampede::processes::end_all(args);
            Ok(())
        }
        Command::Cli(command) => {
            if let Err(error) = stampede::cli(command) {
                eprintln!("error: {error}");
                std::process::exit(1);
            }
            Ok(())
        }
    }
}
