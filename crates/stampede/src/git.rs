use std::{
    collections::{BTreeMap, HashMap, HashSet, btree_map::Entry},
    path::{Component, Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, SystemTime},
};

use axum::{
    Json,
    extract::{Path as Param, Query, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use tokio::{
    process::Command,
    sync::{
        broadcast::{self, error::RecvError},
        mpsc, watch,
    },
    time::sleep,
};

use crate::{
    AppState,
    files::{Failure, root},
    projects::{List, Project},
    watcher,
};

pub mod actions;

const THROTTLE: Duration = Duration::from_millis(250);
const PAGE: usize = 100;
/// Beyond this many commits apart, a branch and its trunk are treated as unrelated.
const DIVERGED: usize = 2000;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Change {
    pub path: String,
    pub kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Added,
    Modified,
    Deleted,
    Renamed,
    Untracked,
    Conflicted,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename = "git.changed", rename_all = "camelCase")]
pub struct Changed {
    pub project_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Operation {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    is_repo: bool,
    is_root: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    head: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    branch: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    detached: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    upstream: Option<String>,
    ahead: u32,
    behind: u32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    origin: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    operation: Option<Operation>,
    /// Everything uncommitted against HEAD, one entry per path.
    changes: Vec<Change>,
    #[serde(skip_serializing_if = "Option::is_none")]
    totals: Option<LineTotals>,
    staged: Vec<Change>,
    unstaged: Vec<Change>,
    conflicted: Vec<Change>,
    /// Each submodule checked out in a Project at its repository's root, its paths named from the Project's root.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    submodules: Vec<Submodule>,
    #[serde(skip)]
    moved: Vec<String>,
    #[serde(skip)]
    ignored_removals: Vec<String>,
    #[serde(skip)]
    incomplete: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Submodule {
    path: String,
    /// Checked out at a commit other than the one the Project records.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    moved: bool,
    #[serde(flatten)]
    status: Status,
}

#[derive(Deserialize)]
pub struct RepoQuery {
    pub repo: Option<String>,
}

#[derive(Serialize)]
pub struct Refs {
    local: Vec<String>,
    remote: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    default: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Comparison {
    target: String,
    source: String,
    merge_base: String,
    files: Vec<Change>,
    #[serde(skip_serializing_if = "Option::is_none")]
    totals: Option<LineTotals>,
}

#[derive(Deserialize)]
pub struct StatusQuery {
    totals: Option<bool>,
    repo: Option<String>,
}

#[derive(Deserialize)]
pub struct CompareQuery {
    totals: Option<bool>,
    target: String,
    source: String,
}

#[derive(Serialize)]
pub struct Commit {
    sha: String,
    short: String,
    subject: String,
    author: String,
    date: String,
}

#[derive(Default, Serialize)]
pub struct Log {
    commits: Vec<Logged>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<String>,
    /// The branch work merges into, such as origin/main.
    #[serde(skip_serializing_if = "Option::is_none")]
    trunk: Option<String>,
    /// Where the current branch and the trunk last shared a commit.
    #[serde(skip_serializing_if = "Option::is_none")]
    base: Option<String>,
}

#[derive(Serialize)]
pub struct Logged {
    #[serde(flatten)]
    commit: Commit,
    reach: Reach,
    /// On the trunk but not the current branch.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    side: bool,
    /// The local and remote branches pointing at it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    refs: Vec<String>,
}

/// How far a commit has spread: onto the trunk, onto some remote, or nowhere beyond this repository.
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Reach {
    Trunk,
    Pushed,
    Local,
}

#[derive(Deserialize)]
pub struct PathQuery {
    path: String,
}

#[derive(Deserialize)]
pub struct LogQuery {
    cursor: Option<String>,
}

#[derive(Deserialize)]
pub struct ShowQuery {
    required: Option<bool>,
    sha: String,
    path: String,
}

pub async fn status(
    State(state): State<AppState>,
    Param(id): Param<String>,
    Query(query): Query<StatusQuery>,
) -> Result<Json<Status>, Failure> {
    let dir = root(&state, &id)?;
    let mut status = state.git.status(&id, &dir).await;
    if query.totals == Some(true) && status.is_repo {
        let (dir, selected) = match query.repo.as_deref() {
            Some(repo) => {
                let nested = status.submodules.iter_mut().find(|sub| sub.path == repo)
                    .ok_or_else(|| (StatusCode::NOT_FOUND, format!("{repo} is not a checked-out submodule")))?;
                (repository(&state, &id, Some(repo))?, &mut nested.status)
            }
            None => (dir, &mut status),
        };
        let prefix = query.repo.map(|repo| format!("{repo}/")).unwrap_or_default();
        let initial = selected.head.is_none();
        let files = if initial { &selected.changes } else { &selected.unstaged };
        let new_paths: Vec<_> = files.iter()
            .filter(|file| initial || file.kind == Kind::Untracked)
            .map(|file| &file.path[prefix.len()..])
            .chain(selected.ignored_removals.iter().map(String::as_str))
            .collect();
        let mut totals = line_totals(&dir, selected.head.as_deref().as_slice(), selected.changes.len(), &new_paths).await;
        totals.complete &= !selected.incomplete;
        selected.totals = Some(totals);
    }
    Ok(Json(status))
}

pub async fn refs(State(state): State<AppState>, Param(id): Param<String>) -> Result<Json<Refs>, Failure> {
    let dir = root(&state, &id)?;
    let output = git(&dir, &["for-each-ref", "--sort=-committerdate", "--format=%(refname)", "refs/heads", "refs/remotes"]).await.unwrap_or_default();
    let mut refs = Refs { local: Vec::new(), remote: Vec::new(), default: None };
    for name in String::from_utf8_lossy(&output).lines() {
        if let Some(local) = name.strip_prefix("refs/heads/") {
            refs.local.push(local.to_owned());
        } else if let Some(remote) = name.strip_prefix("refs/remotes/").filter(|remote| !remote.ends_with("/HEAD")) {
            refs.remote.push(remote.to_owned());
        }
    }
    refs.default = trunk(&dir).await;
    Ok(Json(refs))
}

/// The branch work merges into: origin's default branch, else a local main or master.
pub(crate) async fn trunk(dir: &Path) -> Option<String> {
    let remote = crate::origin::default_branch(dir).await.map(|branch| format!("origin/{branch}"));
    let local = ["main", "master"].map(str::to_owned);
    for name in remote.into_iter().chain(local) {
        let full = if name.starts_with("origin/") { format!("refs/remotes/{name}") } else { format!("refs/heads/{name}") };
        if run(dir, &["rev-parse", "--verify", "--quiet", &full]).await.is_ok() {
            return Some(name);
        }
    }
    None
}

/// What `source` changed since it split off `target`, both named as branches rather than revisions.
pub async fn compare(
    State(state): State<AppState>,
    Param(id): Param<String>,
    Query(query): Query<CompareQuery>,
) -> Result<Json<Comparison>, Failure> {
    let dir = root(&state, &id)?;
    let (target, source) = tokio::try_join!(branch(&dir, &query.target), branch(&dir, &query.source))?;
    let merge_base = git(&dir, &["merge-base", &target, &source])
        .await
        .map(|output| String::from_utf8_lossy(&output).trim_end().to_owned())
        .ok_or_else(|| (StatusCode::CONFLICT, format!("{} and {} share no history", query.target, query.source)))?;
    let args = ["diff", "-z", "--raw", "--no-abbrev", "--find-renames", "--relative", &merge_base, &source, "--"];
    let output = git(&dir, &args).await.ok_or_else(|| (StatusCode::INTERNAL_SERVER_ERROR, "git diff failed".to_owned()))?;
    let files = name_status(&output).unwrap_or_default();
    let totals = if query.totals == Some(false) {
        None
    } else {
        Some(line_totals(&dir, &[&merge_base, &source], files.len(), &[]).await)
    };
    Ok(Json(Comparison { target, source, merge_base, files, totals }))
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
struct LineCount {
    added: u64,
    deleted: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct LineTotals {
    #[serde(flatten)]
    count: LineCount,
    complete: bool,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    by_path: BTreeMap<String, LineCount>,
}

async fn line_totals(dir: &Path, revisions: &[&str], files: usize, new_paths: &[&str]) -> LineTotals {
    if files == 0 {
        return LineTotals { complete: true, ..LineTotals::default() };
    }
    if files > 5000 {
        return LineTotals::default();
    }
    tokio::time::timeout(Duration::from_secs(5), numstat(dir, revisions, new_paths)).await.ok().flatten().unwrap_or_default()
}

async fn numstat(dir: &Path, revisions: &[&str], new_paths: &[&str]) -> Option<LineTotals> {
    let command = || {
        let mut cmd = async_command();
        cmd.current_dir(dir).kill_on_drop(true).args(["--no-optional-locks", "--literal-pathspecs", "-c", "core.splitIndex=false"]);
        cmd
    };
    let mut diff = command();
    // Give Git intent-to-add entries for new paths without touching the user's index.
    let scratch;
    if !new_paths.is_empty() {
        scratch = tempfile::tempdir().ok()?;
        let index = scratch.path().join("index");
        if !revisions.is_empty() {
            let (_, git_dir, _) = locate(dir).await?;
            tokio::fs::copy(git_dir.join("index"), &index).await.ok()?;
        }
        let add = command()
            .env("GIT_INDEX_FILE", &index)
            .arg("-c")
            .arg(format!("core.hooksPath={}", scratch.path().display()))
            .args(["add", "-N", "-f", "--"])
            .args(new_paths)
            .output().await.ok()?;
        if !add.status.success() {
            return None;
        }
        diff.env("GIT_INDEX_FILE", index);
    }
    let output = diff
        .args(["diff", "--numstat", "-z", "--no-ext-diff", "--no-textconv", "--find-renames", "--relative", "--ignore-submodules=all"])
        .args(revisions)
        .args(["--", "."])
        .output().await.ok()?;
    if !output.status.success() {
        return None;
    }
    let mut totals = LineTotals { complete: true, ..LineTotals::default() };
    let mut records = output.stdout.split(|&byte| byte == 0);
    while let Some(record) = records.next().filter(|record| !record.is_empty()) {
        let mut fields = record.splitn(3, |&byte| byte == b'\t');
        let (added, deleted, mut path) = (fields.next()?, fields.next()?, fields.next()?);
        // A rename puts both paths in the next two records.
        if path.is_empty() {
            records.next()?;
            path = records.next()?;
        }
        if added == b"-" && deleted == b"-" {
            continue;
        }
        let count = LineCount {
            added: std::str::from_utf8(added).ok()?.parse().ok()?,
            deleted: std::str::from_utf8(deleted).ok()?.parse().ok()?,
        };
        totals.count.added += count.added;
        totals.count.deleted += count.deleted;
        if revisions.len() < 2 {
            totals.by_path.insert(String::from_utf8_lossy(path).into_owned(), count);
        }
    }
    Some(totals)
}

/// The commit a local branch, remote branch or PR review's hidden ref names; anything else git could resolve is refused.
async fn branch(dir: &Path, name: &str) -> Result<String, Failure> {
    let refused = || (StatusCode::BAD_REQUEST, format!("{name} is not a branch"));
    let hidden = name
        .strip_prefix("refs/stampede/pr/")
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(number, side)| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()) && matches!(side, "source" | "target"));
    let candidates = if hidden {
        vec![name.to_owned()]
    } else {
        if name.starts_with('-') || name.starts_with("refs/") || run(dir, &["check-ref-format", &format!("refs/heads/{name}")]).await.is_err() {
            return Err(refused());
        }
        vec![format!("refs/heads/{name}"), format!("refs/remotes/{name}")]
    };
    for full in candidates.iter().filter(|full| !(full.starts_with("refs/remotes/") && full.ends_with("/HEAD"))) {
        if let Some(output) = git(dir, &["rev-parse", "--verify", "--quiet", &format!("{full}^{{commit}}")]).await {
            return Ok(String::from_utf8_lossy(&output).trim_end().to_owned());
        }
    }
    if !hidden && git(dir, &["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")]).await.is_some() {
        return Err(refused());
    }
    Err((StatusCode::NOT_FOUND, format!("{name} does not exist")))
}

pub async fn history(
    State(state): State<AppState>,
    Param(id): Param<String>,
    Query(query): Query<LogQuery>,
    Query(repo): Query<RepoQuery>,
) -> Result<Json<Log>, Failure> {
    let dir = repository(&state, &id, repo.repo.as_deref())?;
    let cursor = query.cursor.as_deref().filter(|cursor| !cursor.is_empty());
    let cursor = cursor
        .map(|cursor| page(cursor).ok_or_else(|| (StatusCode::BAD_REQUEST, format!("{cursor} is not a cursor"))))
        .transpose()?;
    Ok(Json(log(&dir, cursor).await))
}

pub async fn commit(
    State(state): State<AppState>,
    Param((id, commit)): Param<(String, String)>,
    Query(repo): Query<RepoQuery>,
) -> Result<Json<Vec<Change>>, Failure> {
    let dir = repository(&state, &id, repo.repo.as_deref())?;
    let commit = sha(&commit).ok_or_else(|| (StatusCode::BAD_REQUEST, format!("{commit} is not a sha")))?;
    let mut files = commit_files(&dir, commit).await.ok_or_else(|| (StatusCode::NOT_FOUND, format!("No commit {commit}")))?;
    if let Some(repo) = repo.repo.as_deref().filter(|repo| !repo.is_empty()) {
        files.iter_mut().for_each(|change| change.nest(repo));
    }
    Ok(Json(files))
}

pub async fn show(
    State(state): State<AppState>,
    Param(id): Param<String>,
    Query(query): Query<ShowQuery>,
) -> Result<Vec<u8>, Failure> {
    let dir = root(&state, &id)?;
    inside(&query.path)?;
    if sha(query.sha.strip_suffix('^').unwrap_or(&query.sha)).is_none() {
        return Err((StatusCode::BAD_REQUEST, format!("{} is not a sha", query.sha)));
    }
    let (repo, path) = owner(&dir, &query.path);
    match content_at(&repo, &query.sha, &path).await {
        Some(bytes) => Ok(bytes),
        None if query.required == Some(true) => Err((StatusCode::NOT_FOUND, format!("Cannot read {path}"))),
        None => Ok(Vec::new()),
    }
}

pub async fn index(
    State(state): State<AppState>,
    Param(id): Param<String>,
    Query(query): Query<PathQuery>,
) -> Result<Vec<u8>, Failure> {
    let dir = root(&state, &id)?;
    inside(&query.path)?;
    let (repo, path) = owner(&dir, &query.path);
    Ok(content_at(&repo, "", &path).await.unwrap_or_default())
}

pub async fn message(
    State(state): State<AppState>,
    Param((id, commit)): Param<(String, String)>,
    Query(repo): Query<RepoQuery>,
) -> Result<String, Failure> {
    let dir = repository(&state, &id, repo.repo.as_deref())?;
    let commit = sha(&commit).ok_or_else(|| (StatusCode::BAD_REQUEST, format!("{commit} is not a sha")))?;
    let output = git(&dir, &["log", "-1", "--format=%B", commit, "--"]).await;
    let message = output.ok_or_else(|| (StatusCode::NOT_FOUND, format!("No commit {commit}")))?;
    Ok(String::from_utf8_lossy(&message).trim_end().to_owned())
}

pub async fn read(dir: &Path) -> Option<Status> {
    Repo::default().read(dir, true).await
}

/// The status of the repository at `dir` alone, leaving out its submodules'.
pub async fn read_own(dir: &Path) -> Option<Status> {
    Repo::default().own(dir, true).await
}

/// The Project's directory or, given `repo`, that of the submodule checked out at that path in it.
pub fn repository(state: &AppState, id: &str, repo: Option<&str>) -> Result<PathBuf, Failure> {
    let dir = root(state, id)?;
    let Some(repo) = repo.filter(|repo| !repo.is_empty()) else { return Ok(dir) };
    inside(repo)?;
    let checkout = dir.join(crate::paths::from_wire(repo));
    if !checkout.join(".git").exists() {
        return Err((StatusCode::NOT_FOUND, format!("{repo} is not a checked-out submodule")));
    }
    Ok(checkout)
}

/// The repository holding `path`, named from the Project's root, and the path within it: the innermost submodule
/// checked out around it, else the Project's own.
pub fn owner(dir: &Path, path: &str) -> (PathBuf, String) {
    let full = crate::paths::from_wire(path);
    for ancestor in full.ancestors().skip(1).take_while(|ancestor| !ancestor.as_os_str().is_empty()) {
        let checkout = dir.join(ancestor);
        if checkout.join(".git").exists()
            && let Some(rest) = full.strip_prefix(ancestor).ok().and_then(crate::paths::wire)
        {
            return (checkout, rest);
        }
    }
    (dir.to_owned(), path.to_owned())
}

impl Change {
    fn nest(&mut self, repo: &str) {
        self.path = format!("{repo}/{}", self.path);
        if let Some(from) = &mut self.from {
            *from = format!("{repo}/{from}");
        }
    }
}

/// What a Project's status needs besides `git status`: where its repository is, found once, and whether it has an
/// origin, read again only when its git directory or the repository's config changes; likewise for each submodule,
/// listed again only when git changes.
#[derive(Default)]
struct Repo {
    located: Option<(PathBuf, PathBuf, PathBuf)>,
    origin: Option<(Option<SystemTime>, bool)>,
    submodules: Option<Vec<(String, Repo)>>,
}

#[cfg(windows)]
// Git's status probes hold submodule directories open while Windows removes worktrees.
static WORKTREE_ACCESS: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

impl Repo {
    async fn read(&mut self, dir: &Path, git_changed: bool) -> Option<Status> {
        #[cfg(windows)]
        let _access = WORKTREE_ACCESS.read().await;
        let mut status = self.own(dir, git_changed).await?;
        if !status.is_root || tokio::fs::metadata(dir.join(".gitmodules")).await.is_err() {
            self.submodules = None;
            return Some(status);
        }
        if git_changed || self.submodules.is_none() {
            let mut known = self.submodules.take().unwrap_or_default();
            let listed = crate::runs::checked_out(dir).await.unwrap_or_default().into_iter().map(|path| {
                let repo = known.iter().position(|(known, _)| *known == path).map(|at| known.swap_remove(at).1);
                (path, repo.unwrap_or_default())
            });
            self.submodules = Some(listed.collect());
        }
        let reads = self.submodules.iter_mut().flatten().map(|(path, repo)| async {
            let checkout = dir.join(crate::paths::from_wire(path));
            (path.clone(), repo.own(&checkout, git_changed).await)
        });
        for (path, read) in futures_util::future::join_all(reads).await {
            let Some(mut nested) = read else { continue };
            for change in nested.changes.iter_mut().chain(&mut nested.staged).chain(&mut nested.unstaged).chain(&mut nested.conflicted) {
                change.nest(&path);
            }
            status.submodules.push(Submodule { moved: status.moved.contains(&path), path, status: nested });
        }
        Some(status)
    }

    async fn own(&mut self, dir: &Path, git_changed: bool) -> Option<Status> {
        if self.located.is_none() {
            self.located = locate(dir).await;
        }
        let (toplevel, git_dir, config) = self.located.as_ref()?;
        let prefix = dir.strip_prefix(toplevel).ok()?;
        let configured = tokio::fs::metadata(config).await.and_then(|metadata| metadata.modified()).ok();
        let known = self.origin.filter(|(at, _)| !git_changed && *at == configured).map(|(_, origin)| origin);
        let origin = async move {
            match known {
                Some(origin) => origin,
                None => git(dir, &["config", "--get", "remote.origin.url"]).await.is_some(),
            }
        };
        let args = ["status", "--porcelain=v2", "-z", "--branch", "--untracked-files=all", "--find-renames", "--", "."];
        let (output, origin) = tokio::join!(git_output(dir, &args), origin);
        let Some(output) = output else {
            *self = Self::default();
            return None;
        };
        let mut status = parse(&output.stdout, prefix);
        // Git can skip unreadable directories and still exit successfully.
        status.incomplete = !output.stderr.is_empty();
        // Git omits the untracked half of a staged removal when the file is ignored.
        for removed in status.staged.iter().filter(|change| change.kind == Kind::Deleted) {
            let Ok(i) = status.changes.binary_search_by(|change| change.path.cmp(&removed.path)) else { continue };
            if status.changes[i].kind != Kind::Deleted { continue; }
            match tokio::fs::symlink_metadata(dir.join(crate::paths::from_wire(&removed.path))).await {
                Ok(meta) if !meta.is_dir() => {
                    status.changes[i].kind = Kind::Modified;
                    status.ignored_removals.push(removed.path.clone());
                }
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => status.incomplete = true,
                _ => {}
            }
        }
        status.origin = origin;
        status.operation = operation(git_dir);
        self.origin = Some((configured, origin));
        Some(status)
    }
}

fn operation(git_dir: &Path) -> Option<Operation> {
    [
        ("rebase-merge", Operation::Rebase),
        ("rebase-apply", Operation::Rebase),
        ("MERGE_HEAD", Operation::Merge),
        ("CHERRY_PICK_HEAD", Operation::CherryPick),
        ("REVERT_HEAD", Operation::Revert),
    ]
    .into_iter()
    .find_map(|(name, operation)| git_dir.join(name).exists().then_some(operation))
}

/// A page of the current branch interleaved with the trunk's commits it lacks, each marked with how far it has
/// spread. The cursor pins the first page's tips, so new commits never shift later pages.
pub async fn log(dir: &Path, cursor: Option<(&str, Option<&str>, usize)>) -> Log {
    let trunk = trunk(dir).await;
    let (head, tip, skip) = match cursor {
        Some((head, tip, skip)) => (head.to_owned(), tip.map(str::to_owned), skip),
        None => {
            let Ok(head) = run(dir, &["rev-parse", "--verify", "-q", "HEAD"]).await else { return Log::default() };
            let tip = match &trunk {
                Some(trunk) => run(dir, &["rev-parse", "--verify", "-q", &format!("{trunk}^{{commit}}")]).await.ok(),
                None => None,
            };
            (head, tip, 0)
        }
    };
    let limit = format!("--max-count={DIVERGED}");
    let diverged = match &tip {
        Some(tip) => run(dir, &["rev-list", "--left-right", &limit, &format!("{head}...{tip}"), "--"]).await.ok().filter(|out| out.lines().count() < DIVERGED),
        None => None,
    };
    let tip = tip.filter(|_| diverged.is_some());
    let tips: Vec<&str> = std::iter::once(head.as_str()).chain(tip.as_deref()).collect();

    let (count, skip_arg) = (format!("--max-count={PAGE}"), format!("--skip={skip}"));
    let format = "--format=%H%x00%h%x00%s%x00%an%x00%ar%x00%D";
    let decorations = ["--decorate-refs=refs/heads/", "--decorate-refs=refs/remotes/", "--decorate-refs-exclude=refs/remotes/*/HEAD"];
    let listing: Vec<&str> = ["log", "-z", format, &count, &skip_arg].into_iter().chain(decorations).chain(tips.iter().copied()).chain(["--"]).collect();
    let unpushed: Vec<&str> = ["rev-list", &limit].into_iter().chain(tips.iter().copied()).chain(["--not", "--remotes", "--"]).collect();
    let base = async {
        match &tip {
            Some(tip) => run(dir, &["merge-base", &head, tip]).await.ok(),
            None => None,
        }
    };
    let pushed = async {
        let remotes = run(dir, &["for-each-ref", "--count=1", "--format=x", "refs/remotes"]).await.unwrap_or_default();
        if remotes.is_empty() {
            return None;
        }
        run(dir, &unpushed).await.ok().filter(|out| out.lines().count() < DIVERGED)
    };
    let (output, base, unpushed) = tokio::join!(git(dir, &listing), base, pushed);

    let (mut own, mut side) = (HashSet::new(), HashSet::new());
    for line in diverged.iter().flat_map(|out| out.lines()) {
        if let Some(sha) = line.strip_prefix('<') {
            own.insert(sha);
        } else if let Some(sha) = line.strip_prefix('>') {
            side.insert(sha);
        }
    }
    let local: Option<HashSet<&str>> = unpushed.as_deref().map(|out| out.lines().collect());
    let output = output.unwrap_or_default();
    let mut fields = output.split(|&byte| byte == 0).map(|field| String::from_utf8_lossy(field).into_owned());
    let mut commits = Vec::new();
    while let (Some(sha), Some(short), Some(subject), Some(author), Some(date), Some(decorated)) =
        (fields.next(), fields.next(), fields.next(), fields.next(), fields.next(), fields.next())
    {
        let reach = if tip.is_some() && !own.contains(sha.as_str()) {
            Reach::Trunk
        } else if local.as_ref().is_some_and(|local| !local.contains(sha.as_str())) {
            Reach::Pushed
        } else {
            Reach::Local
        };
        let refs = decorated
            .split(", ")
            .map(|name| name.strip_prefix("HEAD -> ").unwrap_or(name))
            .filter(|name| !name.is_empty() && *name != "HEAD")
            .map(str::to_owned)
            .collect();
        let side = side.contains(sha.as_str());
        commits.push(Logged { commit: Commit { sha, short, subject, author, date }, reach, side, refs });
    }
    let cursor = (commits.len() == PAGE).then(|| format!("{head}:{}:{}", tip.as_deref().unwrap_or_default(), skip + PAGE));
    let trunk = trunk.filter(|_| tip.is_some());
    Log { commits, cursor, trunk, base }
}

pub async fn commit_files(dir: &Path, sha: &str) -> Option<Vec<Change>> {
    let args = [
        "diff-tree",
        "-r",
        "-z",
        "--no-commit-id",
        "--name-status",
        "--find-renames",
        "--relative",
        "--root",
        "--diff-merges=first-parent",
        sha,
        "--",
    ];
    name_status(&git(dir, &args).await?)
}

/// Parses `--name-status -z` output, or `--raw -z --no-abbrev` output, which also gives each file's new blob.
pub(crate) fn name_status(output: &[u8]) -> Option<Vec<Change>> {
    let mut fields = output.split(|&byte| byte == 0).map(|field| String::from_utf8_lossy(field).into_owned());
    let mut files = Vec::new();
    while let Some(header) = fields.next() {
        let Some(path) = fields.next() else { break };
        let (status, blob) = match header.strip_prefix(':') {
            Some(raw) => {
                let parts: Vec<&str> = raw.split(' ').collect();
                let blob = parts.get(3).filter(|blob| blob.bytes().any(|byte| byte != b'0')).map(|blob| (*blob).to_owned());
                (parts.get(4).copied().unwrap_or_default().to_owned(), blob)
            }
            None => (header, None),
        };
        let mut change = match status.chars().next() {
            Some('A') => Change { path, kind: Kind::Added, from: None, blob: None },
            Some('D') => Change { path, kind: Kind::Deleted, from: None, blob: None },
            Some('R') => Change { path: fields.next()?, kind: Kind::Renamed, from: Some(path), blob: None },
            Some('C') => Change { path: fields.next()?, kind: Kind::Added, from: None, blob: None },
            _ => Change { path, kind: Kind::Modified, from: None, blob: None },
        };
        change.blob = blob;
        files.push(change);
    }
    Some(files)
}

async fn content_at(dir: &Path, rev: &str, path: &str) -> Option<Vec<u8>> {
    git(dir, &["show", &format!("{rev}:./{path}")]).await
}

pub fn inside(path: &str) -> Result<(), Failure> {
    if Path::new(path).components().all(|component| matches!(component, Component::Normal(_))) {
        Ok(())
    } else {
        Err((StatusCode::FORBIDDEN, format!("{path} is outside the Project")))
    }
}

fn page(cursor: &str) -> Option<(&str, Option<&str>, usize)> {
    let mut parts = cursor.split(':');
    let (head, tip, skip) = (parts.next()?, parts.next()?, parts.next()?);
    let tip = if tip.is_empty() { None } else { Some(sha(tip)?) };
    Some((sha(head)?, tip, skip.parse().ok()?))
}

fn sha(text: &str) -> Option<&str> {
    (!text.is_empty() && text.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(text)
}

fn fast_common_dir(dir: &Path) -> Option<Option<PathBuf>> {
    if std::env::var_os("GIT_DIR").is_some()
        || std::env::var_os("GIT_WORK_TREE").is_some()
        || std::env::var_os("GIT_CEILING_DIRECTORIES").is_some()
        || dir.components().any(|component| component.as_os_str() == ".git")
    {
        return None;
    }
    for ancestor in dir.ancestors() {
        let dot = ancestor.join(".git");
        let Ok(metadata) = std::fs::metadata(&dot) else { continue };
        if metadata.is_dir() {
            if dot.join("HEAD").is_file() {
                return Some(crate::paths::canonicalize(dot).ok());
            }
            continue;
        }
        if metadata.is_file() {
            let Ok(text) = std::fs::read_to_string(&dot) else { return None };
            let Some(rest) = text.trim().strip_prefix("gitdir:") else { return None };
            let raw = Path::new(rest.trim());
            let git_dir = if raw.is_absolute() { raw.to_path_buf() } else { ancestor.join(raw) };
            let common = match std::fs::read_to_string(git_dir.join("commondir")) {
                Ok(rel) => {
                    let rel = Path::new(rel.trim());
                    if rel.is_absolute() { rel.to_path_buf() } else { git_dir.join(rel) }
                }
                Err(_) => git_dir,
            };
            return Some(crate::paths::canonicalize(common).ok());
        }
    }
    if dir.join("HEAD").is_file() && dir.join("objects").is_dir() {
        return Some(crate::paths::canonicalize(dir).ok());
    }
    Some(None)
}

pub(crate) fn common_dir_sync(dir: &Path) -> Option<PathBuf> {
    if let Some(found) = fast_common_dir(dir) {
        return found;
    }
    let output = command()
        .current_dir(dir)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    let common = String::from_utf8(output.stdout).ok()?;
    crate::paths::canonicalize(common.trim_end_matches('\n')).ok()
}

pub async fn common_dir(dir: &Path) -> Option<PathBuf> {
    let probe = dir.to_path_buf();
    if let Ok(Some(found)) = tokio::task::spawn_blocking(move || fast_common_dir(&probe)).await {
        return found;
    }
    let output = git(dir, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).await?;
    let common = PathBuf::from(String::from_utf8(output).ok()?.trim_end_matches('\n'));
    tokio::task::spawn_blocking(move || crate::paths::canonicalize(common)).await.ok()?.ok()
}

/// The toplevel, the git directory, and the config file, which linked worktrees share with their main repository.
async fn locate(dir: &Path) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let probe = dir.to_path_buf();
    if let Ok(Some(None)) = tokio::task::spawn_blocking(move || fast_common_dir(&probe)).await {
        return None;
    }
    let args = ["rev-parse", "--show-toplevel", "--absolute-git-dir", "--path-format=absolute", "--git-common-dir"];
    let output = String::from_utf8(git(dir, &args).await?).ok()?;
    let mut lines = output.trim_end_matches('\n').split('\n');
    let (toplevel, git_dir, common_dir) = (lines.next()?, lines.next()?, lines.next()?);
    let toplevel = crate::paths::native(PathBuf::from(toplevel));
    dir.starts_with(&toplevel).then(|| (toplevel, crate::paths::native(PathBuf::from(git_dir)), crate::paths::native(PathBuf::from(common_dir)).join("config")))
}

/// Whether `git` is more than the shim that asks to install the developer tools on every run.
#[cfg(target_os = "macos")]
fn real() -> bool {
    static REAL: LazyLock<bool> = LazyLock::new(|| {
        let null = std::process::Stdio::null;
        std::process::Command::new("xcode-select").arg("-p").stdout(null()).stderr(null()).status().is_ok_and(|status| status.success())
            || std::env::var_os("PATH").is_some_and(|path| {
                std::env::split_paths(&path).map(|dir| dir.join("git")).find(|git| git.is_file()).is_some_and(|git| git != Path::new("/usr/bin/git"))
            })
    });
    *REAL
}

pub(crate) fn in_repository(dir: &Path) -> bool {
    if std::env::var_os("GIT_DIR").is_none()
        && std::env::var_os("GIT_WORK_TREE").is_none()
        && std::env::var_os("GIT_CEILING_DIRECTORIES").is_none()
        && !dir.components().any(|component| component.as_os_str() == ".git")
    {
        for ancestor in dir.ancestors() {
            let dot = ancestor.join(".git");
            if let Ok(metadata) = std::fs::metadata(&dot) {
                if metadata.is_dir() && dot.join("HEAD").is_file() {
                    return true;
                }
                if metadata.is_file()
                    && std::fs::read_to_string(&dot).is_ok_and(|text| text.trim_start().starts_with("gitdir:"))
                {
                    return true;
                }
            }
        }
        return false;
    }
    command().current_dir(dir).args(["rev-parse", "--show-toplevel"])
        .output().is_ok_and(|output| output.status.success())
}

pub(crate) fn command() -> std::process::Command {
    #[cfg(target_os = "macos")]
    if !real() {
        // Fails to spawn, as a missing git does.
        return std::process::Command::new("/var/empty/git");
    }
    #[allow(unused_mut)]
    let mut command = std::process::Command::new("git");
    #[cfg(windows)]
    command.args(["-c", "core.longpaths=true"]);
    command
}

pub(crate) fn async_command() -> Command {
    command().into()
}

/// Runs git in `dir`, giving its trimmed output, or what it printed when it failed.
pub async fn run(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = async_command()
        .envs(crate::cloud_logins::github_environment())
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .map_err(|error| format!("cannot run git: {error}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim_end().to_owned();
    if output.status.success() {
        return Ok(stdout);
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    Err(if stderr.is_empty() { format!("git {} failed: {stdout}", args.join(" ")) } else { stderr })
}

/// Runs a command that reads every worktree of its repository, which git fails at when it catches one half made.
pub async fn run_alone(dir: &Path, args: &[&str]) -> Result<String, String> {
    static REPOSITORIES: LazyLock<Mutex<HashMap<Option<PathBuf>, Arc<tokio::sync::Mutex<()>>>>> = LazyLock::new(Mutex::default);
    let repository = common_dir(dir).await;
    let turn = Arc::clone(REPOSITORIES.lock().unwrap().entry(repository).or_default());
    let _turn = turn.lock().await;
    #[cfg(windows)]
    let _access = if args.starts_with(&["worktree", "remove"]) { Some(WORKTREE_ACCESS.write().await) } else { None };
    run(dir, args).await
}

async fn git(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
    Some(git_output(dir, args).await?.stdout)
}

async fn git_output(dir: &Path, args: &[&str]) -> Option<std::process::Output> {
    let output = async_command()
        .envs(crate::cloud_logins::github_environment())
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .await
        .ok()?;
    output.status.success().then_some(output)
}

fn parse(output: &[u8], prefix: &Path) -> Status {
    let relative = |path: &str| crate::paths::wire(crate::paths::from_wire(path).strip_prefix(prefix).ok()?);
    let mut status = Status { is_repo: true, is_root: prefix.as_os_str().is_empty(), ..Status::default() };
    let (mut head, mut oid) = (None, None);
    let mut changes = BTreeMap::new();
    let mut records = output.split(|&byte| byte == 0).map(String::from_utf8_lossy);
    while let Some(record) = records.next() {
        let fields = |count| record.splitn(count, ' ').collect::<Vec<_>>();
        let (kind, path, from) = match record.split_once(' ') {
            Some(("#", header)) => {
                if let Some(name) = header.strip_prefix("branch.head ") {
                    head = Some(name.to_owned());
                } else if let Some(commit) = header.strip_prefix("branch.oid ") {
                    status.head = (commit != "(initial)").then(|| commit.to_owned());
                    oid = Some(commit.chars().take(7).collect());
                } else if let Some(upstream) = header.strip_prefix("branch.upstream ") {
                    status.upstream = Some(upstream.to_owned());
                } else if let Some(counts) = header.strip_prefix("branch.ab ") {
                    let mut counts = counts.split(' ').map(|count| count.get(1..).and_then(|count| count.parse().ok()).unwrap_or(0));
                    (status.ahead, status.behind) = (counts.next().unwrap_or(0), counts.next().unwrap_or(0));
                }
                continue;
            }
            Some(("1", _)) => {
                let [_, xy, submodule, .., path] = fields(9)[..] else { continue };
                let Some(path) = relative(path) else { continue };
                if submodule.starts_with("SC") {
                    status.moved.push(path.clone());
                }
                sides(&mut status, xy, &path, None);
                match (xy.contains('A'), xy.contains('D')) {
                    (true, true) => continue,
                    (true, false) => (Kind::Added, path, None),
                    (false, true) => (Kind::Deleted, path, None),
                    (false, false) => (Kind::Modified, path, None),
                }
            }
            Some(("2", _)) => {
                let [_, xy, .., path] = fields(10)[..] else { continue };
                let Some(from) = records.next() else { break };
                let (Some(path), from) = (relative(path), relative(&from)) else { continue };
                sides(&mut status, xy, &path, from.clone());
                match (xy.starts_with('C'), xy.ends_with('D')) {
                    (true, true) => continue,
                    (true, false) => (Kind::Added, path, None),
                    (false, true) => match from {
                        Some(from) => (Kind::Deleted, from, None),
                        None => continue,
                    },
                    (false, false) => (Kind::Renamed, path, from),
                }
            }
            Some(("u", _)) => {
                let [_, _, _, _, ours, .., path] = fields(11)[..] else { continue };
                let Some(path) = relative(path) else { continue };
                status.conflicted.push(Change { path: path.clone(), kind: Kind::Conflicted, from: None, blob: None });
                (if ours == "000000" { Kind::Added } else { Kind::Modified }, path, None)
            }
            Some(("?", path)) => {
                let Some(path) = relative(path) else { continue };
                status.unstaged.push(Change { path: path.clone(), kind: Kind::Untracked, from: None, blob: None });
                (Kind::Untracked, path, None)
            }
            _ => continue,
        };
        match changes.entry(path.clone()) {
            Entry::Vacant(entry) => {
                entry.insert(Change { path, kind, from, blob: None });
            }
            // Removed from the index yet still on disk, the path is listed both deleted and untracked.
            Entry::Occupied(mut entry) => entry.get_mut().kind = Kind::Modified,
        }
    }
    status.detached = head.as_deref() == Some("(detached)");
    status.branch = if status.detached { oid } else { head };
    status.changes = changes.into_values().collect();
    for list in [&mut status.staged, &mut status.unstaged, &mut status.conflicted] {
        list.sort_by(|a, b| a.path.cmp(&b.path));
    }
    status
}

/// Records one porcelain entry's index (X) and worktree (Y) halves.
fn sides(status: &mut Status, xy: &str, path: &str, from: Option<String>) {
    let mut codes = xy.chars();
    let (staged, unstaged) = (codes.next().unwrap_or('.'), codes.next().unwrap_or('.'));
    let change = |kind, from| Change { path: path.to_owned(), kind, from, blob: None };
    match staged {
        '.' => {}
        'A' | 'C' => status.staged.push(change(Kind::Added, None)),
        'D' => status.staged.push(change(Kind::Deleted, None)),
        'R' => status.staged.push(change(Kind::Renamed, from)),
        _ => status.staged.push(change(Kind::Modified, None)),
    }
    match unstaged {
        '.' => {}
        'A' => status.unstaged.push(change(Kind::Added, None)),
        'D' => status.unstaged.push(change(Kind::Deleted, None)),
        _ => status.unstaged.push(change(Kind::Modified, None)),
    }
}

/// Each open Project's git status, read by its throttle once per change while a Device is connected and served to
/// every Device from that read.
#[derive(Clone)]
pub struct Git {
    changed: broadcast::Sender<Changed>,
    throttles: Arc<Mutex<HashMap<String, Throttle>>>,
    devices: watch::Receiver<usize>,
}

struct Throttle {
    signal: mpsc::UnboundedSender<bool>,
    status: watch::Sender<Option<Status>>,
}

impl Git {
    pub fn subscribe(&self) -> broadcast::Receiver<Changed> {
        self.changed.subscribe()
    }

    /// Has the Project read again after git changed it; Devices hear `git.changed` once that read is shared.
    pub fn reread(&self, id: &str) {
        match self.throttles.lock().unwrap().get(id) {
            Some(throttle) => {
                let _ = throttle.signal.send(true);
            }
            None => {
                let _ = self.changed.send(Changed { project_id: id.to_owned() });
            }
        }
    }

    /// The shared status while throttles keep it fresh, that is while a Device is connected; otherwise a new read.
    async fn status(&self, id: &str, dir: &Path) -> Status {
        let shared = self.throttles.lock().unwrap().get(id).map(|throttle| throttle.status.clone());
        if *self.devices.borrow() > 0
            && let Some(status) = shared.as_ref().and_then(|shared| shared.borrow().clone())
        {
            return status;
        }
        let status = read(dir).await.unwrap_or_default();
        if let Some(shared) = shared {
            shared.send_if_modified(|current| {
                let empty = current.is_none();
                if empty {
                    *current = Some(status.clone());
                }
                empty
            });
        }
        status
    }
}

pub fn spawn(
    mut projects: watch::Receiver<List>,
    disk: &broadcast::Sender<watcher::Changed>,
    mut devices: watch::Receiver<usize>,
) -> Git {
    let (changes, _) = broadcast::channel(256);
    let git = Git { changed: changes.clone(), throttles: Arc::default(), devices: devices.clone() };
    let throttles = Arc::clone(&git.throttles);
    let mut disk = disk.subscribe();
    projects.mark_changed();
    let mut connected = *devices.borrow_and_update();
    tokio::spawn(async move {
        let signal = |git: bool| {
            for throttle in throttles.lock().unwrap().values() {
                let _ = throttle.signal.send(git);
            }
        };
        loop {
            tokio::select! {
                opened = projects.changed() => {
                    if opened.is_err() {
                        break;
                    }
                    let list = projects.borrow_and_update().clone();
                    let mut throttles = throttles.lock().unwrap();
                    throttles.retain(|id, _| list.iter().any(|project| project.id == *id));
                    for project in list.iter() {
                        if !throttles.contains_key(&project.id) {
                            throttles.insert(project.id.clone(), throttle(project.clone(), changes.clone(), devices.clone()));
                        }
                    }
                }
                changed = disk.recv() => match changed {
                    Ok(changed) => {
                        if let Some(throttle) = throttles.lock().unwrap().get(&changed.project_id) {
                            let _ = throttle.signal.send(changed.git);
                        }
                    }
                    Err(RecvError::Lagged(_)) => signal(true),
                    Err(RecvError::Closed) => break,
                },
                Ok(()) = devices.changed() => {
                    let count = *devices.borrow_and_update();
                    if connected == 0 && count > 0 {
                        signal(false);
                    }
                    connected = count;
                }
            }
        }
    });
    git
}

/// Reads the Project on each batch of signals while a Device is connected, at most once per THROTTLE, sharing the
/// result before telling Devices. Without a Device it drops the shared status instead, remembering whether git changed.
fn throttle(project: Project, changed: broadcast::Sender<Changed>, devices: watch::Receiver<usize>) -> Throttle {
    let (signal, mut signals) = mpsc::unbounded_channel();
    let (status, _) = watch::channel(None);
    let shared = status.clone();
    tokio::spawn(async move {
        let dir = PathBuf::from(&project.path);
        let mut repo = Repo::default();
        let mut missed = false;
        while let Some(mut git) = signals.recv().await {
            while let Ok(more) = signals.try_recv() {
                git |= more;
            }
            if *devices.borrow() == 0 {
                missed |= git;
                shared.send_replace(None);
                continue;
            }
            git |= std::mem::take(&mut missed);
            let read = repo.read(&dir, git).await.unwrap_or_default();
            let differs = shared.borrow().as_ref() != Some(&read);
            shared.send_replace(Some(read));
            if git || differs {
                let _ = changed.send(Changed { project_id: project.id.clone() });
            }
            sleep(THROTTLE).await;
        }
    });
    Throttle { signal, status }
}
