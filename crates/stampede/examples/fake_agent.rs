use std::{env, path::Path, process::{self, Command}};

fn main() -> std::io::Result<()> {
    let executable = env::current_exe()?;
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake").join(executable.file_stem().unwrap());
    let status = Command::new("python").arg("-u").arg(script).args(env::args_os().skip(1)).status()?;
    process::exit(status.code().unwrap_or(1));
}
