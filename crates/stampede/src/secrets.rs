//! The operating system's protected storage, the only place Stampede keeps a secret the user enters. Without it there is nowhere else.

use std::{future::Future, time::Duration};

/// The most Windows keeps in one entry.
pub const BYTES: usize = 2560;
const SERVICE: &str = "Stampede";
/// How long the user has to answer the Host's own prompt.
const PATIENCE: Duration = Duration::from_secs(60);
const LOCKED: &str = if cfg!(target_os = "macos") {
    "This Host’s Keychain is locked, or asks for permission on its screen. Unlock it or allow Stampede there, then check again."
} else {
    "This Host’s login keyring is locked. Unlock it there, then check again."
};

/// What the user knows the storage as.
pub const PLACE: &str = if cfg!(target_os = "macos") { "Keychain" } else if cfg!(windows) { "Credential Manager" } else { "login keyring" };

async fn answered<T>(work: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    tokio::time::timeout(PATIENCE, work).await.unwrap_or_else(|_| Err(LOCKED.to_owned()))
}

/// Fails with what to do about it if this Host has no protected storage.
pub async fn available() -> Result<(), String> {
    #[cfg(feature = "gate")]
    if let Some(fake) = fake::folder() { return fake::available(&fake); }
    answered(platform::available()).await
}

pub async fn write(account: &str, label: &str, value: &str) -> Result<(), String> {
    #[cfg(feature = "gate")]
    if let Some(fake) = fake::folder() { return fake::write(&fake, account, value); }
    answered(platform::write(account, label, value)).await
}

pub async fn read(account: &str) -> Result<Option<String>, String> {
    #[cfg(feature = "gate")]
    if let Some(fake) = fake::folder() { return fake::read(&fake, account); }
    answered(platform::read(account)).await
}

/// Succeeds if there was nothing to delete.
pub async fn delete(account: &str) -> Result<(), String> {
    #[cfg(feature = "gate")]
    if let Some(fake) = fake::folder() { return fake::delete(&fake, account); }
    answered(platform::delete(account)).await
}

#[cfg(target_os = "linux")]
mod platform {
    use std::collections::HashMap;

    use secret_service::{Collection, EncryptionType, Error, SecretService};

    use super::{LOCKED, SERVICE};

    fn explain(error: Error) -> String {
        match error {
            Error::Locked | Error::Prompt | Error::PromptDisconnected => LOCKED.to_owned(),
            Error::NoResult => "This Host’s keyring service has no default keyring. Create one there, in its password manager, then check again.".to_owned(),
            error => format!("This Host’s login keyring didn’t work: {error}. Fix it there, then check again."),
        }
    }

    async fn connect() -> Result<SecretService<'static>, String> {
        SecretService::connect(EncryptionType::Dh).await.map_err(|error| {
            eprintln!("cannot reach a Secret Service: {error}");
            "This Host has no login keyring to keep secrets in, and Stampede won’t keep them unprotected. Set up GNOME Keyring, KWallet or another Secret Service there for the account that runs Stampede, then check again.".to_owned()
        })
    }

    async fn unlocked<'a>(service: &'a SecretService<'static>) -> Result<Collection<'a>, Error> {
        let collection = service.get_default_collection().await?;
        if collection.is_locked().await? { collection.unlock().await?; }
        Ok(collection)
    }

    fn named(account: &str) -> HashMap<&str, &str> {
        HashMap::from([("service", SERVICE), ("account", account)])
    }

    pub async fn available() -> Result<(), String> {
        connect().await?.get_default_collection().await.map(|_| ()).map_err(explain)
    }

    pub async fn write(account: &str, label: &str, value: &str) -> Result<(), String> {
        let service = connect().await?;
        let collection = unlocked(&service).await.map_err(explain)?;
        collection.create_item(label, named(account), value.as_bytes(), true, "text/plain").await.map(|_| ()).map_err(explain)
    }

    pub async fn read(account: &str) -> Result<Option<String>, String> {
        let service = connect().await?;
        let found = async {
            let collection = unlocked(&service).await?;
            match collection.search_items(named(account)).await?.first() {
                Some(item) => item.get_secret().await.map(Some),
                None => Ok(None),
            }
        }.await.map_err(explain)?;
        Ok(found.and_then(|secret| String::from_utf8(secret).ok()))
    }

    pub async fn delete(account: &str) -> Result<(), String> {
        let service = connect().await?;
        async {
            for item in unlocked(&service).await?.search_items(named(account)).await? { item.delete().await?; }
            Ok(())
        }.await.map_err(explain)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use security_framework::{base::Error, passwords};

    use super::{LOCKED, SERVICE};

    const NOT_FOUND: i32 = -25300;
    /// Refused, not allowed to ask, and cancelled by the user.
    const REFUSED: [i32; 3] = [-25293, -25308, -128];

    async fn keychain<T: Send + 'static>(work: impl FnOnce() -> Result<T, Error> + Send + 'static) -> Result<Option<T>, String> {
        // It waits for as long as the Host's own prompt is open.
        match tokio::task::spawn_blocking(work).await.map_err(|error| error.to_string())? {
            Ok(done) => Ok(Some(done)),
            Err(error) if error.code() == NOT_FOUND => Ok(None),
            Err(error) if REFUSED.contains(&error.code()) => Err(LOCKED.to_owned()),
            Err(error) => Err(format!("This Host’s Keychain didn’t work: {error}. Fix it there, then check again.")),
        }
    }

    pub async fn available() -> Result<(), String> { Ok(()) }

    pub async fn write(account: &str, _label: &str, value: &str) -> Result<(), String> {
        let (account, value) = (account.to_owned(), value.to_owned());
        keychain(move || passwords::set_generic_password(SERVICE, &account, value.as_bytes())).await?.ok_or_else(|| LOCKED.to_owned())
    }

    pub async fn read(account: &str) -> Result<Option<String>, String> {
        let account = account.to_owned();
        let found = keychain(move || passwords::generic_password(passwords::PasswordOptions::new_generic_password(SERVICE, &account))).await?;
        Ok(found.and_then(|secret| String::from_utf8(secret).ok()))
    }

    pub async fn delete(account: &str) -> Result<(), String> {
        let account = account.to_owned();
        keychain(move || passwords::delete_generic_password(SERVICE, &account)).await.map(|_| ())
    }
}

#[cfg(windows)]
mod platform {
    use std::{io, os::windows::ffi::OsStrExt, ptr};

    use windows_sys::Win32::{Foundation::ERROR_NOT_FOUND, Security::Credentials::{CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW}};

    use super::SERVICE;

    fn wide(text: &str) -> Vec<u16> {
        std::ffi::OsStr::new(text).encode_wide().chain([0]).collect()
    }

    fn target(account: &str) -> Vec<u16> {
        wide(&format!("{SERVICE}/{account}"))
    }

    /// The last failure, unless it was only that there is no such entry.
    fn failure() -> Result<(), String> {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_NOT_FOUND as i32) { return Ok(()); }
        Err(format!("This Host’s Credential Manager didn’t work: {error} Sign in to Windows there as the user who runs Stampede, then check again."))
    }

    pub async fn available() -> Result<(), String> { Ok(()) }

    pub async fn write(account: &str, label: &str, value: &str) -> Result<(), String> {
        let (mut target, mut comment, mut user, mut value) = (target(account), wide(label), wide(SERVICE), value.as_bytes().to_vec());
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC, TargetName: target.as_mut_ptr(), Comment: comment.as_mut_ptr(), UserName: user.as_mut_ptr(),
            CredentialBlobSize: value.len() as u32, CredentialBlob: value.as_mut_ptr(), Persist: CRED_PERSIST_LOCAL_MACHINE,
            // SAFETY: every other field may be zero or null.
            ..unsafe { std::mem::zeroed() }
        };
        // SAFETY: everything `credential` points to outlives the call, which copies it.
        if unsafe { CredWriteW(&credential, 0) } == 0 { return failure().and_then(|()| Err("This Host’s Credential Manager didn’t keep it.".to_owned())); }
        Ok(())
    }

    pub async fn read(account: &str) -> Result<Option<String>, String> {
        let target = target(account);
        let mut found: *mut CREDENTIALW = ptr::null_mut();
        // SAFETY: a successful call points `found` at an entry that lasts until it's freed.
        unsafe {
            if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) == 0 { return failure().map(|()| None); }
            let blob = &*found;
            let secret = if blob.CredentialBlobSize == 0 { Vec::new() } else { std::slice::from_raw_parts(blob.CredentialBlob, blob.CredentialBlobSize as usize).to_vec() };
            CredFree(found.cast());
            Ok(String::from_utf8(secret).ok())
        }
    }

    pub async fn delete(account: &str) -> Result<(), String> {
        // SAFETY: the name is null-terminated.
        if unsafe { CredDeleteW(target(account).as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 { failure() } else { Ok(()) }
    }
}

/// Stands in for protected storage in tests, available for as long as its folder exists.
#[cfg(feature = "gate")]
mod fake {
    use std::{env, fs, io, path::{Path, PathBuf}};

    pub fn folder() -> Option<PathBuf> { env::var_os("STAMPEDE_GATE_SECRETS").map(Into::into) }

    fn file(folder: &Path, account: &str) -> PathBuf { folder.join(account.replace('/', "_")) }

    pub fn available(folder: &Path) -> Result<(), String> {
        if folder.is_dir() { Ok(()) } else { Err("This Host has no login keyring to keep secrets in. Set one up, then check again.".to_owned()) }
    }

    pub fn write(folder: &Path, account: &str, value: &str) -> Result<(), String> {
        available(folder)?;
        fs::write(file(folder, account), value).map_err(|error| error.to_string())
    }

    pub fn read(folder: &Path, account: &str) -> Result<Option<String>, String> {
        available(folder)?;
        match fs::read_to_string(file(folder, account)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            read => read.map(Some).map_err(|error| error.to_string()),
        }
    }

    pub fn delete(folder: &Path, account: &str) -> Result<(), String> {
        available(folder)?;
        match fs::remove_file(file(folder, account)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.to_string()),
            _ => Ok(()),
        }
    }
}
