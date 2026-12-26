use std::path::PathBuf;
#[cfg(windows)]
use std::path::Path;

pub(crate) fn resolve(program: &str, path: Option<&str>) -> PathBuf {
    #[cfg(windows)]
    {
        let default_path = std::env::var("PATH").ok();
        let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned());
        if let Some(found) = find(program, path.or(default_path.as_deref()).unwrap_or(""), &extensions) {
            return found;
        }
    }
    if matches!(program, "claude" | "codex" | "agy" | "copilot" | "opencode") {
        #[cfg(unix)]
        if let Some(found) = crate::install::find_program(program, path) { return found; }
        if path.is_some() { return PathBuf::from(program); }
        #[cfg(unix)]
        let local = match program {
            "opencode" => crate::dirs::home().join(".opencode/bin/opencode"),
            _ => crate::dirs::home().join(".local/bin").join(program),
        };
        #[cfg(windows)]
        let local = match program {
            "codex" => crate::dirs::local_app_data().join("Programs/OpenAI/Codex/bin/codex.exe"),
            "agy" => crate::dirs::local_app_data().join("agy/bin/agy.exe"),
            "opencode" => crate::dirs::home().join(".opencode/bin/opencode.exe"),
            _ => crate::dirs::home().join(".local/bin").join(program).with_extension("exe"),
        };
        if local.is_file() { return local; }
    }
    PathBuf::from(program)
}

#[cfg(windows)]
fn find(program: &str, path: &str, extensions: &str) -> Option<PathBuf> {
    let program = Path::new(program);
    if program.components().count() != 1 || program.has_root() {
        return program.is_file().then(|| program.to_owned());
    }
    for directory in std::env::split_paths(path) {
        let candidate = directory.join(program);
        if candidate.is_file() && candidate.extension().is_some() { return Some(candidate); }
        for extension in extensions.split(';').filter(|extension| !extension.is_empty()) {
            let mut name = candidate.as_os_str().to_owned();
            name.push(extension);
            let name = PathBuf::from(name);
            if name.is_file() { return Some(name); }
        }
    }
    None
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn a_bare_program_resolves_to_a_cmd_shim() {
        let root = tempfile::tempdir().unwrap();
        let shim = root.path().join("agent.cmd");
        std::fs::write(&shim, "").unwrap();
        assert_eq!(find("agent", root.path().to_str().unwrap(), ".exe;.cmd").unwrap(), shim);
    }
}
