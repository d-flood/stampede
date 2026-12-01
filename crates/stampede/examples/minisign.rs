//! Dev-only stand-in for `minisign`: `-G -s KEY` writes a password-less key and prints only its public key.

use std::process::ExitCode;
#[cfg(unix)]
use std::{env, fs, io::Write, os::unix::fs::OpenOptionsExt};

#[cfg(unix)]
use minisign::{KeyPair, SecretKeyBox};

#[cfg(unix)]
const USAGE: &str = "usage: minisign -G -s KEY | minisign -S -s KEY -m FILE…";

#[cfg(unix)]
fn main() -> ExitCode {
    match run(&env::args().skip(1).collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("minisign: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(unix)]
fn run(args: &[String]) -> Result<(), String> {
    let flag = |name: &str| args.iter().position(|arg| arg == name);
    let key = flag("-s").and_then(|index| args.get(index + 1)).ok_or(USAGE)?;
    if flag("-G").is_some() {
        let pair = KeyPair::generate_unencrypted_keypair().map_err(|error| error.to_string())?;
        let secret = pair.sk.to_box(None).map_err(|error| error.to_string())?.into_string();
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(key)
            .map_err(|error| format!("{key}: {error}"))?;
        file.write_all(secret.as_bytes()).map_err(|error| format!("{key}: {error}"))?;
        println!("{}", pair.pk.to_base64());
    } else if flag("-S").is_some() {
        let start = flag("-m").ok_or(USAGE)? + 1;
        let files: Vec<_> = args[start..].iter().take_while(|arg| !arg.starts_with('-')).collect();
        if files.is_empty() {
            return Err(USAGE.to_owned());
        }
        let text = fs::read_to_string(key).map_err(|error| format!("{key}: {error}"))?;
        let secret = SecretKeyBox::from_string(&text)
            .and_then(SecretKeyBox::into_unencrypted_secret_key)
            .map_err(|error| format!("{key}: {error}"))?;
        for file in files {
            let data = fs::File::open(file).map_err(|error| format!("{file}: {error}"))?;
            let signature = minisign::sign(None, &secret, data, None, None).map_err(|error| format!("{file}: {error}"))?;
            fs::write(format!("{file}.minisig"), signature.into_string()).map_err(|error| format!("{file}.minisig: {error}"))?;
        }
    } else {
        return Err(USAGE.to_owned());
    }
    Ok(())
}

#[cfg(windows)]
fn main() -> ExitCode {
    eprintln!("The development signing tool is not supported on Windows yet");
    ExitCode::FAILURE
}
