use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use crate::{config::{expand, project_path}, git, paths};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<Worktree>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Worktree {
    pub parent: String,
    #[serde(flatten)]
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Kind {
    Epic { epic: String, role: Role },
    Branch {
        branch: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        existing: bool,
    },
    Detached { commit: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Integration,
    Ticket(u32),
    Reviewer(u32),
}

pub type List = Arc<Vec<Project>>;

pub(crate) struct Checkout {
    pub cwd: PathBuf,
    pub root: PathBuf,
    pub main: PathBuf,
    pub common: PathBuf,
    pub admin: PathBuf,
    pub project: PathBuf,
    pub parent: Option<PathBuf>,
    kind: Option<Kind>,
}

pub struct Projects {
    file: PathBuf,
    list: watch::Sender<List>,
    remember: Mutex<Option<Box<dyn Fn(Project) + Send + Sync>>>,
}

impl Projects {
    pub fn load(data_dir: &Path) -> io::Result<Self> {
        let file = data_dir.join("projects.json");
        let mut list: Vec<Project> = match fs::read(&file) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            bytes => serde_json::from_slice(&bytes?)?,
        };
        for project in &mut list {
            project.icon = icon(data_dir, &project.id);
        }
        Ok(Self { file, list: watch::Sender::new(Arc::new(list)), remember: Mutex::new(None) })
    }

    pub fn remember(&self, callback: impl Fn(Project) + Send + Sync + 'static) {
        let list = self.list.borrow();
        for project in list.iter() { callback(project.clone()); }
        *self.remember.lock().unwrap() = Some(Box::new(callback));
    }

    fn opened(&self, project: &Project) {
        if let Some(remember) = self.remember.lock().unwrap().as_ref() { remember(project.clone()); }
    }

    pub fn list(&self) -> List {
        self.list.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<List> {
        self.list.subscribe()
    }

    pub fn open(&self, path: &str) -> Result<(String, bool), String> {
        let path = directory(&expand(path.into()))?;
        let path = path.into_os_string().into_string().map_err(|_| "Path is not UTF-8")?;
        let id = id(&path);
        let mut added = false;
        self.change(|list| {
            if list.iter().any(|project| project.id == id) {
                return false;
            }
            let project = Project { icon: icon(self.file.parent().unwrap(), &id), id: id.clone(), path, worktree: None };
            added = true;
            self.opened(&project);
            list.push(project);
            true
        });
        Ok((id, added))
    }

    pub fn nest(&self, path: &str, worktree: Worktree) -> Project {
        let path = nested_path(path);
        let id = id(&path);
        let mut nested = Project { id: id.clone(), path, icon: None, worktree: Some(worktree) };
        self.change(|list| match list.iter().find(|project| project.id == id) {
            Some(open) => {
                nested = open.clone();
                false
            }
            None => {
                self.opened(&nested);
                list.push(nested.clone());
                true
            }
        });
        nested
    }

    pub(crate) async fn plain_descendant(&self, from: &str, directory: &Path) -> Option<(Project, PathBuf)> {
        if !directory.is_absolute() || !paths::local(directory) { return None; }
        let projects = self.list();
        let source = projects.iter().find(|p| p.id == from && p.worktree.is_none())?;
        let cwd = paths::canonicalize(directory).ok()?;
        if !paths::local(&cwd) || !cwd.starts_with(&source.path) || !cwd.is_dir() { return None; }
        for path in cwd.ancestors() {
            if path.join(".git").try_exists().ok()? { return None; }
        }
        git::common_dir(&cwd).await.is_none().then(|| (source.clone(), cwd))
    }

    pub(crate) async fn checkout(&self, from: &str, directory: &Path) -> Result<Checkout, String> {
        let projects = self.list();
        let source = projects.iter().find(|p| p.id == from).ok_or("The original Project closed.")?;
        let parent = match &source.worktree {
            Some(tree) => projects.iter().find(|p| p.id == tree.parent).ok_or("The parent Project closed.")?,
            None => source,
        };
        let mut checkout = Self::inspect(Path::new(&parent.path), directory).await?;
        if let Some(project) = [source, parent].into_iter().chain(projects.iter()).find(|project| {
            Path::new(&project.path).starts_with(&checkout.root) && checkout.cwd.starts_with(&project.path)
        }) {
            checkout.project = PathBuf::from(&project.path);
        }
        if checkout.parent.is_some() && Path::new(&parent.path) != checkout.main && Path::new(&parent.path).starts_with(&checkout.main)
            && git::run(Path::new(&parent.path), &["rev-parse", "--show-toplevel"]).await
                .is_ok_and(|root| paths::native(PathBuf::from(root.trim_end())) == checkout.main)
        {
            checkout.parent = Some(PathBuf::from(&parent.path));
        }
        Ok(checkout)
    }

    pub(crate) async fn inspect(repo: &Path, directory: &Path) -> Result<Checkout, String> {
        let invalid = "The destination is not a local checkout of this repository.";
        if !directory.is_absolute() || !paths::local(directory) { return Err(invalid.into()); }
        let cwd = paths::canonicalize(directory).map_err(|error| error.to_string())?;
        if !paths::local(&cwd) || !cwd.is_dir() { return Err(invalid.into()); }
        let common = git::common_dir(repo).await.ok_or(invalid)?;
        let location = git::run(&cwd, &["rev-parse", "--show-toplevel", "--absolute-git-dir", "--path-format=absolute", "--git-common-dir"]).await?;
        let mut lines = location.lines();
        let mut next = || paths::canonicalize(lines.next().ok_or(invalid)?).map_err(|_| invalid);
        let root = next()?;
        let admin = next()?;
        if next()? != common || !cwd.starts_with(&root) { return Err(invalid.into()); }
        let listing = git::run_alone(repo, &["worktree", "list", "--porcelain", "-z"]).await?;
        let mut trees = listing.split("\0\0").filter_map(|tree| {
            let (path, head) = tree.split_once('\0')?;
            Some((paths::native(PathBuf::from(path.strip_prefix("worktree ")?)), head))
        });
        let (main, first) = trees.next().ok_or(invalid)?;
        let main = if admin == common { root.clone() } else { paths::canonicalize(main).map_err(|_| invalid)? };
        let kind = if admin == common {
            None
        } else {
            let (_, head) = trees.find(|(path, _)| *path == root).ok_or(invalid)?;
            if admin.parent() != Some(common.join("worktrees").as_path()) { return Err(invalid.into()); }
            let back = fs::read_to_string(admin.join("gitdir")).map_err(|_| invalid)?;
            if paths::canonicalize(admin.join(back.trim_end())).map_err(|_| invalid)? != root.join(".git") { return Err(invalid.into()); }
            let kind = if let Some(branch) = head.split('\0').find_map(|line| line.strip_prefix("branch refs/heads/")) {
                Kind::Branch { branch: branch.to_owned(), existing: true }
            } else {
                let commit = head.split('\0').find_map(|line| line.strip_prefix("HEAD ")).ok_or(invalid)?;
                Kind::Detached { commit: commit.to_owned() }
            };
            Some(kind)
        };
        let parent = (kind.is_some() && !first.split('\0').any(|field| field == "bare")).then(|| main.clone());
        Ok(Checkout { cwd, project: root.clone(), root, main, common, admin, kind, parent })
    }

    pub(crate) fn adopt(&self, checkout: &Checkout) -> Result<Project, String> {
        let invalid = "Path is not UTF-8";
        let worktree = if let (Some(kind), Some(parent)) = (&checkout.kind, &checkout.parent)
            && checkout.project == checkout.root {
            let (parent, _) = self.open(parent.to_str().ok_or(invalid)?)?;
            Some(Worktree { parent, kind: kind.clone() })
        } else { None };
        let path = checkout.project.to_str().ok_or(invalid)?.to_owned();
        let id = id(&path);
        let mut adopted = Project { icon: icon(self.file.parent().unwrap(), &id), id, path, worktree };
        let mut result = Ok(());
        self.list.send_if_modified(|list| {
            let mut next = list.as_ref().clone();
            if let Some(open) = next.iter_mut().find(|p| p.id == adopted.id) {
                if open.worktree.is_some() || adopted.worktree.is_none() {
                    adopted = open.clone();
                    return false;
                }
                open.worktree.clone_from(&adopted.worktree);
                adopted = open.clone();
            } else {
                next.push(adopted.clone());
            }
            result = save(&self.file, &next);
            if result.is_err() { return false; }
            self.opened(&adopted);
            *list = Arc::new(next);
            true
        });
        result.map_err(|error| error.to_string())?;
        Ok(adopted)
    }

    pub fn close(&self, id: &str) {
        self.change(|list| {
            let before = list.len();
            list.retain(|project| project.id != id);
            list.len() != before
        });
    }

    pub fn icon_dir(&self) -> PathBuf {
        self.file.parent().unwrap().join("project-icons")
    }

    pub fn has_icon_choice(&self, id: &str) -> bool {
        self.icon_dir().join(format!("{id}.json")).exists()
    }

    pub fn set_icon(&self, id: &str, bytes: Option<&[u8]>, source: crate::project_icons::Source) -> io::Result<()> {
        let mut result = Ok(());
        self.change(|list| {
            let Some(project) = list.iter_mut().find(|project| project.id == id) else {
                result = Err(io::Error::new(io::ErrorKind::NotFound, "Project is not open"));
                return false;
            };
            // A saved null is an explicit choice to keep initials.
            if source == crate::project_icons::Source::Automatic && self.has_icon_choice(id) {
                return false;
            }
            let save = || -> io::Result<Option<String>> {
                let directory = self.icon_dir();
                fs::create_dir_all(&directory)?;
                let asset = match bytes {
                    Some(bytes) => {
                        let hash: String = Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect();
                        let asset = if source == crate::project_icons::Source::Image { format!("{hash}.png") } else { format!("{hash}.tile.png") };
                        let temporary = directory.join(format!("{id}.png.tmp"));
                        fs::write(&temporary, bytes)?;
                        fs::rename(temporary, directory.join(&asset))?;
                        Some(asset)
                    }
                    None => None,
                };
                let temporary = directory.join(format!("{id}.json.tmp"));
                fs::write(&temporary, serde_json::to_vec(&asset)?)?;
                fs::rename(temporary, directory.join(format!("{id}.json")))?;
                Ok(asset)
            };
            match save() {
                Ok(icon) => { project.icon = icon; true }
                Err(error) => { result = Err(error); false }
            }
        });
        result
    }

    pub fn reorder(&self, order: &[String]) {
        self.change(|list| {
            let before = list.clone();
            list.sort_by_key(|project| {
                order.iter().position(|id| *id == project.id).unwrap_or(usize::MAX)
            });
            *list != before
        });
    }

    fn change(&self, modify: impl FnOnce(&mut Vec<Project>) -> bool) {
        self.list.send_if_modified(|list| {
            let changed = modify(Arc::make_mut(list));
            if changed && let Err(error) = save(&self.file, list) {
                eprintln!("cannot save {}: {error}", self.file.display());
            }
            changed
        });
    }
}

fn icon(data_dir: &Path, id: &str) -> Option<String> {
    serde_json::from_slice(&fs::read(data_dir.join("project-icons").join(format!("{id}.json"))).ok()?).ok()?
}

fn save(file: &Path, list: &[Project]) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(list)?)?;
    fs::rename(tmp, file)
}

#[cfg(windows)]
fn nested_path(path: &str) -> String {
    paths::canonicalize(path).ok().and_then(|path| path.into_os_string().into_string().ok()).unwrap_or_else(|| path.to_owned())
}

#[cfg(not(windows))]
fn nested_path(path: &str) -> String { path.to_owned() }

pub(crate) fn id(path: &str) -> String {
    Sha256::digest(path)[..6].iter().map(|byte| format!("{byte:02x}")).collect()
}

fn directory(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err("Not an absolute path".to_owned());
    }
    let local_only = || "Projects must be on a local drive. Open Linux Projects in a WSL2 Host.".to_owned();
    if !paths::local(path) { return Err(local_only()); }
    match paths::canonicalize(path) {
        Ok(path) if !paths::local(&path) => Err(local_only()),
        Ok(path) if path.is_dir() => Ok(path),
        Ok(_) => Err("Not a directory".to_owned()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Err("No such directory".to_owned())
        }
        Err(error) => Err(error.to_string()),
    }
}

pub fn create(parent: &str, name: &str) -> Result<String, String> {
    if name.trim().is_empty() || matches!(name, "." | "..") || name.contains(['/', '\\']) || name.chars().any(char::is_control) {
        return Err("Enter a single folder name without slashes.".into());
    }
    #[cfg(windows)]
    {
        if name.ends_with([' ', '.']) || name.contains(['<', '>', ':', '"', '|', '?', '*']) {
            return Err("Windows folder names can't end in a space or period or contain < > : \" | ? *.".into());
        }
        let stem = name.split('.').next().unwrap().trim_end().to_ascii_uppercase();
        if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
            || stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT"))
                .is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
        {
            return Err("Windows reserves this name. Choose another folder name.".into());
        }
    }
    let path = directory(&expand(parent.into()))?.join(name);
    let path = path.into_os_string().into_string().map_err(|_| "Path is not UTF-8")?;
    fs::create_dir(&path).map_err(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => format!("“{name}” already exists here. Choose another name."),
        io::ErrorKind::PermissionDenied => "You don’t have permission to create a folder here. Choose another location.".into(),
        _ => format!("Couldn’t create “{name}” in {parent}. {error}"),
    })?;
    Ok(path)
}

fn children(root: &Path) -> Result<Vec<String>, String> {
    directory(root)?;
    let entries = fs::read_dir(root).map_err(|error| error.to_string())?;
    let mut children: Vec<_> = entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.is_dir() && !path.file_name().is_some_and(|name| name.as_encoded_bytes().starts_with(b".")))
        .filter_map(|path| project_path(&path).into_os_string().into_string().ok())
        .collect();
    children.sort();
    Ok(children)
}

#[derive(Default)]
pub struct Picker {
    pub directories: Vec<String>,
    pub locations: Vec<String>,
    pub documents: Option<PathBuf>,
    pub desktop: Option<PathBuf>,
    pub error: Option<String>,
}

pub fn picker(roots: &[PathBuf], path: Option<&str>) -> Picker {
    let mut picker = Picker::default();
    if let Some(path) = path {
        match children(&expand(path.into())) {
            Ok(children) => picker.directories = children,
            Err(error) => picker.error = Some(format!("Couldn’t list {path}. {error}")),
        }
        return picker;
    }
    for root in roots {
        if let Ok(children) = children(root) {
            picker.locations.push(project_path(root).display().to_string());
            picker.directories.extend(children);
        }
    }
    #[cfg(windows)]
    {
        picker.documents = crate::dirs::documents().filter(|path| directory(path).is_ok());
        picker.desktop = crate::dirs::desktop().filter(|path| directory(path).is_ok());
    }
    picker.directories.extend(paths::drives().into_iter().filter_map(|path| path.into_os_string().into_string().ok()));
    picker
}
