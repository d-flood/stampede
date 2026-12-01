use std::{env, fs, path::Path, process::{self, Command}};

fn main() -> std::io::Result<()> {
    let executable = env::current_exe()?;
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake").join(executable.file_stem().unwrap());
    let mut child = Command::new("python").arg("-u").arg(script).args(env::args_os().skip(1)).spawn()?;
    if let (Some(root), Some(scratch)) = (env::var_os("STAMPEDE_TEST_ROOT"), env::var_os("STAMPEDE_SCRATCH"))
        && let Some(owner) = Path::new(&scratch).file_name()
    {
        let dir = Path::new(&root).join("agent-pids").join(owner);
        fs::create_dir_all(&dir)?;
        fs::write(dir.join(process::id().to_string()), format!("{}\n{}", process::id(), child.id()))?;
    }
    let status = child.wait()?;
    process::exit(status.code().unwrap_or(1));
}
