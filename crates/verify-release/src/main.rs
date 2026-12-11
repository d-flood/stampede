use std::{env, fs, process::ExitCode};

use minisign_verify::{PublicKey, Signature};

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [file, signature, keys @ ..] = args.as_slice() else {
        return ExitCode::FAILURE;
    };
    let result = fs::read(file).ok().zip(Signature::from_file(signature).ok());
    if let Some((bytes, signature)) = result
        && keys.iter().filter_map(|key| key.to_str())
            .filter_map(|key| PublicKey::from_base64(key).ok())
            .any(|key| key.verify(&bytes, &signature, false).is_ok())
    {
        return ExitCode::SUCCESS;
    }
    eprintln!("Release is not signed by a trusted key.");
    ExitCode::FAILURE
}
