use std::{
    collections::HashSet,
    fs,
    io::{self, Read},
    path::Path,
    process::Stdio,
};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::{git, paths};

#[derive(Default, Serialize)]
pub struct Warning {
    pub confirmation: String,
    path: String,
    pub branch: Option<String>,
    commits: Examples,
    files: Examples,
    ignored: Examples,
}

#[derive(Default, Serialize)]
struct Examples {
    count: usize,
    examples: Vec<String>,
}

impl Examples {
    fn add(&mut self, name: &str) {
        self.count += 1;
        if self.examples.len() < 3 {
            let mut shown = name.chars().take(120).collect::<String>();
            if shown.len() < name.len() {
                shown.push('…');
            }
            self.examples.push(shown);
        }
    }
}

pub async fn inspect(parent: &Path, path: &Path, branch: Option<String>) -> Result<Warning, String> {
    let parent = parent.to_owned();
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut warning = Warning { path: path.display().to_string(), branch, ..Warning::default() };
        let mut digest = Sha256::new();
        check(&parent, &path, &mut warning, &mut digest).map_err(|error| format!("{error}\n\n{}", path.display()))?;
        if warning.files.count + warning.ignored.count + warning.commits.count > 0 {
            warning.confirmation = digest.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
        }
        Ok(warning)
    }).await.map_err(|error| error.to_string())?
}

fn git_output(dir: &Path, args: &[&str]) -> io::Result<String> {
    let output = git::command().current_dir(dir)
        .args(["--no-optional-locks", "-c", "core.fsmonitor=false", "-c", "core.untrackedCache=false"])
        .args(args).stdin(Stdio::null()).output()?;
    // Git can skip unreadable directories with a warning and still exit successfully.
    if !output.status.success() || !output.stderr.is_empty() {
        let checking = match args[0] {
            "rev-parse" | "for-each-ref" => "the checkout and its references",
            "rev-list" | "--git-dir=." => "which commits would be lost",
            _ => "all files in the checkout",
        };
        return Err(io::Error::other(format!("Git could not verify {checking}. The worktree was kept.")));
    }
    String::from_utf8(output.stdout).map_err(io::Error::other)
}

fn check(parent: &Path, path: &Path, warning: &mut Warning, digest: &mut Sha256) -> io::Result<()> {
    let location = git_output(path, &["rev-parse", "--show-toplevel", "--absolute-git-dir", "--path-format=absolute", "--git-common-dir"])?;
    let invalid = || io::Error::other("The checkout no longer matches its parent repository.");
    let mut lines = location.lines();
    let root = paths::canonicalize(lines.next().ok_or_else(invalid)?)?;
    let admin = paths::canonicalize(lines.next().ok_or_else(invalid)?)?;
    let common = paths::canonicalize(lines.next().ok_or_else(invalid)?)?;
    if root != path || Some(common.as_path()) != git::common_dir_sync(parent).as_deref()
        || admin.parent() != Some(common.join("worktrees").as_path())
        || paths::canonicalize(admin.join(fs::read_to_string(admin.join("gitdir"))?.trim_end()))? != path.join(".git")
    {
        return Err(invalid());
    }
    digest.update(location);
    digest.update(format!("{:?}", fs::metadata(path.join(".git"))?.modified()?));
    let stashes = autostashes(&admin)?;
    let mut args = vec!["rev-list", "HEAD"];
    args.extend(stashes.iter().map(String::as_str));
    let (reference, exclude);
    if let Some(branch) = &warning.branch {
        reference = format!("refs/heads/{branch}");
        let refs = git_output(path, &["for-each-ref", "--format=%(refname)", &reference])?;
        if refs.lines().any(|name| name == reference) {
            digest.update(git_output(path, &["rev-parse", "--verify", &reference])?);
            args.push(&reference);
        } else {
            warning.branch = None;
        }
    }
    args.push("--not");
    if let Some(branch) = &warning.branch {
        exclude = format!("--exclude={branch}");
        args.push(&exclude);
    }
    args.extend(["--branches", "--remotes", "--tags", "--glob=refs/stampede/pr/*/source"]);
    digest.update(warning.branch.as_deref().unwrap_or_default());
    inspect_files(path, "", warning, digest)?;
    let commits = git_output(path, &args)?;
    record_commits("", commits.lines(), warning, digest)?;
    inspect_modules(&admin.join("modules"), &common.join("modules"), "", warning, digest)
}

fn autostashes(admin: &Path) -> io::Result<Vec<String>> {
    let mut stashes = Vec::new();
    for file in ["rebase-merge/autostash", "rebase-apply/autostash", "MERGE_AUTOSTASH"] {
        let path = admin.join(file);
        if path.try_exists()? {
            let id = fs::read_to_string(&path)?.trim().to_owned();
            if !matches!(id.len(), 40 | 64) || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(io::Error::other(format!("Invalid autostash in {}.", path.display())));
            }
            stashes.push(id);
        }
    }
    Ok(stashes)
}

fn inspect_files(dir: &Path, prefix: &str, warning: &mut Warning, digest: &mut Sha256) -> io::Result<()> {
    let head = git_output(dir, &["rev-parse", "--verify", "HEAD"])?;
    let index = git_output(dir, &["ls-files", "--stage", "-v", "-z"])?;
    let status = git_output(dir, &["status", "--porcelain=v1", "-z", "--no-renames", "--ignore-submodules=none", "--untracked-files=all", "--ignored"])?;
    for field in [prefix, &head, &index, &status] {
        digest.update(Sha256::digest(field));
    }
    let mut modules = Vec::new();
    for entry in index.split_terminator('\0') {
        let (meta, name) = entry.split_once('\t').ok_or_else(|| io::Error::other("Invalid Git index entry."))?;
        if meta.starts_with('S') && !dir.join(name).try_exists()? {
            continue;
        }
        if meta.starts_with('S') || meta.starts_with(char::is_lowercase) {
            return Err(io::Error::other(format!("Git is set to skip checks for {prefix}{name}.")));
        }
        if meta.starts_with("H 160000 ") {
            let path = dir.join(name);
            if !path.try_exists()? {
                continue;
            }
            modules.push(name);
            let initialized = path.join(".git").try_exists()?;
            if !initialized && fs::read_dir(&path)?.next().is_none() {
                continue;
            }
            if !initialized || paths::canonicalize(&path)? != path {
                return Err(io::Error::other(format!("Cannot verify submodule {prefix}{name}.")));
            }
            let child = format!("{prefix}{name}/");
            inspect_files(&path, &child, warning, digest)?;
            let admin = path.join(".git");
            if admin.is_dir() {
                inspect_clone(&admin, None, &child, warning, digest)?;
            }
        }
    }
    for entry in status.split_terminator('\0') {
        let name = entry.get(3..).ok_or_else(|| io::Error::other("Invalid Git status entry."))?;
        let group = if entry.starts_with("!!") { &mut warning.ignored } else { &mut warning.files };
        group.add(&format!("{prefix}{name}"));
        if !modules.contains(&name) {
            hash_file(&dir.join(name.trim_end_matches('/')), digest)?;
        }
    }
    Ok(())
}

fn children(dir: &Path) -> io::Result<Vec<std::ffi::OsString>> {
    let mut names = fs::read_dir(dir)?.map(|entry| entry.map(|e| e.file_name())).collect::<io::Result<Vec<_>>>()?;
    names.sort();
    Ok(names)
}

// Deinitializing a submodule leaves its clone in the worktree's Git directory.
fn inspect_modules(dir: &Path, kept: &Path, prefix: &str, warning: &mut Warning, digest: &mut Sha256) -> io::Result<()> {
    if !dir.try_exists()? {
        return Ok(());
    }
    if paths::canonicalize(dir)? != dir {
        return Err(io::Error::other(format!("Cannot verify {}.", dir.display())));
    }
    for name in children(dir)? {
        let admin = dir.join(&name);
        let other = kept.join(&name);
        let child = format!("{prefix}{}/", name.to_string_lossy());
        if admin.join("HEAD").is_file() {
            inspect_clone(&admin, Some(&other), &child, warning, digest)?;
            inspect_modules(&admin.join("modules"), &other.join("modules"), &child, warning, digest)?;
        } else {
            inspect_modules(&admin, &other, &child, warning, digest)?;
        }
    }
    Ok(())
}

fn inspect_clone(admin: &Path, kept: Option<&Path>, prefix: &str, warning: &mut Warning, digest: &mut Sha256) -> io::Result<()> {
    if paths::canonicalize(admin)? != admin {
        return Err(io::Error::other(format!("Cannot verify {}.", admin.display())));
    }
    let stashes = autostashes(admin)?;
    let mut args = vec!["--git-dir=.", "--work-tree=.", "rev-list", "--all", "--reflog"];
    args.extend(stashes.iter().map(String::as_str));
    let commits = git_output(admin, &args)?;
    // Even remote-tracking refs disappear with this clone. Only trust a surviving copy.
    let retained = match kept {
        Some(other) if other.join("HEAD").try_exists()? && paths::canonicalize(other)? == other
            && !other.join("objects/info/alternates").try_exists()? =>
            git_output(other, &["--git-dir=.", "--work-tree=.", "rev-list", "--all"])?,
        _ => String::new(),
    };
    let retained: HashSet<_> = retained.lines().collect();
    record_commits(prefix, commits.lines().filter(|id| !retained.contains(id)), warning, digest)
}

fn record_commits<'a>(prefix: &str, commits: impl Iterator<Item = &'a str>, warning: &mut Warning, digest: &mut Sha256) -> io::Result<()> {
    digest.update(Sha256::digest(prefix));
    for commit in commits {
        digest.update(commit);
        let short = commit.get(..10).ok_or_else(|| io::Error::other("Invalid commit ID."))?;
        warning.commits.add(&format!("{prefix}{short}"));
    }
    Ok(())
}

fn hash_file(path: &Path, digest: &mut Sha256) -> io::Result<()> {
    let metadata = match path.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(digest.update([0])),
        result => result?,
    };
    if metadata.is_symlink() {
        digest.update([1]);
        digest.update(Sha256::digest(fs::read_link(path)?.as_os_str().as_encoded_bytes()));
    } else if metadata.is_file() {
        digest.update([2]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            digest.update(metadata.permissions().mode().to_le_bytes());
        }
        hash_contents(fs::File::open(path)?, digest)?;
    } else if metadata.is_dir() {
        digest.update([3]);
        for name in children(path)? {
            digest.update(Sha256::digest(name.as_encoded_bytes()));
            hash_file(&path.join(name), digest)?;
        }
        digest.update([4]);
    } else {
        return Err(io::Error::other(format!("Cannot verify {}.", path.display())));
    }
    Ok(())
}

fn hash_contents(mut file: fs::File, digest: &mut Sha256) -> io::Result<()> {
    let mut contents = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 { break; }
        contents.update(&buffer[..n]);
    }
    digest.update(contents.finalize());
    Ok(())
}
