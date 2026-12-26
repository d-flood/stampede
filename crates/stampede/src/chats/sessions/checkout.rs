use super::*;
use crate::chats::{NativeSession, Unresumable, now};
use crate::projects::{self, Checkout};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Identity {
    host: String,
    main: PathBuf,
    common: PathBuf,
    repository: String,
    root: PathBuf,
    tree: String,
    admin: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Record {
    identity: Identity,
    cwd: PathBuf,
    verified: u64,
    sequence: Option<u64>,
    #[serde(default)]
    unresolved: bool,
    #[serde(default)]
    project: Option<PathBuf>,
    #[serde(default)]
    parent: Option<PathBuf>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Recovery {
    pub path: PathBuf,
    pub token: String,
    pub fork: bool,
}

impl Identity {
    fn capture(host: &str, checkout: &Checkout) -> io::Result<Self> {
        Ok(Self {
            host: host.to_owned(), main: checkout.main.clone(), common: checkout.common.clone(),
            repository: platform::identity(&checkout.common)?,
            root: checkout.root.clone(), tree: platform::identity(&checkout.root)?,
            admin: platform::identity(&checkout.admin)?,
        })
    }
}

/// Which directory of this Host a Project was, so that nothing put at its path later can pass for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Proof {
    pub path: PathBuf,
    host: String,
    folder: String,
    /// Absent for a plain folder.
    checkout: Option<Identity>,
}

/// Why a proven directory can't be acted on.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Lost {
    Missing,
    /// Something else is at its path.
    Replaced,
}

impl Lost {
    pub fn reason(self, path: &Path) -> String {
        match self {
            Self::Missing => format!("{} is missing.", path.display()),
            Self::Replaced => format!("{} is no longer the checkout this was for.", path.display()),
        }
    }
}

fn family(host: &str, identity: &str) -> String {
    crate::files::hash(format!("{host}\0{identity}").as_bytes())[..16].to_owned()
}

/// Whether what is at a path now is in a family, if anything is.
fn present(host: &str, wanted: &str, path: &Path) -> Option<bool> {
    path.is_dir().then(|| platform::identity(crate::git::common_dir_sync(path).as_deref().unwrap_or(path)).is_ok_and(|identity| family(host, &identity) == wanted))
}

impl Proof {
    /// Names its repository, which its local worktrees share and a clone doesn't. A plain folder is a family of its own.
    pub fn family(&self) -> String {
        family(&self.host, self.checkout.as_ref().map_or(&self.folder, |checkout| &checkout.repository))
    }

    /// The family its main checkout was before it became a repository.
    pub fn origin(&self) -> Option<String> {
        self.checkout.as_ref().and_then(|checkout| platform::identity(&checkout.main).ok()).map(|identity| family(&self.host, &identity))
    }

    /// The directory that stands for its whole family.
    pub fn main(&self) -> &Path {
        self.checkout.as_ref().map_or(&self.path, |checkout| &checkout.main)
    }

    pub fn id(&self) -> String {
        projects::id(&self.path.to_string_lossy())
    }

    /// Whether this and `other` are one directory, though it may have moved.
    pub fn same(&self, other: &Self) -> bool {
        self.host == other.host && self.folder == other.folder && self.family() == other.family()
    }

    pub fn lost(&self, host: &str) -> Option<Lost> {
        match crate::paths::canonicalize(&self.path) {
            Ok(found) if found == self.path && found.is_dir() => {}
            Ok(_) => return Some(Lost::Replaced),
            Err(_) => return Some(Lost::Missing),
        }
        let is = |path: &Path, identity: &str| platform::identity(path).is_ok_and(|found| found == identity);
        let holds = self.host == host && is(&self.path, &self.folder) && self.checkout.as_ref().is_none_or(|checkout| {
            is(&checkout.common, &checkout.repository) && is(&checkout.root, &checkout.tree)
                && crate::git::common_dir_sync(&self.path).as_ref() == Some(&checkout.common)
        });
        (!holds).then_some(Lost::Replaced)
    }
}

impl Record {
    fn capture(host: &str, checkout: &Checkout) -> io::Result<Self> {
        let identity = Identity::capture(host, checkout)?;
        Ok(Self {
            identity, cwd: checkout.cwd.clone(), verified: now(), sequence: None, unresolved: false,
            project: Some(checkout.project.clone()), parent: checkout.parent.clone(),
        })
    }

    pub(super) fn scope(&self) -> (String, String) {
        let directory = self.project.as_ref().unwrap_or(&self.identity.root);
        let parent = self.parent.as_ref().unwrap_or_else(|| if self.project.is_some() { directory } else { &self.identity.main });
        (projects::id(&parent.to_string_lossy()), directory.to_string_lossy().into_owned())
    }

    fn local(&self, host: &str) -> bool {
        let id = &self.identity;
        id.host == host && platform::identity(&id.common).is_ok_and(|repo| repo == id.repository)
    }

    async fn inspect(&self, host: &str, path: &Path) -> Option<(Checkout, Self)> {
        if !self.local(host) { return None; }
        let mut checkout = Projects::inspect(&self.identity.main, path).await.ok()?;
        if let Some(project) = self.project.iter().chain(self.parent.iter())
            .find(|project| project.starts_with(&checkout.root) && checkout.cwd.starts_with(project)) {
            checkout.project.clone_from(project);
        }
        if checkout.parent.is_some() && let Some(parent) = self.parent.as_ref().or_else(|| {
            (self.identity.main == self.identity.root).then_some(self.project.as_ref()).flatten()
        }) && parent.starts_with(&checkout.main) && parent.is_dir() {
            checkout.parent = Some(parent.clone());
        }
        let next = Self::capture(host, &checkout).ok()?;
        let id = &next.identity;
        (id.main == self.identity.main && id.common == self.identity.common && id.repository == self.identity.repository)
            .then_some((checkout, next))
    }

    fn token(&self, candidate: &Self) -> io::Result<String> {
        Ok(Base64UrlUnpadded::encode_string(&Sha256::digest(serde_json::to_vec(&(self, &candidate.identity))?)))
    }
}

fn read(archive: &Connection, key: &SessionKey) -> io::Result<Option<Record>> {
    let bytes: Option<Vec<u8>> = archive.query_row("SELECT checkout FROM checkouts WHERE agent=? AND store=? AND session_id=?",
        params![key.agent.name(), key.store, key.session_id], |row| row.get(0)).optional().map_err(io::Error::other)?;
    bytes.map(|bytes| serde_json::from_slice(&bytes).map_err(io::Error::other)).transpose()
}

pub(super) fn records(archive: &Connection, key: &Store) -> io::Result<HashMap<String, Record>> {
    let mut query = archive.prepare("SELECT session_id, checkout FROM checkouts WHERE agent=? AND store=?").map_err(io::Error::other)?;
    let rows = query.query_map(params![key.0.name(), key.1], |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))).map_err(io::Error::other)?;
    rows.map(|row| {
        let (session, bytes) = row.map_err(io::Error::other)?;
        Ok((session, serde_json::from_slice(&bytes)?))
    }).collect()
}

impl Sessions {
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Proves which directory is at a Project's path now.
    pub async fn prove(&self, path: &Path) -> io::Result<Proof> {
        let gone = || io::Error::other(format!("{} is no longer a directory on this Host.", path.display()));
        if !crate::paths::local(path) || !crate::paths::canonicalize(path).is_ok_and(|found| found == path && found.is_dir()) { return Err(gone()); }
        let checkout = match crate::git::common_dir(path).await {
            // A bare repository is itself the directory its worktrees share.
            Some(common) if common != path => Some(Projects::inspect(path, path).await.map_err(io::Error::other)?),
            _ => None,
        };
        Ok(Proof {
            path: path.to_owned(), host: self.host.clone(), folder: platform::identity(path)?,
            checkout: checkout.as_ref().map(|checkout| Identity::capture(&self.host, checkout)).transpose()?,
        })
    }

    /// Every directory that is verifiably of `family` now, among the worktrees of `last` and the open Projects.
    pub async fn relatives(&self, family: &str, last: &Proof) -> Vec<Proof> {
        let mut found = Vec::new();
        for project in self.projects.list().iter() {
            if let Ok(proof) = self.prove(Path::new(&project.path)).await && proof.family() == family { found.push(proof); }
        }
        let common = found.iter().chain([last]).filter_map(|proof| proof.checkout.as_ref())
            .find(|checkout| platform::identity(&checkout.common).is_ok_and(|repository| repository == checkout.repository)).map(|checkout| checkout.common.clone());
        let mut paths = vec![last.path.clone()];
        if let Some(common) = common && let Ok(list) = crate::git::run_alone(&common, &["worktree", "list", "--porcelain", "-z"]).await {
            paths.extend(list.split("\0\0").filter_map(|tree| tree.split('\0').next()?.strip_prefix("worktree ")).map(|path| crate::paths::native(PathBuf::from(path))));
        }
        for path in paths {
            if found.iter().any(|proof| proof.path == path) { continue; }
            if let Ok(proof) = self.prove(&path).await && proof.family() == family { found.push(proof); }
        }
        found
    }

    /// The Projects this Host has known in a family, with the worktrees of it that are gone, and the paths filed under them that something else took over.
    pub async fn kin(&self, family: &str) -> io::Result<(Vec<Known>, Vec<PathBuf>)> {
        let (known, host, wanted) = (self.known().await?, self.host.clone(), family.to_owned());
        tokio::task::spawn_blocking(move || {
            let now = |project: &Known| present(&host, &wanted, Path::new(&project.path));
            let judged: Vec<_> = known.into_iter().map(|project| (now(&project), project)).collect();
            let present: std::collections::HashSet<_> = judged.iter().filter(|(kin, _)| *kin == Some(true)).map(|(_, project)| project.id.clone()).collect();
            let (mut kin, mut strangers) = (Vec::new(), Vec::new());
            for (now, mut project) in judged {
                let parent = project.parent.as_ref().is_some_and(|parent| present.contains(parent));
                if now.unwrap_or(parent) {
                    // Without its parent here, it would admit another family's history.
                    if !parent { project.parent = None; }
                    kin.push(project);
                } else if parent {
                    strangers.push(PathBuf::from(project.path));
                }
            }
            (kin, strangers)
        }).await.map_err(io::Error::other)
    }

    /// Whether one of the `known` Projects is in a family, as `kin` decides it.
    pub fn related(&self, family: &str, project: &Known, known: &[Known]) -> bool {
        let now = |project: &Known| present(&self.host, family, Path::new(&project.path));
        now(project).unwrap_or_else(|| project.parent.as_ref().and_then(|parent| known.iter().find(|other| other.id == *parent)).and_then(now) == Some(true))
    }

    async fn record(&self, key: &SessionKey) -> io::Result<Option<Record>> {
        let key = key.clone();
        self.write(move |_, archive| read(archive, &key)).await
    }

    async fn save_checkout(&self, key: SessionKey, previous: Option<Record>, record: Record) -> io::Result<()> {
        self.write(move |index, archive| {
            if read(archive, &key)? != previous {
                return Err(io::Error::other("The Session moved again. Reopen it to check its checkout."));
            }
            archive.execute("INSERT OR REPLACE INTO checkouts VALUES (?, ?, ?, ?)",
                params![key.agent.name(), key.store, key.session_id, serde_json::to_vec(&record)?]).map_err(io::Error::other)?;
            let (project, directory) = record.scope();
            index.execute("UPDATE sessions SET project=?, directory=? WHERE agent=? AND store=? AND session_id=?",
                params![project, directory, key.agent.name(), key.store, key.session_id]).map_err(io::Error::other)?;
            Ok(())
        }).await?;
        self.notify();
        Ok(())
    }

    pub(in crate::chats) async fn remember_checkout(&self, key: SessionKey, checkout: &Checkout) -> io::Result<()> {
        let record = Record::capture(&self.host, checkout)?;
        let old = self.record(&key).await?;
        self.save_checkout(key, old, record).await
    }

    pub(in crate::chats) async fn remember_start(&self, chat: &Chat) -> io::Result<()> {
        let Owner::Project(owner) = &chat.owner else { return Ok(()) };
        if chat.duty.is_some() || chat.parent.is_some() || chat.forking
            || !chat.cwd.ancestors().any(|path| path.join(".git").is_file()) { return Ok(()); }
        let Some(key) = chat.session_key() else { return Ok(()) };
        if self.record(&key).await?.is_some() { return Ok(()); }
        let checkout = self.projects.checkout(owner, &chat.cwd).await.map_err(io::Error::other)?;
        if checkout.admin != checkout.common {
            self.save_checkout(key, None, Record::capture(&self.host, &checkout)?).await?;
        }
        Ok(())
    }

    pub(in crate::chats) async fn mismatch(&self, key: SessionKey, owner: &str, cwd: &Path) -> io::Result<()> {
        let previous = self.record(&key).await?;
        let mut record = match &previous {
            Some(old) => old.clone(),
            None => {
                let checkout = self.projects.checkout(owner, cwd).await.map_err(io::Error::other)?;
                Record::capture(&self.host, &checkout)?
            }
        };
        record.unresolved = true;
        record.verified = now();
        record.sequence = None;
        self.save_checkout(key, previous, record).await
    }

    async fn missing_source(&self, chat: &Chat) -> io::Result<Record> {
        let projects = self.projects.list();
        let owner = projects.iter().find(|project| chat.owner == Owner::Project(project.id.clone()))
            .ok_or_else(|| io::Error::other("The Project closed."))?;
        let parent = owner.worktree.as_ref().and_then(|tree| projects.iter().find(|project| project.id == tree.parent)).unwrap_or(owner);
        let path = Path::new(&parent.path);
        let checkout = Projects::inspect(path, path).await.map_err(io::Error::other)?;
        let mut source = Record::capture(&self.host, &checkout)?;
        source.verified = 0;
        Ok(source)
    }

    async fn reconcile(&self, catalogue: &opencode::Catalogue, key: &SessionKey, old: Record) -> io::Result<Record> {
        let (sequence, latest) = catalogue.latest_move(&key.session_id, old.sequence).await?;
        let Some((created, cwd)) = latest else {
            if sequence == old.sequence { return Ok(old); }
            let next = Record { sequence, ..old.clone() };
            self.save_checkout(key.clone(), Some(old), next.clone()).await?;
            return Ok(next);
        };
        // Live transitions arrive before the catalogue can anchor them in the native event log.
        let mut next = if old.sequence.is_none() && created <= old.verified {
            if cwd != old.cwd { return Ok(old); }
            old.clone()
        } else {
            let Some((checkout, next)) = old.inspect(&self.host, &cwd).await else { return Ok(old) };
            if old.identity.root == next.identity.root && old.identity != next.identity { return Ok(old); }
            if self.projects.list().iter().any(|p| Path::new(&p.path) == checkout.root) {
                self.projects.adopt(&checkout).map_err(io::Error::other)?;
            }
            next
        };
        next.sequence = sequence;
        self.save_checkout(key.clone(), Some(old), next.clone()).await?;
        Ok(next)
    }

    pub(super) async fn reconcile_catalogue(&self, catalogue: &opencode::Catalogue, store: &Store, target: Option<&str>,
        listed: &mut Vec<NativeSession>, previous: &HashMap<String, Row>) -> io::Result<()> {
        let records = records(&read_connection(&self.dir.join("archive.sqlite"))?, store)?;
        if records.is_empty() { return Ok(()); }
        let positions: HashMap<_, _> = listed.iter().enumerate().map(|(i, row)| (row.session_id.clone(), i)).collect();
        for (session_id, old) in records {
            if target.is_some_and(|id| id != session_id) { continue; }
            let key = SessionKey { agent: store.0, store: store.1.clone(), session_id };
            let row = match positions.get(&key.session_id) {
                Some(&index) => &listed[index],
                None => {
                    let Some(row) = catalogue.by_id(&key.session_id).await? else { continue };
                    listed.push(row);
                    listed.last().unwrap()
                }
            };
            let changed = previous.get(&key.session_id).is_none_or(|prev| prev.updated_at != row.updated_at as i64);
            if (old.sequence.is_none() || changed || Path::new(&row.directory) != old.cwd) && old.local(&self.host)
                && let Err(error) = self.reconcile(catalogue, &key, old).await {
                eprintln!("cannot verify Session move: {error}");
            }
        }
        Ok(())
    }

    pub(in crate::chats) async fn verify(&self, chat: &mut Chat, opening: bool) -> io::Result<()> {
        let Owner::Project(owner) = &chat.owner else { return Ok(()) };
        if chat.duty.is_some() || chat.parent.is_some() { return Ok(()); }
        let Some(key) = chat.session_key() else { return Ok(()) };
        let mut record = match self.record(&key).await? {
            Some(record) => record,
            None if chat.gone || !chat.cwd.is_dir() => {
                chat.location_error = Some(format!("This checkout is missing. Choose where to continue. {}", chat.cwd.display()));
                chat.recovery = Some(match self.missing_source(chat).await {
                    Ok(source) => self.choices(&source, true).await?,
                    Err(_) => Vec::new(),
                });
                return Ok(());
            }
            None if opening && chat.ended.is_none() && chat.cwd.join(".git").is_file() => {
                let checkout = self.projects.checkout(owner, &chat.cwd).await.map_err(io::Error::other)?;
                if checkout.admin == checkout.common { return Ok(()); }
                let record = Record::capture(&self.host, &checkout)?;
                self.save_checkout(key.clone(), None, record.clone()).await?;
                record
            }
            None => return Ok(()),
        };
        let mut native = None;
        if chat.agent == Agent::Opencode && chat.ended.is_none() && record.local(&self.host) {
            let rigs = self.config.borrow().rigs.clone();
            if let Some(rig) = matching_rig(&rigs, chat.agent, &key.store, Some(&chat.rig))
                && let Ok(catalogue) = opencode::Catalogue::open(self.dir.parent().unwrap(), &rig.env).await
                && let Ok(current) = self.reconcile(&catalogue, &key, record.clone()).await {
                record = current;
                native = catalogue.by_id(&key.session_id).await.ok().flatten().map(|row| canonical(Path::new(&row.directory)));
            }
        }
        let valid = record.inspect(&self.host, &record.cwd).await
            .filter(|(_, actual)| actual.identity == record.identity && actual.cwd == record.cwd);
        let supported = chat.ended.is_some() || chat.agent != Agent::Opencode || native.as_ref() == Some(&record.cwd);
        if !record.unresolved && let Some((checkout, _)) = &valid
            && (opening || chat.cwd == checkout.cwd && *owner == projects::id(&checkout.project.to_string_lossy())) {
            let project = self.projects.adopt(checkout).map_err(io::Error::other)?;
            chat.owner = Owner::Project(project.id);
            chat.cwd.clone_from(&checkout.cwd);
            chat.gone = false;
            chat.moved = true;
            if supported {
                chat.location_error = None;
                chat.recovery = None;
                return Ok(());
            }
        }
        if opening && valid.is_none() && let Some(parent) = self.projects.list().iter().find(|p| Path::new(&p.path) == record.parent.as_ref().unwrap_or(&record.identity.main)) {
            chat.owner = Owner::Project(parent.id.clone());
            chat.cwd.clone_from(&record.cwd);
        }
        chat.location_error = Some(if record.unresolved {
            "Stampede couldn’t verify Main’s last location. Choose where to continue.".to_owned()
        } else if valid.is_none() {
            format!("Stampede can’t verify this checkout. It may have been removed or replaced. {}", record.cwd.display())
        } else if !supported {
            "The Agent can’t resume this Session in its verified checkout.".to_owned()
        } else {
            format!("This Session moved to {}. Choose where to continue.", record.cwd.display())
        });
        let fork = chat.ended.is_some() || !matches!(chat.agent, Agent::Codex | Agent::ClaudeCode | Agent::Copilot);
        let mut choices = self.choices(&record, fork).await?;
        if supported && valid.is_some() && chat.ended.is_none() && chat.agent == Agent::Opencode {
            if let Some(choice) = choices.iter_mut().find(|choice| choice.path == record.identity.root) {
                choice.fork = false;
                choice.path.clone_from(&record.cwd);
            }
        }
        chat.recovery = Some(choices);
        Ok(())
    }

    pub(in crate::chats) async fn resume_failure(&self, chat: &Chat, error: io::Error) -> io::Error {
        if let Some(key) = chat.session_key() && let Ok(Some(record)) = self.record(&key).await
            && let Ok(choices) = self.choices(&record, true).await {
            return io::Error::other(Unresumable::Checkout(format!("The Agent couldn’t resume this Session here. {error}"), choices));
        }
        error
    }

    async fn choices(&self, record: &Record, fork: bool) -> io::Result<Vec<Recovery>> {
        let mut choices = Vec::new();
        if record.local(&self.host) && let Ok(list) = crate::git::run_alone(&record.identity.main, &["worktree", "list", "--porcelain", "-z"]).await {
            for path in list.split("\0\0").filter_map(|tree| tree.split('\0').next()?.strip_prefix("worktree ")) {
                let path = crate::paths::native(PathBuf::from(path));
                let Some((_, candidate)) = record.inspect(&self.host, &path).await else { continue };
                if candidate.identity.root != path { continue; }
                choices.push(Recovery { path, token: record.token(&candidate)?, fork });
            }
        }
        Ok(choices)
    }

    pub(in crate::chats) async fn choose_checkout(&self, chat: &Chat, token: &str, fork: bool) -> io::Result<(Owner, PathBuf)> {
        let invalid = || io::Error::other("That checkout is no longer available. Reopen the Session to check again.");
        let choice = chat.recovery.as_ref().and_then(|options| options.iter().find(|o| o.token == token && o.fork == fork)).ok_or_else(invalid)?;
        let key = chat.session_key().ok_or_else(invalid)?;
        let record = match self.record(&key).await? {
            Some(record) => record,
            None if fork && (chat.gone || !chat.cwd.is_dir()) => self.missing_source(chat).await?,
            None => return Err(invalid()),
        };
        let (checkout, next) = record.inspect(&self.host, &choice.path).await.ok_or_else(invalid)?;
        if record.token(&next)? != token || !fork && chat.ended.is_some() { return Err(invalid()); }
        let project = self.projects.adopt(&checkout).map_err(io::Error::other)?;
        if !fork && (record.unresolved || next.identity != record.identity || next.cwd != record.cwd) {
            self.save_checkout(key, Some(record), next).await?;
        }
        Ok((Owner::Project(project.id), checkout.cwd))
    }
}
