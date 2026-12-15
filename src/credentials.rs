//! Where `isles login` keeps the API key: the system keychain when there is
//! one, otherwise a file only the user can read.

use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::Context;
use keyring::Entry;

const SERVICE: &str = "isles";

pub enum Place {
    Keychain,
    File(PathBuf),
}

/// The keychain entry for an account, or None when there is no keychain.
fn entry(account: &str) -> Option<Entry> {
    // The Secret Service is reached over the session bus. Without one, as on
    // a server or in a container, do not go looking for it.
    #[cfg(all(unix, not(target_os = "macos")))]
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none_or(|bus| bus.is_empty()) {
        return None;
    }
    Entry::new(SERVICE, account).ok()
}

/// `~/.config/isles/key`, or `%APPDATA%\isles\key` on Windows.
fn key_file() -> anyhow::Result<PathBuf> {
    Ok(config_dir()?.join("key"))
}

/// `~/.config/isles`, or `%APPDATA%\isles` on Windows.
pub fn config_dir() -> anyhow::Result<PathBuf> {
    let var = |name| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let base = var("XDG_CONFIG_HOME")
        .or_else(|| var("APPDATA"))
        .or_else(|| var("HOME").map(|home| home.join(".config")))
        .context("cannot find a config directory: HOME is not set")?;
    Ok(base.join("isles"))
}

pub fn save(account: &str, key: &str) -> anyhow::Result<Place> {
    if let Some(entry) = entry(account)
        && entry.set_password(key).is_ok()
    {
        return Ok(Place::Keychain);
    }
    let file = key_file()?;
    std::fs::create_dir_all(file.parent().context("key file has no directory")?)?;
    write_private(&file, key).with_context(|| format!("could not write {}", file.display()))?;
    Ok(Place::File(file))
}

pub fn load(account: &str) -> Option<String> {
    if let Some(key) = entry(account).and_then(|entry| entry.get_password().ok()) {
        return Some(key);
    }
    let key = std::fs::read_to_string(key_file().ok()?).ok()?;
    Some(key.trim().to_string())
}

/// Removes the key from the keychain and the file. False when neither had one.
pub fn remove(account: &str) -> anyhow::Result<bool> {
    let file = key_file()?;
    let in_file = match std::fs::remove_file(&file) {
        Ok(()) => true,
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        Err(e) => return Err(e).with_context(|| format!("could not remove {}", file.display())),
    };
    let in_keychain = match entry(account).map(|entry| entry.delete_credential()) {
        Some(Ok(())) => true,
        Some(Err(keyring::Error::NoEntry)) | None => false,
        Some(Err(e)) => {
            return Err(e).context("could not remove the key from the system keychain");
        }
    };
    Ok(in_file || in_keychain)
}

pub fn write_private(file: &Path, key: &str) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    // Created 0600 so the key is never readable by others, even briefly.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut out = options.open(file)?;
    // mode() does not apply to a file that already existed.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        out.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    out.write_all(key.as_bytes())
}
