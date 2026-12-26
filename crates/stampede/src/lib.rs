mod addresses;
mod artifacts;
mod assistants;
mod attention;
mod automations;
mod browser;
mod canvas;
mod chats;
mod cli;
mod clips;
pub mod cloud_records;
mod compute;
mod destinations;
mod config;
mod device;
mod dirs;
mod epics;
mod files;
mod fonts;
mod git;
mod github;
mod holder;
mod install;
pub mod ipc;
mod language_servers;
mod mcp_client;
mod converter;
mod layouts;
mod media;
pub mod memory;
mod origin;
pub mod paths;
mod pr_reviews;
pub mod processes;
mod programs;
mod projects;
mod project_icons;
mod protocol;
mod push;
mod release;
mod runs;
mod rigs;
mod search;
mod secrets;
mod snapshots;
mod stampede_browser;
mod storage;
mod templates;
mod terminal_notice;
mod terminals;
mod themes;
mod toolkit;
mod usage;
mod update;
mod watcher;
mod website_access;

use std::{net::Ipv4Addr, path::{Path as FsPath, PathBuf}, sync::{Arc, LazyLock}, time::UNIX_EPOCH};

use axum::{
    Json, Router,
    extract::{Path, Query, Request, State},
    http::{HeaderMap, StatusCode, Uri, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
    serve::ListenerExt,
};
use base64ct::{Base64, Encoding};
use rust_embed::RustEmbed;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{broadcast, watch};
use tower_http::compression::{CompressionLayer, DefaultPredicate, Predicate, predicate::NotForContentType};

use attention::Feed;
use chats::Chats;
use config::{Agent, Config, Edition, Editor, Font, FontRole, Keybar, Rig, Tool};
use epics::{Author, Epics, Event, Pause};
pub use chats::{ChatToolsArgs, HoldChatArgs, hold_chat, chat_tools};
pub use cli::{CliCommand, cli};
pub use assistants::{integrations::{RunScriptArgs, run_script}, runtimes::{GetUvArgs, get_uv}};
pub use holder::{HoldArgs, hold};
pub use install::tray::run as tray;
#[cfg(not(target_os = "linux"))]
pub use install::tray::desktop;
pub use install::{InstallArgs, Installed, ServiceArgs, UninstallArgs, install, installed, open, start, status, stop, uninstall};
use language_servers::LanguageServers;
use layouts::Layouts;
use projects::Projects;
use push::Push;
use runs::Runs;
use terminals::Terminals;
use themes::Theme;
use usage::Usage;
pub use automations::logic::run_logic;
pub use search::extract::print_pdf_text;
pub use toolkit::{SetupStepArgs, setup_step};
pub use update::{UpdateArgs, update};

#[derive(RustEmbed)]
#[folder = "../../web/build"]
#[allow_missing = true]
struct Spa;

#[derive(clap::Args)]
pub struct ServeArgs {
    #[cfg(windows)]
    #[arg(long, hide = true)]
    pub login_task: bool,
    #[arg(long, default_value_t = 4580)]
    pub port: u16,
    #[arg(long, value_name = "DIR", default_value_os_t = data_dir())]
    pub data_dir: PathBuf,
    #[arg(long, value_name = "FILE", default_value_os_t = dirs::config_file())]
    pub config: PathBuf,
}

pub(crate) use dirs::{data_dir, home};

#[derive(Clone)]
struct AppState {
    media_dir: PathBuf,
    snapshots: Arc<snapshots::Snapshots>,
    terminals: Arc<Terminals>,
    chats: Arc<Chats>,
    assistants: Arc<assistants::Assistants>,
    automations: Arc<automations::Automations>,
    sessions: Arc<chats::sessions::Sessions>,
    attention: Arc<Feed>,
    recovery: Arc<cloud_records::CloudRecovery>,
    terminal_notice: Arc<terminal_notice::TerminalNotice>,
    usage: Arc<Usage>,
    projects: Arc<Projects>,
    config: watch::Receiver<Arc<Config>>,
    config_path: PathBuf,
    disk: broadcast::Sender<watcher::Changed>,
    opened: watcher::Opened,
    search_index: Arc<search::Index>,
    git: git::Git,
    push: Arc<Push>,
    languages: Arc<LanguageServers>,
    converter: Arc<converter::Converter>,
    layouts: Arc<Layouts>,
    browsers: Arc<browser::Browsers>,
    stampede_browser: Arc<stampede_browser::StampedeBrowser>,
    compute: Arc<compute::Compute>,
    destinations: Arc<destinations::Destinations>,
    artifact_server: Arc<artifacts::serve::ArtifactServer>,
    artifacts: Arc<artifacts::Artifacts>,
    epics: Arc<Epics>,
    pr_reviews: Arc<pr_reviews::PrReviews>,
    runs: Arc<Runs>,
    devices: device::Devices,
    origin: watch::Receiver<origin::Origin>,
    release_checks: tokio::sync::mpsc::Sender<origin::CheckRequest>,
    toolkit: broadcast::Sender<Vec<toolkit::Entry>>,
    work: Arc<toolkit::work::Setup>,
}

fn router(state: AppState, addresses: Arc<addresses::Addresses>) -> Router {
    let compression = CompressionLayer::new().compress_when(DefaultPredicate::new().and(NotForContentType::const_new("font/woff")).and(NotForContentType::const_new("audio/")).and(NotForContentType::const_new("video/")));
    let router = Router::new()
        .route("/api/projects/{id}/worktrees", post(create_worktree))
        .route("/api/projects/{id}/prs", get(pr_reviews::prs))
        .route("/api/projects/{id}/pr-reviews", get(pr_reviews::list).post(pr_reviews::open))
        .route("/api/projects/{id}/pr-reviews/{number}", delete(pr_reviews::discard))
        .route("/api/projects/{id}/pr-reviews/{number}/refresh", post(pr_reviews::refresh))
        .route("/api/projects/{id}/pr-reviews/{number}/viewed", put(pr_reviews::view))
        .route("/api/projects/{id}/pr-reviews/{number}/worktree", post(pr_reviews::worktree))
        .route("/api/projects/{id}/pr-reviews/{number}/hunks", get(pr_reviews::commentable))
        .route("/api/projects/{id}/pr-reviews/{number}/send", post(pr_reviews::send))
        .route("/api/projects/{id}/pr-reviews/{number}/drafts", post(pr_reviews::create_draft))
        .route("/api/projects/{id}/pr-reviews/{number}/drafts/{draft}", put(pr_reviews::edit_draft).delete(pr_reviews::delete_draft))
        .route("/api/host-name", get(host_name).put(set_host_name))
        .route("/api/edition", get(edition).put(set_edition))
        .route("/api/project-locations", get(project_locations).put(set_project_locations))
        .route("/api/auto-fetch", get(auto_fetch).put(set_auto_fetch))
        .route("/api/update-check", get(update_check).put(set_update_check).post(check_now))
        .route("/api/theme", get(theme).put(set_theme))
        .route("/api/font-choice/{role}", get(chosen_font).put(choose_font))
        .route("/api/rigs", get(rigs).put(rigs::save).delete(rigs::delete))
        .route("/api/rigs/order", put(rigs::reorder))
        .route("/api/icon-settings", get(project_icons::settings).put(project_icons::change_settings))
        .route("/api/commit-rig", get(commit_rig).put(set_commit_rig))
        .route("/api/commit-instructions", get(commit_instructions).put(set_commit_instructions))
        .route("/api/modes", get(modes).put(set_modes))
        .route("/api/clips", get(clips::list).put(clips::save).delete(clips::delete))
        .route("/api/clips/order", put(clips::reorder))
        .route("/api/config/file", get(files::read_config).put(files::write_config))
        .route("/api/browser", post(browser::open).layer(middleware::from_fn_with_state((state.config.clone(), Tool::DevBrowser), require_tool)))
        .route("/api/lsp/log", get(language_servers::log).layer(middleware::from_fn_with_state((state.config.clone(), Tool::LanguageServers), require_tool)))
        .route("/api/config", get(config_bundle))
        .route("/api/version", get(version))
        .route("/api/toolkit", get(toolkit_report).post(toolkit::work::run))
        .route("/api/artifacts", post(artifacts::serve::open))
        .route("/api/artifacts/internet", put(artifacts::serve::internet))
        .route("/api/converter", get(converter::status))
        .route("/api/converter/install", post(converter::install))
        .route("/api/stampede-browser", get(stampede_browser::status))
        .route("/api/stampede-browser/setup", post(stampede_browser::setup))
        .route("/api/stampede-browser/install", post(stampede_browser::install))
        .route("/api/stampede-browser/open", post(stampede_browser::open))
        .route("/api/stampede-browser/extension", post(stampede_browser::extension))
        .route("/api/stampede-browser/pair", post(stampede_browser::pair))
        .route("/api/stampede-browser/remote", post(stampede_browser::pair_remote).delete(stampede_browser::cancel_remote))
        .route("/api/stampede-browser/remote/{name}", delete(stampede_browser::remove_remote))
        .route("/api/stampede-browser/default", put(stampede_browser::choose_default))
        .route("/api/website-access", get(website_access::list).put(website_access::change))
        .route("/api/compute", get(compute::list).put(compute::change))
        .route("/api/compute/host", put(destinations::host))
        .route("/api/compute/destinations", get(destinations::list).post(destinations::create))
        .route("/api/compute/destinations/{id}", put(destinations::update).delete(destinations::remove))
        .route("/api/compute/destinations/{id}/check", post(destinations::check))
        .route("/api/projects/{id}/export", post(converter::export))
        .route("/api/themes", get(theme_names))
        .route("/api/themes/{name}", get(preview_theme))
        .route("/api/font", get(font))
        .route("/api/fonts", get(font_families))
        .route("/api/fonts/{family}", get(preview_font))
        .route("/api/rigs/options", get(rigs::options))
        .route("/api/usage/codex/reset", post(usage::reset))
        .route("/api/templates", get(templates))
        .route("/api/editor", get(editor))
        .route("/api/leader", get(leader))
        .route("/api/keybar", get(keybar))
        .route("/api/scrollback", get(scrollback))
        .route("/api/media/{asset}", get(media::read))
        .route("/api/canvases/{dir}/{name}/keep", post(canvas::keep))
        .route("/api/project-icons/{asset}", get(project_icons::read))
        .route("/api/project-icons/website", post(project_icons::website))
        .route("/api/push/key", get(push::key))
        .route("/api/automations", get(automations::earlier))
        .route("/api/automations/paused", put(automations::pause_all))
        .route("/api/automations/reports/{chat}", get(automations::delivery::reports))
        .route("/api/automations/{id}/destinations", get(automations::delivery::destinations))
        .route("/api/automations/{id}", get(automations::inspect).post(automations::act))
        .route("/api/automations/{id}/history", get(automations::occurrences))
        .route("/api/automations/{id}/preview", post(automations::preview))
        .route("/api/home/projects", get(assistants::scope::choices))
        .route("/api/home/projects/{id}", put(assistants::scope::choose))
        .route("/api/home/sources/{id}", get(assistants::scope::source))
        .route("/api/home/linked/{id}", get(assistants::linked::inspect).post(assistants::linked::act))
        .route("/api/home/summaries/{id}", axum::routing::delete(assistants::summaries::cancel))
        .route("/api/home/drafts/{id}", get(assistants::drafts::inspect).post(assistants::drafts::act))
        .route("/api/copies/{id}", get(assistants::copies::inspect).post(assistants::copies::keep))
        .route("/api/projects/{id}/assistant", get(assistants::target::locate))
        .route("/api/threads/{id}/targets", get(assistants::target::choices).post(assistants::target::choose))
        .route("/api/threads/{id}/removal", get(automations::retire::removal).post(automations::retire::remove))
        .route("/api/assistants/{id}/off", get(automations::retire::turning_off).post(automations::retire::turn_off))
        .route("/api/assistants/{id}/on", post(automations::retire::turn_on))
        .route("/api/home/memory", get(assistants::memory::inspect))
        .route("/api/home/memory/export", get(assistants::memory::export))
        .route("/api/home/memory/file", post(assistants::memory::reconcile))
        .route("/api/home/memory/meaning", put(assistants::meaning::choose))
        .route("/api/home/memory/consolidation", get(assistants::consolidation::inspect).post(assistants::consolidation::choose))
        .route("/api/home/memory/suggestions/{id}", post(assistants::consolidation::decide))
        .route("/api/home/memory/facts/{id}", get(assistants::memory::find).post(assistants::memory::act))
        .route("/api/home/identity/{role}", put(assistants::identity::save))
        .route("/api/home/identity/proposals/{id}", get(assistants::identity::inspect).post(assistants::identity::decide))
        .route("/api/home/integrations", get(assistants::integrations::list))
        .route("/api/home/integrations/{id}", get(assistants::integrations::inspect).post(assistants::integrations::act))
        .route("/api/home/integrations/{id}/run", post(assistants::integrations::run))
        .route("/api/home/integrations/{id}/check", post(assistants::servers::check))
        .route("/api/home/integrations/{id}/tools", post(assistants::servers::choose))
        .route("/api/home/integrations/{id}/setup", post(assistants::runtimes::begin))
        .route("/api/home/integrations/{id}/credentials", post(assistants::credentials::enter))
        .route("/api/attention/calls/{browser_id}", get(attention::calls))
        .route("/api/push/subscribe", post(push::subscribe).delete(push::unsubscribe))
        .route("/api/devices/{id}/layout", get(layouts::read).put(layouts::write))
        .route("/api/devices/{id}/closing", post(layouts::closing))
        .route("/api/epics/{slug}", post(record_epic))
        .route("/api/epics/{slug}/land", post(land_epic))
        .route("/api/projects/{id}/tree", get(files::tree))
        .route("/api/projects/{id}/artifacts", get(artifacts::list).delete(artifacts::delete))
        .route("/api/projects/{id}/artifacts/order", put(artifacts::order))
        .route("/api/projects/{id}/artifacts/rename", post(artifacts::rename))
        .route("/api/projects/{id}/artifacts/saved", delete(artifacts::clear_saved))
        .route("/api/projects/{id}/artifacts/download", get(artifacts::download))
        .route("/api/projects/{id}/artifacts/adopt", post(artifacts::adopt))
        .route("/api/projects/{id}/icon/generate", post(project_icons::generate))
        .route("/api/projects/{id}/icon", put(project_icons::save).delete(project_icons::remove))
        .route("/api/projects/{id}/paths", get(files::paths))
        .route("/api/projects/{id}/files", get(files::recent))
        .route("/api/projects/{id}/image", get(files::image))
        .route("/api/projects/{id}/media", get(files::media))
        .route("/api/projects/{id}/document", get(files::document))
        .route("/api/projects/{id}/open", post(files::open))
        .route("/api/projects/{id}/snapshots", get(snapshots::list))
        .route("/api/projects/{id}/snapshots/status", get(snapshots::status))
        .route("/api/projects/{id}/snapshots/turns", get(snapshots::turns))
        .route("/api/projects/{id}/snapshots/{snapshot}/restore", get(snapshots::plan).post(snapshots::restore))
        .route("/api/projects/{id}/file/copy", post(files::copy))
        .route("/api/projects/{id}/file/transfer", get(files::download).post(files::upload))
        .route("/api/projects/{id}/file/rename", post(files::rename))
        .route("/api/projects/{id}/file", get(files::read).head(files::exists).put(files::write).post(files::create).delete(files::delete))
        .route("/api/projects/{id}/worktree", delete(delete_worktree))
        .route("/api/projects/{id}/git", get(git::status))
        .route("/api/projects/{id}/git/refs", get(git::refs))
        .route("/api/projects/{id}/git/log", get(git::history))
        .route("/api/projects/{id}/git/compare", get(git::compare))
        .route("/api/projects/{id}/git/commit/{sha}", get(git::commit))
        .route("/api/projects/{id}/git/show", get(git::show))
        .route("/api/projects/{id}/git/index", get(git::index))
        .route("/api/projects/{id}/git/commit/{sha}/message", get(git::message))
        .route("/api/projects/{id}/git/stage", post(git::actions::stage))
        .route("/api/projects/{id}/git/unstage", post(git::actions::unstage))
        .route("/api/projects/{id}/git/discard", post(git::actions::discard))
        .route("/api/projects/{id}/git/commit", post(git::actions::commit))
        .route("/api/projects/{id}/git/undo", post(git::actions::undo))
        .route("/api/projects/{id}/git/reword", post(git::actions::reword))
        .route("/api/projects/{id}/git/squash", post(git::actions::squash))
        .route("/api/projects/{id}/git/regroup", get(git::actions::regroupable).post(git::actions::regroup))
        .route("/api/projects/{id}/git/draft", post(git::actions::draft))
        .route("/api/projects/{id}/git/fetch", post(git::actions::fetch))
        .route("/api/projects/{id}/git/pull", post(git::actions::pull))
        .route("/api/projects/{id}/git/push", post(git::actions::push))
        .route("/api/projects/{id}/git/publish", post(git::actions::publish))
        .route("/api/projects/{id}/git/trunk", post(git::actions::pull_trunk))
        .route("/api/projects/{id}/git/switch", post(git::actions::switch))
        .route("/api/projects/{id}/git/branch", post(git::actions::branch))
        .route("/api/projects/{id}/git/stashes", get(git::actions::stashes).post(git::actions::stash))
        .route("/api/projects/{id}/git/stashes/{index}/{action}", post(git::actions::unstash))
        .route("/fonts/host/{index}", get(host_font).layer(compression.clone()))
        .route("/fonts/system/{family}/{index}", get(system_font).layer(compression))
        .route("/manifest.webmanifest", get(manifest))
        .route("/ws", get(device::upgrade))
        .route("/mcp/opencode", axum::routing::any(chats::opencode::mcp::serve))
        .fallback(spa)
        .with_state(state)
        .layer(middleware::map_response(frame_ancestors));
    router.layer(middleware::from_fn_with_state(addresses, addresses::guard))
}

pub fn program_path() -> &'static FsPath {
    static PROGRAM: LazyLock<PathBuf> = LazyLock::new(|| std::env::current_exe().expect("cannot locate stampede"));
    &PROGRAM
}

/// This Host's stable identity, created on first start and kept across Updates.
fn host_id(data_dir: &FsPath) -> std::io::Result<String> {
    let path = data_dir.join("host-id");
    match std::fs::read_to_string(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir_all(data_dir)?;
            let id = uuid::Uuid::new_v4().simple().to_string();
            let mut temporary = tempfile::NamedTempFile::new_in(data_dir)?;
            std::io::Write::write_all(&mut temporary, id.as_bytes())?;
            temporary.persist_noclobber(&path).map_err(|error| error.error)?;
            Ok(id)
        }
        read => read.map_err(|error| std::io::Error::new(error.kind(), format!("cannot read {}: {error}", path.display()))),
    }
}

pub async fn serve(args: ServeArgs) -> std::io::Result<()> {
    #[cfg(windows)]
    if args.login_task { install::prepare_login_task()?; }
    program_path();
    let projects = Arc::new(Projects::load(&args.data_dir)?);
    let recovery = Arc::new(cloud_records::CloudRecovery::load(&args.data_dir, &args.config, &projects.list()));
    let config = config::watch(&args.config)?;
    let attention = Arc::new(Feed::default());
    let host_id = host_id(&args.data_dir)?;
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, args.port)).await?;
    let port = listener.local_addr()?.port();
    let test_root = std::env::var_os("STAMPEDE_TEST_ROOT").map(PathBuf::from);
    // The Tailscale fixture needs the bound port during initialization.
    if let Some(root) = &test_root {
        std::fs::write(root.join("test-port"), format!("{port}\n"))?;
    }
    let epics = Arc::new(Epics::load(&args.data_dir)?);
    let pr_reviews = Arc::new(pr_reviews::PrReviews::load(&args.data_dir)?);
    let requests = cli::bind(&args.data_dir)?;
    let delegations = chats::bind_delegations(&args.data_dir)?;
    let push = Arc::new(Push::load(&args.data_dir)?);
    let languages = Arc::new(LanguageServers::load(&args.data_dir)?);
    let converter = Arc::new(converter::Converter::new(&args.data_dir)?);
    let terminal_notice = Arc::new(terminal_notice::TerminalNotice::load(&args.data_dir, config.borrow().edition)?);
    let layouts = Arc::new(Layouts::load(&args.data_dir)?);
    let browsers = Arc::new(browser::Browsers::new(port));
    let addresses = addresses::Addresses::new(port, config.clone());
    let stampede_browser = Arc::new(stampede_browser::StampedeBrowser::new(args.data_dir.clone(), Arc::clone(&projects), Arc::clone(&addresses)));
    let artifacts = Arc::new(artifacts::Artifacts::load(&args.data_dir)?);
    let artifact_server = Arc::new(artifacts::serve::ArtifactServer::load(&args.data_dir, &host_id, config.clone(), Arc::clone(&addresses))?);
    artifact_server.follow(projects.subscribe());
    push::spawn(Arc::clone(&push), &attention);
    let usage = Arc::new(Usage::default());
    let snapshots = Arc::new(snapshots::Snapshots::new(&args.data_dir, Arc::clone(&projects), config.clone()));
    let chats = Arc::new(Chats::new(args.data_dir.clone(), Arc::clone(&projects), Arc::clone(&attention), Arc::clone(&usage), config.clone(), Arc::clone(&snapshots)));
    snapshots.follow(chats.clone());
    stampede_browser.grants.follow(&chats);
    if stampede_browser.has_remotes() {
        let sharing = Arc::clone(&stampede_browser);
        tokio::spawn(async move {
            if let Err(error) = sharing.share().await {
                eprintln!("cannot share the browser relay on the tailnet: {error}");
            }
        });
    }
    let rigs = config.borrow().rigs.clone();
    let terminals = Arc::new(Terminals::new(args.data_dir.clone(), config.clone()));
    terminals.restore().await?;
    let sessions = chats::sessions::Sessions::new(&args.data_dir, host_id.clone(), projects.clone(), epics.clone(), config.clone()).await?;
    chats.restore(&rigs, &sessions).await?;
    let destinations = Arc::new(destinations::Destinations::load(&args.data_dir));
    let compute = compute::Compute::load(&args.data_dir, &host_id, Arc::clone(&chats), Arc::clone(&destinations)).await;
    sessions.follow(chats.clone());
    let assistants = assistants::Assistants::load(&args.data_dir, config.clone(), Arc::clone(&chats), Arc::clone(&sessions), Arc::clone(&terminals)).await?;
    let automations = automations::Automations::load(&args.data_dir, automations::Clock::new(test_root.as_deref()), Arc::clone(&attention), Arc::clone(&push),
        automations::delivery::Conversations { chats: Arc::clone(&chats), assistants: Arc::clone(&assistants), sessions: Arc::clone(&sessions) }, Arc::clone(&epics))?;
    assistants::consolidation::follow(Arc::clone(&automations)).await?;
    let runs = Runs::new(
        &args.data_dir,
        Arc::clone(&epics),
        Arc::clone(&chats),
        Arc::clone(&terminals),
        Arc::clone(&projects),
        config.clone(),
        Arc::clone(&attention),
        Arc::clone(&usage),
        Arc::clone(&snapshots),
        Arc::clone(&stampede_browser.grants),
    )?;
    cli::listen(requests, Arc::clone(&epics), Arc::clone(&runs), Arc::clone(&pr_reviews));
    let devices = device::Devices::default();
    memory::trim_periodically(devices.subscribe(), chats.busy(), terminals.printed());
    usage::spawn(Arc::clone(&usage), config.clone(), devices.subscribe(), Arc::clone(&epics));
    terminals.scrollback(config.borrow().scrollback);
    let mut settings = config.clone();
    let configured_terminals = Arc::clone(&terminals);
    tokio::spawn(async move {
        while settings.changed().await.is_ok() {
            configured_terminals.scrollback(settings.borrow_and_update().scrollback);
        }
    });
    let (disk, opened) = watcher::spawn(projects.subscribe());
    let search_index = Arc::new(search::Index::new(&args.data_dir, Arc::clone(&projects)));
    search_index.follow(&disk);
    let git = git::spawn(projects.subscribe(), &disk, devices.subscribe());
    let work = Arc::<toolkit::work::Setup>::default();
    let (origin, release_checks) = origin::spawn(projects.subscribe(), Arc::clone(&chats), terminals.subscribe(), config.clone(), devices.subscribe(), work.requested(), git.clone(), &args.data_dir)?;
    std::fs::create_dir_all(chats::folders(&args.data_dir))?;
    let state = AppState { media_dir: args.data_dir.join("media"), snapshots, terminals, chats, assistants, automations, sessions, attention, recovery, terminal_notice, usage, projects, config, config_path: args.config, disk, opened, search_index, git, push, languages, converter, layouts, browsers, stampede_browser, compute, destinations, artifact_server, artifacts, epics, pr_reviews, runs, devices, origin, release_checks, toolkit: broadcast::Sender::new(8), work };
    toolkit::work::schedule(&state);
    chats::listen_delegations(delegations, state.clone());
    let listener = listener.tap_io(|stream| {
        let _ = stream.set_nodelay(true);
    });
    chats::opencode::mcp::listening(port);
    chats::opencode::resume(&args.data_dir);
    let app = router(state, addresses);
    eprintln!("stampede listening on http://127.0.0.1:{port}");
    if let Some(root) = test_root {
        std::fs::write(root.join("test-ready"), format!("{port}\n"))?;
    }
    let server = axum::serve(listener, app).with_graceful_shutdown(async {
        if std::env::var_os("STAMPEDE_TEST_OWNER").is_none() { std::future::pending::<()>().await; }
        while holder::test_owner_alive() { tokio::time::sleep(std::time::Duration::from_millis(100)).await; }
    });
    #[cfg(windows)]
    if dirs::package_dir().is_some() && args.login_task {
        return tokio::select! {
            result = server.into_future() => result,
            result = install::store::wait_for_stop() => result,
        };
    }
    server.await
}

async fn require_tool(State((config, tool)): State<(watch::Receiver<Arc<Config>>, Tool)>, request: Request, next: Next) -> Response {
    if !config.borrow().edition.has(tool) {
        return (StatusCode::FORBIDDEN, "Tool is not available in Stampede Work.").into_response();
    }
    next.run(request).await
}

pub use release::released;

pub fn release_info() -> String {
    release::info()
}

async fn config_bundle(State(state): State<AppState>) -> Result<Json<Value>, files::Failure> {
    let config = state.config.borrow().clone();
    let roots = config.roots.clone();
    let ui_choice = config.chosen_font(FontRole::Ui);
    let chat_choice = config.chosen_font(FontRole::Chat);
    let code_choice = config.chosen_font(FontRole::Code);
    let (project_locations, ui_font, chat_font, code_font) = tokio::task::spawn_blocking(move || -> Result<_, config::Error> {
        let locations = config::project_locations(&roots);
        let ui = ui_choice.map(|family| fonts::resolve(&family)).transpose()?;
        let chat = chat_choice.map(|family| fonts::resolve(&family)).transpose()?;
        let code = code_choice.map(|family| fonts::resolve(&family)).transpose()?;
        Ok((locations, ui, chat, code))
    })
    .await
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(json!({
        "hostName": config.name,
        "projectLocations": project_locations,
        "theme": config.theme,
        "font": config.font,
        "fonts": {
            "ui": ui_font,
            "chat": chat_font,
            "code": code_font,
        },
        "editor": config.editor,
        "leader": config.leader,
        "keybar": config.keybar,
        "scrollback": config.scrollback,
        "templates": templates::TEMPLATES,
        "commitRig": config.commit_rig().map(|rig| rig.name.as_str()),
        "commitInstructions": config.commit_instructions(),
        "modes": mode_choices(&config),
        "clips": config.clips,
        "autoFetch": config.auto_fetch,
        "updateCheck": config.update_check,
        "iconSettings": project_icons::Settings::from_config(&config),
    })))
}

async fn version() -> Json<Value> {
    Json(json!({ "version": release::version(), "buildId": env!("STAMPEDE_BUILD_ID"), "released": released() }))
}

async fn toolkit_report(State(state): State<AppState>) -> Json<Vec<toolkit::Entry>> {
    Json(toolkit::work::report(&state, false).await)
}

async fn host_name(State(state): State<AppState>) -> Json<Option<String>> {
    Json(state.config.borrow().name.clone())
}

async fn set_host_name(State(state): State<AppState>, Json(name): Json<Option<String>>) -> Result<Json<Option<String>>, files::Failure> {
    tokio::task::spawn_blocking(move || config::write_host_name(&state.config_path, name.as_deref()))
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map(Json)
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))
}

async fn edition(State(state): State<AppState>) -> Json<Edition> {
    Json(state.config.borrow().edition)
}

async fn set_edition(State(mut state): State<AppState>, Json(edition): Json<Edition>) -> Result<Json<Edition>, files::Failure> {
    tokio::task::spawn_blocking(move || config::write_edition(&state.config_path, edition))
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    tokio::time::timeout(std::time::Duration::from_secs(5), state.config.wait_for(|config| config.edition == edition))
        .await
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Edition did not load.".to_owned()))?
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(edition))
}

async fn project_locations(State(state): State<AppState>) -> Json<Vec<config::ProjectLocation>> {
    let roots = state.config.borrow().roots.clone();
    Json(tokio::task::spawn_blocking(move || config::project_locations(&roots)).await.unwrap_or_default())
}

async fn set_project_locations(State(state): State<AppState>, Json(locations): Json<Vec<String>>) -> Result<Json<Vec<config::ProjectLocation>>, files::Failure> {
    tokio::task::spawn_blocking(move || config::write_project_locations(&state.config_path, &locations))
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map(Json)
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))
}

async fn auto_fetch(State(state): State<AppState>) -> Json<bool> {
    Json(state.config.borrow().auto_fetch)
}

async fn set_auto_fetch(State(state): State<AppState>, Json(on): Json<bool>) -> Result<Json<bool>, files::Failure> {
    tokio::task::spawn_blocking(move || config::write_auto_fetch(&state.config_path, on))
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map(Json)
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))
}

async fn update_check(State(state): State<AppState>) -> Json<bool> {
    Json(state.config.borrow().update_check)
}

async fn check_now(State(state): State<AppState>) -> Result<Json<Option<String>>, files::Failure> {
    if release::bundled() {
        return Err((StatusCode::BAD_REQUEST, "This installation receives updates from its package manager.".into()));
    }
    if !release::released() {
        return Err((StatusCode::BAD_REQUEST, "This Host runs a source build.".into()));
    }
    let (reply, result) = tokio::sync::oneshot::channel();
    state.release_checks.send(reply).await.map_err(|_| (StatusCode::SERVICE_UNAVAILABLE, "The Host is shutting down.".to_owned()))?;
    result.await.map_err(|_| (StatusCode::SERVICE_UNAVAILABLE, "The update check stopped.".to_owned()))?
        .map(Json).map_err(|error| (StatusCode::BAD_GATEWAY, error))
}

async fn set_update_check(State(state): State<AppState>, Json(on): Json<bool>) -> Result<Json<bool>, files::Failure> {
    tokio::task::spawn_blocking(move || config::write_update_check(&state.config_path, on))
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map(Json)
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))
}

async fn manifest(State(state): State<AppState>) -> Response {
    let name = state.config.borrow().name.clone().unwrap_or_else(|| "Stampede".to_owned());
    let manifest = json!({
        "name": name,
        "short_name": name,
        "start_url": "/",
        "scope": "/",
        "display": "standalone",
        "icons": [
            { "src": "/icons/icon-192.png", "sizes": "192x192", "type": "image/png" },
            { "src": "/icons/icon-512.png", "sizes": "512x512", "type": "image/png" },
            { "src": "/icons/maskable-512.png", "sizes": "512x512", "type": "image/png", "purpose": "maskable" }
        ]
    });
    ([(header::CONTENT_TYPE, "application/manifest+json"), (header::CACHE_CONTROL, "no-cache")], manifest.to_string()).into_response()
}

async fn theme(State(state): State<AppState>) -> Json<Theme> {
    Json(state.config.borrow().theme.clone())
}

async fn theme_names() -> Result<Json<Vec<String>>, files::Failure> {
    tokio::task::spawn_blocking(themes::names)
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map(Json)
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))
}

async fn set_theme(State(state): State<AppState>, Json(name): Json<String>) -> Result<Json<Theme>, files::Failure> {
    tokio::task::spawn_blocking(move || config::write_theme(&state.config_path, &name))
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map(Json)
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))
}

async fn preview_theme(Path(name): Path<String>) -> Result<Json<Theme>, files::Failure> {
    tokio::task::spawn_blocking(move || Theme::resolve(&name))
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map(Json)
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))
}

async fn record_epic(State(state): State<AppState>, Path(slug): Path<String>, Json(event): Json<Event>) -> Result<StatusCode, files::Failure> {
    let editable = match &event {
        Event::NoteAdded { author, .. } => *author == Author::User,
        Event::BriefSet { .. }
        | Event::SetupSet { .. }
        | Event::TicketAdded { .. }
        | Event::BodySet { .. }
        | Event::TagsSet { .. }
        | Event::RigSet { .. }
        | Event::BlockersSet { .. }
        | Event::Reopened { .. }
        | Event::Archived
        | Event::RunStarted { .. }
        | Event::RunChanged { .. }
        | Event::RunPaused { pause: Pause::User }
        | Event::RunResumed
        | Event::RunStopped => true,
        _ => false,
    };
    if !editable {
        return Err((StatusCode::FORBIDDEN, "a Device records only the user's edits; Epics come from the CLI".to_owned()));
    }
    let named: Vec<&String> = match &event {
        Event::RunStarted { rig, reviewers, remediator, .. } => [rig].into_iter().chain(reviewers).chain(remediator).collect(),
        Event::RunChanged { rig, reviewers, remediator, .. } => rig.iter().chain(reviewers.iter().flatten()).chain(remediator).collect(),
        Event::RigSet { rig, .. } => rig.iter().collect(),
        _ => Vec::new(),
    };
    if let Some(rig) = named.into_iter().find(|rig| !state.config.borrow().rigs.iter().any(|other| other.name == **rig)) {
        return Err((StatusCode::BAD_REQUEST, format!("there is no Rig {rig} in the config")));
    }
    state.epics.record(&slug, event).map(|()| StatusCode::NO_CONTENT).map_err(|error| (StatusCode::BAD_REQUEST, error))
}

async fn land_epic(State(state): State<AppState>, Path(slug): Path<String>) -> Result<String, files::Failure> {
    state.runs.land(&slug).await.map_err(|refusal| (StatusCode::BAD_REQUEST, refusal))
}

#[derive(Deserialize)]
struct Creation {
    branch: Option<String>,
    from: String,
    cloud: Option<serde::de::IgnoredAny>,
}

async fn create_worktree(State(state): State<AppState>, Path(id): Path<String>, Json(creation): Json<Creation>) -> Result<Response, files::Failure> {
    if creation.cloud.is_some() {
        return Err((StatusCode::GONE, cloud_records::RETIRED.to_owned()));
    }
    let project_id = state.runs.create_worktree(&id, creation.branch.as_deref(), &creation.from).await.map_err(|error| (StatusCode::BAD_REQUEST, error))?;
    Ok(Json(json!({ "projectId": project_id })).into_response())
}

#[derive(Deserialize)]
struct LocalDeletion {
    confirmation: Option<String>,
}

async fn delete_worktree(State(state): State<AppState>, Path(id): Path<String>, Query(query): Query<LocalDeletion>) -> Result<Response, files::Failure> {
    match state.runs.delete_worktree(&id, query.confirmation.as_deref()).await {
        Ok(None) => Ok(StatusCode::NO_CONTENT.into_response()),
        Ok(Some(warning)) => Ok((StatusCode::CONFLICT, Json(warning)).into_response()),
        Err(reason) => Err((StatusCode::BAD_REQUEST, reason)),
    }
}

async fn font(State(state): State<AppState>) -> Json<Font> {
    Json(state.config.borrow().font.clone())
}

async fn font_families() -> Result<Json<Vec<String>>, files::Failure> {
    tokio::task::spawn_blocking(fonts::families)
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map(Json)
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))
}

async fn preview_font(Path(family): Path<String>) -> Result<Json<Font>, files::Failure> {
    let font = tokio::task::spawn_blocking(move || fonts::resolve(&family))
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    if font.faces.is_empty() {
        return Err((StatusCode::NOT_FOUND, format!("no installed font family {:?}", font.family)));
    }
    Ok(Json(font))
}

async fn chosen_font(State(state): State<AppState>, Path(role): Path<FontRole>) -> Result<Json<Option<Font>>, files::Failure> {
    let family = state.config.borrow().chosen_font(role);
    tokio::task::spawn_blocking(move || family.map(|family| fonts::resolve(&family)).transpose())
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map(Json)
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))
}

async fn choose_font(State(state): State<AppState>, Path(role): Path<FontRole>, Json(family): Json<Option<String>>) -> Result<Json<Option<Font>>, files::Failure> {
    tokio::task::spawn_blocking(move || -> Result<_, config::Error> {
        let font = family.as_deref().map(fonts::resolve).transpose()?;
        if let Some(font) = &font
            && font.faces.is_empty()
        {
            return Err(format!("no installed font family {:?}", font.family).into());
        }
        config::write_font(&state.config_path, role, family.as_deref())?;
        Ok(font)
    })
    .await
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
    .map(Json)
    .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))
}

async fn rigs(State(state): State<AppState>) -> Json<Vec<Rig>> {
    Json(state.config.borrow().rigs.clone())
}

async fn commit_rig(State(state): State<AppState>) -> Json<Option<String>> {
    Json(state.config.borrow().commit_rig().map(|rig| rig.name.clone()))
}

async fn set_commit_rig(State(state): State<AppState>, Json(name): Json<String>) -> Result<Json<String>, files::Failure> {
    tokio::task::spawn_blocking(move || config::write_commit_rig(&state.config_path, &name))
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map(Json)
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))
}

async fn commit_instructions(State(state): State<AppState>) -> Json<String> {
    Json(state.config.borrow().commit_instructions().to_owned())
}

async fn set_commit_instructions(State(state): State<AppState>, Json(text): Json<String>) -> Result<Json<String>, files::Failure> {
    tokio::task::spawn_blocking(move || config::write_commit_instructions(&state.config_path, &text))
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map(Json)
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))
}

#[derive(Deserialize)]
struct ChosenModes {
    agent: Agent,
    modes: Vec<String>,
}

async fn modes(State(state): State<AppState>) -> Json<Value> {
    Json(mode_choices(&state.config.borrow()))
}

async fn set_modes(State(state): State<AppState>, Json(chosen): Json<ChosenModes>) -> Result<Json<Value>, files::Failure> {
    tokio::task::spawn_blocking(move || config::write_modes(&state.config_path, chosen.agent, &chosen.modes))
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map(|config| Json(mode_choices(&config)))
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))
}

fn mode_choices(config: &Config) -> Value {
    Value::Object(Agent::ALL.into_iter().map(|agent| {
        let available = config.available_modes(agent);
        let choices = agent.chat_modes().into_iter().map(|mode| {
            json!({ "value": mode, "label": chats::Choice::mode(mode).label, "available": available.contains(&mode) })
        });
        (agent.name().to_owned(), choices.collect())
    }).collect())
}

async fn templates() -> Json<&'static [templates::Template]> {
    Json(templates::TEMPLATES)
}

async fn editor(State(state): State<AppState>) -> Json<Editor> {
    Json(state.config.borrow().editor.clone())
}

async fn leader(State(state): State<AppState>) -> Json<String> {
    Json(state.config.borrow().leader.clone())
}

async fn keybar(State(state): State<AppState>) -> Json<Keybar> {
    Json(state.config.borrow().keybar.clone())
}

async fn scrollback(State(state): State<AppState>) -> Json<usize> {
    Json(state.config.borrow().scrollback)
}

async fn host_font(State(state): State<AppState>, Path(index): Path<usize>, headers: HeaderMap) -> Response {
    let path = match state.config.borrow().font.faces.get(index) {
        Some(face) => face.path.clone(),
        None => return StatusCode::NOT_FOUND.into_response(),
    };
    font_file(path, &headers).await
}

async fn system_font(Path((family, index)): Path<(String, usize)>, headers: HeaderMap) -> Response {
    match tokio::task::spawn_blocking(move || fonts::file(&family, index)).await {
        Ok(Ok(Some(path))) => font_file(path, &headers).await,
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn font_file(path: PathBuf, headers: &HeaderMap) -> Response {
    let Ok(metadata) = tokio::fs::metadata(&path).await else { return StatusCode::NOT_FOUND.into_response() };
    let modified = metadata.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok()).unwrap_or_default();
    let etag = format!("W/\"{:x}-{:x}\"", modified.as_nanos(), metadata.len());
    if unchanged(headers, &etag) {
        return (StatusCode::NOT_MODIFIED, [(header::ETAG, etag), (header::CACHE_CONTROL, "no-cache".into())]).into_response();
    }
    match tokio::fs::read(&path).await {
        Ok(data) => {
            let mime = mime_guess::from_path(&path).first_or_octet_stream().to_string();
            ([(header::CONTENT_TYPE, mime), (header::ETAG, etag), (header::CACHE_CONTROL, "no-cache".into())], data)
                .into_response()
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn spa(uri: Uri, headers: HeaderMap) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path == "api" || path.starts_with("api/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let found = Spa::get(path).map(|file| (path, file, if path.starts_with("_app/immutable/") { "max-age=31536000, immutable" } else { "no-cache" }));
    let Some((name, file, cache)) = found.or_else(|| Spa::get("index.html").map(|file| ("index.html", file, "no-cache"))) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let accepted = headers.get(header::ACCEPT_ENCODING).and_then(|value| value.to_str().ok()).unwrap_or_default();
    let encoded = [("br", "br"), ("gzip", "gz")].into_iter()
        .filter(|(coding, _)| accepted.split(',').any(|offered| offered.split(';').next().is_some_and(|offered| offered.trim() == *coding)))
        .find_map(|(coding, extension)| Spa::get(&format!("{name}.{extension}")).map(|variant| (coding, variant)));
    let suffix = encoded.as_ref().map_or(String::new(), |(coding, _)| format!("-{coding}"));
    let etag = format!("W/\"{}{suffix}\"", Base64::encode_string(&file.metadata.sha256_hash()));
    let vary = (header::VARY, "accept-encoding".to_owned());
    if unchanged(&headers, &etag) {
        return (StatusCode::NOT_MODIFIED, [(header::ETAG, etag), (header::CACHE_CONTROL, cache.to_owned()), vary]).into_response();
    }
    let mime = file.metadata.mimetype().to_owned();
    let common = [(header::CONTENT_TYPE, mime), (header::ETAG, etag), (header::CACHE_CONTROL, cache.to_owned()), vary];
    match encoded {
        Some((coding, variant)) => (common, [(header::CONTENT_ENCODING, coding)], variant.data).into_response(),
        None => (common, file.data).into_response(),
    }
}

async fn frame_ancestors(mut response: Response) -> Response {
    let html = response.headers().get(header::CONTENT_TYPE).and_then(|value| value.to_str().ok()).is_some_and(|value| value.starts_with("text/html"));
    let framed = response.headers().get_all(header::CONTENT_SECURITY_POLICY).iter()
        .filter_map(|policy| policy.to_str().ok())
        .any(|policy| policy.split(';').any(|directive| directive.split_whitespace().next().is_some_and(|name| name.eq_ignore_ascii_case("frame-ancestors"))));
    if html && !framed {
        response.headers_mut().append(header::CONTENT_SECURITY_POLICY, header::HeaderValue::from_static("frame-ancestors 'self'"));
    }
    response
}

fn unchanged(headers: &HeaderMap, etag: &str) -> bool {
    headers.get(header::IF_NONE_MATCH).is_some_and(|value| value == etag)
}
