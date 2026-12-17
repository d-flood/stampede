use std::{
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
    branch: Option<String>,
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

pub async fn inspect(parent: &Path, path: &Path, branch: Option<&str>) -> Result<Option<Warning>, String> {
    let parent = parent.to_owned();
    let path = path.to_owned();
    let branch = branch.map(str::to_owned);
    tokio::task::spawn_blocking(move || {
        let mut warning = Warning { path: path.display().to_string(), branch, ..Warning::default() };
        let mut digest = Sha256::new();
        check(&parent, &path, &mut warning, &mut digest).map_err(|error| format!("{error}\n\n{}", path.display()))?;
        if warning.files.count + warning.ignored.count + warning.commits.count == 0 {
            return Ok(None);
        }
        warning.confirmation = digest.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
        Ok(Some(warning))
    }).await.map_err(|error| error.to_string())?
}

fn git_output(dir: &Path, args: &[&str]) -> io::Result<String> {
    let output = git::command().current_dir(dir)
        .args(["--no-optional-locks", "-c", "core.fsmonitor=false", "-c", "core.untrackedCache=false"])
        .args(args).stdin(Stdio::null()).output()?;
    // Git can skip unreadable directories with a warning and still exit successfully.
    if !output.status.success() || !output.stderr.is_empty() {
        let checking = match args[0] {
            "rev-parse" => "the checkout and its references",
            "rev-list" => "which commits would be lost",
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
    let mut args = vec!["rev-list", "HEAD"];
    let (reference, exclude);
    if let Some(branch) = &warning.branch {
        reference = format!("refs/heads/{branch}");
        exclude = format!("--exclude={branch}");
        digest.update(git_output(path, &["rev-parse", "--verify", &reference])?);
        args.extend([&reference, "--not", &exclude]);
    } else {
        args.push("--not");
    }
    args.extend(["--branches", "--remotes", "--glob=refs/stampede/pr/*/source"]);
    digest.update(warning.branch.as_deref().unwrap_or_default());
    inspect_repo(path, "", &args, warning, digest)
}

fn inspect_repo(dir: &Path, prefix: &str, revisions: &[&str], warning: &mut Warning, digest: &mut Sha256) -> io::Result<()> {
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
            // Each initialized submodule loses its own clone, including its local branches.
            inspect_repo(&path, &format!("{prefix}{name}/"), &["rev-list", "HEAD", "--branches", "--not", "--remotes"], warning, digest)?;
        }
    }
    for entry in status.split_terminator('\0') {
        let name = entry.get(3..).ok_or_else(|| io::Error::other("Invalid Git status entry."))?;
        let group = if entry.starts_with("!!") { &mut warning.ignored } else { &mut warning.files };
        group.add(&format!("{prefix}{name}"));
        if !modules.contains(&name) {
            hash_file(&dir.join(name), digest)?;
        }
    }
    let commits = git_output(dir, revisions)?;
    digest.update(Sha256::digest(&commits));
    for commit in commits.lines() {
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
        let mut file = fs::File::open(path)?;
        let mut contents = Sha256::new();
        let mut buffer = [0; 65536];
        loop {
            let n = file.read(&mut buffer)?;
            if n == 0 { break; }
            contents.update(&buffer[..n]);
        }
        digest.update(contents.finalize());
    } else {
        return Err(io::Error::other(format!("Cannot verify {}.", path.display())));
    }
    Ok(())
}
