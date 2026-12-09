use std::{path::Path, time::Duration};

use tokio::time::timeout;

use super::{Runs, Slot, Starting, discard, epic_branch, submodules, ticket_branch};
use crate::{
    chats::Chat,
    epics::{Event, Status},
    git,
    holder::Owner,
    projects::{Kind, Project, Role, Worktree},
};

pub enum Refusal {
    Unmerged(String),
    Refused(String),
}

impl Runs {
    pub(crate) async fn repository_root(&self, project_id: &str) -> Result<Project, String> {
        let projects = self.projects.list();
        let project = projects.iter().find(|project| project.id == project_id).ok_or_else(|| format!("Project {project_id} is not open"))?;
        match git::run(Path::new(&project.path), &["rev-parse", "--show-toplevel"]).await {
            Ok(toplevel) if Path::new(&toplevel) == Path::new(&project.path) => Ok(project.clone()),
            _ => Err(format!("{} is not the root of a git repository", project.path)),
        }
    }

    pub async fn create_worktree(&self, project_id: &str, branch: Option<&str>, from: &str) -> Result<String, String> {
        let project = self.repository_root(project_id).await?;
        let checkout = Path::new(&project.path);
        let (branch, existing, track) = branch_spec(checkout, branch, from).await?;
        self.cloud_hosts.guard_branch(&self.projects, checkout, branch).await?;
        let parent = project.worktree.as_ref().map_or(&project.id, |worktree| &worktree.parent);
        let path = Path::new(&self.worktrees).join("_branches").join(parent).join(branch_folder(branch)).display().to_string();
        if Path::new(&path).exists() {
            return Err(format!("{path} already exists"));
        }
        if existing {
            git::run_alone(checkout, &["worktree", "add", "-q", &path, branch]).await?;
        } else {
            git::run_alone(checkout, &["worktree", "add", "-q", track, "-b", branch, &path, from]).await?;
        }
        if let Err(error) = submodules::init(Path::new(&path), checkout).await {
            if !existing {
                discard(&project.path, &path, branch).await;
            } else if let Err(removal) = git::run_alone(checkout, &["worktree", "remove", "--force", &path]).await {
                eprintln!("cannot discard {path}: {removal}");
            }
            return Err(format!("Stampede could not check out the submodules of the new worktree: {error}"));
        }
        let worktree = Worktree { parent: parent.clone(), kind: Kind::Branch { branch: branch.to_owned(), existing } };
        Ok(self.projects.nest(&path, worktree).id)
    }

    /// A worktree beside the Project with HEAD detached at `commit`, named `name` or, when taken, `name-2`, `name-3`…
    pub async fn detach_worktree(&self, project_id: &str, name: &str, commit: &str) -> Result<String, String> {
        let project = self.repository_root(project_id).await?;
        let checkout = Path::new(&project.path);
        let parent = project.worktree.as_ref().map_or(&project.id, |worktree| &worktree.parent);
        let base = Path::new(&self.worktrees).join("_branches").join(parent).join(name).display().to_string();
        let path = (1..).map(|count| if count == 1 { base.clone() } else { format!("{base}-{count}") }).find(|path| !Path::new(path).exists()).unwrap();
        git::run_alone(checkout, &["worktree", "add", "-q", "--detach", &path, commit]).await?;
        if let Err(error) = submodules::init(Path::new(&path), checkout).await {
            if let Err(removal) = git::run_alone(checkout, &["worktree", "remove", "--force", &path]).await {
                eprintln!("cannot discard {path}: {removal}");
            }
            return Err(format!("Stampede could not check out the submodules of the new worktree: {error}"));
        }
        let worktree = Worktree { parent: parent.clone(), kind: Kind::Detached { commit: commit.to_owned() } };
        Ok(self.projects.nest(&path, worktree).id)
    }

    pub async fn move_chat(&self, chat_id: &str, branch: &str, move_changes: bool) -> Result<Chat, String> {
        let source = self.chats.movable(chat_id).map_err(|error| error.to_string())?;
        if self.epics.holding(chat_id).or_else(|| self.epics.resolving(chat_id)).or_else(|| self.epics.reviewing(chat_id)).is_some() {
            return Err("An Epic's Run owns this Chat.".to_owned());
        }
        let projects = self.projects.list();
        let Owner::Project(project_id) = &source.owner else { return Err("A Chat in the Drawer has no Project to branch.".to_owned()) };
        let project = projects.iter().find(|project| project.id == *project_id).ok_or("The Chat's Project is no longer open.")?;
        let checkout = Path::new(&project.path);
        if source.cwd != checkout {
            return Err("Only a Chat working in its Project's own checkout can move.".to_owned());
        }
        let status = git::read_own(checkout).await.ok_or_else(|| format!("{} is not a git repository", project.path))?;
        git::actions::settled(&status).map_err(|(_, reason)| reason)?;
        let base = git::run(checkout, &["rev-parse", "--abbrev-ref", "HEAD"]).await?;
        let commit = git::run(checkout, &["rev-parse", "HEAD"]).await?;
        let short = git::run(checkout, &["rev-parse", "--short", "HEAD"]).await?;
        let id = self.create_worktree(&project.id, Some(branch), &commit).await?;
        let path = self.projects.list().iter().find(|project| project.id == id).map(|project| project.path.clone()).ok_or("The new worktree is not open.")?;
        let abandon = async |error: String| {
            if let Err(Refusal::Unmerged(reason) | Refusal::Refused(reason)) = self.delete_worktree(&id, true).await {
                eprintln!("cannot discard {path}: {reason}");
            }
            Err(error)
        };
        let continuation = match &source.continuation {
            Some(path) => tokio::fs::read_to_string(path).await.ok(),
            None => None,
        };
        match timeout(Duration::from_secs(30), self.chats.stop(chat_id)).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return abandon(error.to_string()).await,
            Err(_) => return abandon("The Chat did not stop.".to_owned()).await,
        }
        let rigs = self.config.borrow().rigs.clone();
        let carried = if move_changes {
            match carry(checkout, Path::new(&path)).await {
                Ok(carried) => carried,
                Err(error) => {
                    if let Err(reopened) = self.chats.reopen(source, &rigs, continuation).await {
                        eprintln!("cannot reopen chat {chat_id}: {reopened}");
                    }
                    return abandon(format!("The uncommitted changes could not move: {error}")).await;
                }
            }
        } else { false };
        let from = if base == "HEAD" { format!("`{short}`") } else { format!("`{base}` at `{short}`") };
        let changes = if carried { ", and the uncommitted changes moved with it" } else { "" };
        let left_behind = if move_changes { "" } else { " Any uncommitted changes were left in the original checkout; do not assume earlier edits are present here." };
        let old = checkout.display();
        let note = format!(
            "FYI: Stampede moved this Chat to a new git worktree. The working directory is now `{path}`, on the new branch `{branch}`, cut from {from}{changes}.{left_behind} \
             Paths earlier in this conversation under `{old}` are now under `{path}`. Read and edit files only here, not in the original checkout."
        );
        self.chats.relocate(&source, &id, Path::new(&path), &note, &rigs, continuation).await.map_err(|error| format!("The worktree {path} is ready, but the Chat could not resume there: {error}"))
    }

    pub async fn delete_worktree(&self, project_id: &str, force: bool) -> Result<(), Refusal> {
        let projects = self.projects.list();
        let nested = projects.iter().find(|project| project.id == project_id).and_then(|project| Some((project, project.worktree.as_ref()?)));
        let Some((project, worktree)) = nested else {
            return Err(Refusal::Refused(format!("Project {project_id} is not a worktree")));
        };
        let checkout = projects.iter().find(|other| other.id == worktree.parent).map(|parent| parent.path.clone());
        let checkout = checkout.ok_or_else(|| Refusal::Refused(format!("The Project {} belongs to is not open.", project.path)))?;
        let path = Path::new(&project.path);
        let _cutting = self.cutting.lock().await;
        let (event, branch, since, _starting) = match &worktree.kind {
            Kind::Branch { branch, existing } => (None, (!existing).then(|| branch.clone()), None, None),
            Kind::Epic { epic, role } => {
                let (event, branch, starting) = self.hold(epic, *role, path)?;
                let since = matches!(role, Role::Reviewer(_)).then(|| epic_branch(epic));
                (event, branch, since, starting)
            }
            Kind::Detached { commit } => (None, None, Some(commit.clone()), None),
        };
        if !force && let Some(work) = unmerged(path, branch.as_deref(), since.as_deref()).await {
            return Err(Refusal::Unmerged(work));
        }
        git::run_alone(Path::new(&checkout), &["worktree", "remove", "--force", &project.path])
            .await
            .map_err(|error| Refusal::Refused(format!("git could not remove {}: {error}", project.path)))?;
        self.close_project(project_id);
        if let Some(branch) = &branch
            && let Err(error) = git::run_alone(Path::new(&checkout), &["branch", "-D", branch]).await
        {
            eprintln!("cannot delete {branch}: {error}");
        }
        if let (Some(event), Kind::Epic { epic, .. }) = (event, &worktree.kind)
            && let Err(error) = self.epics.record(epic, event)
        {
            eprintln!("cannot record the removal of {}: {error}", project.path);
        }
        Ok(())
    }

    fn hold(&self, slug: &str, role: Role, path: &Path) -> Result<(Option<Event>, Option<String>, Option<Starting>), Refusal> {
        let starting = match role {
            Role::Ticket(number) => Some(Starting::new(self, slug, Slot::Ticket(number)).map_err(Refusal::Refused)?),
            Role::Reviewer(number) => Some(Starting::new(self, slug, Slot::Reviewer(number)).map_err(Refusal::Refused)?),
            Role::Integration => None,
        };
        let epic = self.epics.get(slug).map_err(Refusal::Refused)?;
        let busy = |status: Status| matches!(status, Status::InProgress | Status::Merging);
        match role {
            Role::Integration => {
                if epic.run.is_some() {
                    return Err(Refusal::Refused(format!("{slug} has a live Run, which merges into it.")));
                }
                if let Some(number) = self.starting(slug).into_iter().find_map(|slot| match slot {
                    Slot::Ticket(number) => Some(number),
                    _ => None,
                }) {
                    return Err(Refusal::Refused(format!("{slug}/{number} is starting from it.")));
                }
                if let Some((number, ticket)) = epic.tickets.iter().find(|(_, ticket)| busy(ticket.status)) {
                    return Err(Refusal::Refused(format!("{slug}/{number} is {} and merges into it.", ticket.status)));
                }
                let event = (epic.integration.as_deref() == Some(path)).then_some(Event::IntegrationRemoved);
                Ok((event, Some(epic_branch(slug)), starting))
            }
            Role::Ticket(number) => {
                let event = match epic.tickets.get(&number).filter(|ticket| ticket.worktree.as_deref() == Some(path)) {
                    Some(ticket) if busy(ticket.status) => {
                        return Err(Refusal::Refused(format!("{slug}/{number} is {} in it.", ticket.status)));
                    }
                    Some(_) => Some(Event::WorktreeRemoved { ticket: number }),
                    None => None,
                };
                let name = path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
                Ok((event, Some(ticket_branch(slug, &name)), starting))
            }
            Role::Reviewer(number) => {
                let reviewing = epic.reviewing().is_some_and(|review| {
                    review
                        .reviewers
                        .iter()
                        .any(|reviewer| reviewer.number == number && !reviewer.done() && reviewer.worktree.as_deref() == Some(path))
                });
                if reviewing {
                    return Err(Refusal::Refused(format!("{slug}'s Reviewer {number} is reviewing in it.")));
                }
                Ok((None, None, starting))
            }
        }
    }
}

/// Work that deleting the worktree, and `branch` with it, would lose. A detached worktree's work is what HEAD gained
/// `since` the commit it was opened at.
async fn unmerged(path: &Path, branch: Option<&str>, since: Option<&str>) -> Option<String> {
    let args = match (branch, since) {
        (Some(branch), _) => Some(vec!["HEAD".to_owned(), branch.to_owned(), "--not".to_owned(), format!("--exclude={branch}")]),
        (None, Some(commit)) => Some(vec!["HEAD".to_owned(), "--not".to_owned(), commit.to_owned()]),
        (None, None) => None,
    };
    let ahead = async || match args {
        None => Ok(0),
        Some(args) => {
            let args: Vec<&str> = ["rev-list", "--count"].into_iter().chain(args.iter().map(String::as_str)).chain(["--branches", "--remotes"]).collect();
            git::run(path, &args).await.map(|ahead| ahead.parse::<usize>().unwrap_or_default())
        }
    };
    let (status, ahead) = match (submodules::status(path).await, ahead().await) {
        (Ok(status), Ok(ahead)) => (status, ahead),
        (Err(error), _) | (_, Err(error)) => {
            return Some(format!("Stampede could not tell whether it holds work no other branch has: {error}"));
        }
    };
    discard_warning(!status.is_empty(), ahead, branch)
}

pub(crate) fn discard_warning(dirty: bool, ahead: usize, branch: Option<&str>) -> Option<String> {
    let commits = match ahead {
        0 => None,
        1 => Some("1 commit no other branch has".to_owned()),
        count => Some(format!("{count} commits no other branch has")),
    };
    let work = match (!dirty, commits) {
        (true, None) => return None,
        (false, None) => "uncommitted changes".to_owned(),
        (true, Some(commits)) => commits,
        (false, Some(commits)) => format!("uncommitted changes and {commits}"),
    };
    let doomed = branch.map(|branch| format!(" and {branch}")).unwrap_or_default();
    Some(format!("It has {work}. Deleting it{doomed} discards them."))
}

async fn carry(from: &Path, to: &Path) -> Result<bool, String> {
    let stashed = async |dir: &Path| git::run(dir, &["rev-parse", "-q", "--verify", "refs/stash"]).await.ok();
    let before = stashed(from).await;
    git::run(from, &["stash", "push", "--include-untracked", "-q", "-m", "Stampede: moving a Chat to a new worktree"]).await?;
    // A push with nothing to stash still succeeds; popping then would take an older, unrelated stash.
    if stashed(from).await == before {
        return Ok(false);
    }
    if let Err(error) = git::run(to, &["stash", "pop", "--index", "-q"]).await {
        git::run(from, &["stash", "pop", "--index", "-q"]).await.map_err(|restored| format!("{error}; they are kept in git stash: {restored}"))?;
        return Err(error);
    }
    Ok(true)
}

fn branch_folder(branch: &str) -> String {
    let name = branch.replace('/', "-");
    #[cfg(windows)]
    {
        let name = name.replace(['<', '>', '"', '|', ':', '\\', '?', '*'], "-");
        let name = name.trim_end_matches(['.', ' ']);
        let stem = name.split('.').next().unwrap_or_default().to_ascii_uppercase();
        if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || ["COM", "LPT"].iter().any(|prefix| stem.strip_prefix(prefix).is_some_and(|number| matches!(number, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")))
        {
            return format!("_{name}");
        }
        name.to_owned()
    }
    #[cfg(unix)]
    name
}

pub(crate) async fn branch_spec<'a>(checkout: &Path, branch: Option<&'a str>, from: &'a str) -> Result<(&'a str, bool, &'static str), String> {
    if from.starts_with('-') || git::run(checkout, &["rev-parse", "-q", "--verify", &format!("{from}^{{commit}}")]).await.is_err() {
        return Err(format!("{from} is not a branch or commit"));
    }
    let exists = async |reference: String| git::run(checkout, &["show-ref", "-q", "--verify", &reference]).await.is_ok();
    let (branch, existing, track) = match branch {
        Some(branch) => (branch, false, "--no-track"),
        None if exists(format!("refs/heads/{from}")).await => (from, true, ""),
        None if exists(format!("refs/remotes/{from}")).await => (from.split_once('/').map_or(from, |(_, name)| name), false, "--track"),
        None => return Err(format!("{from} is not a branch")),
    };
    if branch.starts_with('-') || git::run(checkout, &["check-ref-format", "--branch", branch]).await.is_err() {
        return Err(format!("{branch} is not a valid branch name"));
    }
    Ok((branch, existing, track))
}
