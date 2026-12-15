//! What `isles ssh` sets up before a login: the gateway's host keys in a
//! known-hosts file of the CLI's own, and an SSH key the organization knows.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use ssh_key::LineEnding;
use ssh_key::private::{Ed25519Keypair, PrivateKey};

use crate::api::{Api, Refused};
use crate::{credentials, login, ssh_agent};

/// The key types the API takes.
const TYPES: [&str; 6] = [
    "ssh-ed25519",
    "ssh-rsa",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "sk-ssh-ed25519@openssh.com",
];
const OWN_KEY: &str = "id_ed25519";

/// Whether an API-given host or user is safe as part of an ssh argument and
/// as a known-hosts name: no option, pattern, list or second field.
pub fn plain(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with('-')
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

/// Whether an API-given host key is `<type> <base64>` and nothing else.
fn host_key(key: &str) -> bool {
    let Some((kind, encoded)) = key.split_once(' ') else {
        return false;
    };
    let made_of = |text: &str, others: &[u8]| {
        !text.is_empty()
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || others.contains(&byte))
    };
    made_of(kind, b"-.@") && kind.as_bytes()[0] != b'@' && made_of(encoded, b"+/=")
}

/// Makes `keys` the only ones `host` has in the CLI's known-hosts file and
/// returns the file. None when the API gave no key.
pub fn trust(host: &str, keys: &Value) -> anyhow::Result<Option<PathBuf>> {
    let keys: Vec<&str> = keys
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|key| host_key(key))
        .collect();
    if keys.is_empty() {
        return Ok(None);
    }
    if !plain(host) {
        bail!("{host} is not a host name");
    }
    let file = credentials::config_dir()?.join("known_hosts");
    let old = std::fs::read_to_string(&file).unwrap_or_default();
    let mut lines: Vec<String> = old
        .lines()
        .filter(|line| line.split(' ').next() != Some(host))
        .map(String::from)
        .collect();
    lines.extend(keys.iter().map(|key| format!("{host} {key}")));
    let new = lines.join("\n") + "\n";
    if new != old {
        std::fs::create_dir_all(file.parent().context("no config directory")?)?;
        let fresh = file.with_extension(format!("{}.new", std::process::id()));
        std::fs::write(&fresh, &new)
            .and_then(|()| std::fs::rename(&fresh, &file))
            .with_context(|| format!("could not write {}", file.display()))?;
    }
    Ok(Some(file))
}

/// A public key on this machine.
struct Local {
    /// `<type> <base64>`.
    line: String,
    /// The `.pub` file. None for a key only the agent has shown.
    file: Option<PathBuf>,
    /// The key the CLI made, which is passed to ssh as the only one.
    own: bool,
}

/// What to tell ssh about keys.
#[derive(Default)]
pub struct Identity {
    /// The private key to offer.
    pub file: Option<PathBuf>,
    /// Offer no other key.
    pub only: bool,
    /// Said when ssh fails: the key could not be checked or added.
    pub hint: Option<String>,
}

impl Local {
    fn identity(&self) -> Identity {
        let private = self.file.as_ref().map(|file| file.with_extension(""));
        Identity {
            file: private.filter(|private| private.exists()),
            only: self.own,
            hint: None,
        }
    }
}

const CANNOT_MANAGE: &str =
    "this API key cannot manage SSH keys: run `isles ssh-key add` with an API key that can";

/// Makes sure the organization has one of this machine's keys: adds the first
/// key file if it has none, and makes one if there is none. `listed` is the
/// answer to `GET /v1/ssh-keys`.
///
/// A key only the agent has shown is used but never added: what answers as
/// the agent is not always the user's.
pub async fn prepare(api: &Api, listed: Result<Value, Refused>) -> anyhow::Result<Identity> {
    let local = local_keys();
    let listed = match listed {
        Ok(listed) => listed,
        Err(refused) if refused.status == StatusCode::FORBIDDEN => {
            // Not allowed to look: a key may well be there. Said only if ssh fails.
            let own = local.iter().find(|key| key.own);
            return Ok(Identity {
                hint: Some(CANNOT_MANAGE.into()),
                ..own.map(Local::identity).unwrap_or_default()
            });
        }
        Err(refused) => return Err(refused.into()),
    };
    let known: HashSet<&str> = listed["keys"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|key| key["public_key"].as_str())
        .collect();
    if let Some(key) = local.iter().find(|key| known.contains(key.line.as_str())) {
        return Ok(key.identity());
    }
    let (key, created) = match local.into_iter().find(|key| key.file.is_some()) {
        Some(key) => (key, false),
        None => (create()?, true),
    };
    let file = key.file.as_deref().context("the key has no file")?;
    let name = login::machine_name();
    let body = json!({ "public_key": key.line, "name": name });
    match api.ask(Method::POST, "/v1/ssh-keys", Some(body)).await? {
        Ok(added) => {
            let did = if created { "created" } else { "added" };
            let rest = if created { " and added it" } else { "" };
            eprintln!(
                "{did} SSH key {}{rest} to the organization as {name}: remove it with `isles ssh-key rm {}`",
                file.display(),
                added["id"].as_str().unwrap_or_default()
            );
        }
        Err(refused) if refused.status == StatusCode::FORBIDDEN => eprintln!("{CANNOT_MANAGE}"),
        Err(refused) => eprintln!("could not add SSH key {}: {refused}", file.display()),
    }
    Ok(key.identity())
}

/// `~/.ssh`. On Windows OpenSSH looks in the user's profile, so that comes first.
pub fn ssh_dir() -> Option<PathBuf> {
    let order = if cfg!(windows) {
        ["USERPROFILE", "HOME"]
    } else {
        ["HOME", "USERPROFILE"]
    };
    let home = order
        .iter()
        .find_map(|name| std::env::var_os(name).filter(|value| !value.is_empty()))?;
    Some(PathBuf::from(home).join(".ssh"))
}

/// The usual key files, then the agent's keys, then the CLI's own key.
fn local_keys() -> Vec<Local> {
    let mut keys: Vec<Local> = Vec::new();
    let mut add = |line: Option<String>, file: Option<PathBuf>, own: bool| {
        let Some(line) = line else { return };
        let usable = line
            .split_once(' ')
            .is_some_and(|(kind, _)| TYPES.contains(&kind));
        if usable && !keys.iter().any(|key| key.line == line) {
            keys.push(Local { line, file, own });
        }
    };
    if let Some(dir) = ssh_dir() {
        for name in ["id_ed25519.pub", "id_ecdsa.pub", "id_rsa.pub"] {
            let file = dir.join(name);
            add(read_public(&file), Some(file), false);
        }
    }
    for line in ssh_agent::keys() {
        add(Some(line), None, false);
    }
    if let Ok(dir) = credentials::config_dir() {
        let file = dir.join(OWN_KEY).with_extension("pub");
        add(read_public(&file), Some(file), true);
    }
    keys
}

/// `<type> <base64>` from a `.pub` file.
fn read_public(file: &Path) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    let mut fields = text.split_whitespace();
    Some(format!("{} {}", fields.next()?, fields.next()?))
}

/// An Ed25519 key for isles alone, without a passphrase, in the config
/// directory. A private key already there is kept.
fn create() -> anyhow::Result<Local> {
    let dir = credentials::config_dir()?;
    std::fs::create_dir_all(&dir)?;
    let private = dir.join(OWN_KEY);
    let public = private.with_extension("pub");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let key = match options.open(&private) {
        Ok(mut out) => {
            let mut seed = [0u8; 32];
            getrandom::fill(&mut seed).map_err(|e| anyhow::anyhow!("no random source: {e}"))?;
            let mut key = PrivateKey::from(Ed25519Keypair::from_seed(&seed));
            key.set_comment(format!("isles@{}", login::machine_name()));
            let text = key
                .to_openssh(LineEnding::LF)
                .context("could not encode the key")?;
            out.write_all(text.as_bytes())
                .with_context(|| format!("could not write {}", private.display()))?;
            key
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            PrivateKey::read_openssh_file(&private).with_context(|| {
                format!(
                    "could not read {}: remove it to get a new key",
                    private.display()
                )
            })?
        }
        Err(e) => {
            return Err(e).with_context(|| format!("could not write {}", private.display()));
        }
    };
    let line = key
        .public_key()
        .to_openssh()
        .context("could not encode the key")?;
    std::fs::write(&public, format!("{line}\n"))
        .with_context(|| format!("could not write {}", public.display()))?;
    Ok(Local {
        line: read_public(&public).context("could not read the new key")?,
        file: Some(public),
        own: true,
    })
}

#[cfg(test)]
mod tests {
    use super::{host_key, plain};

    #[test]
    fn a_known_hosts_line_takes_one_name_and_one_key() {
        assert!(plain("ssh.isles.run"));
        for host in [
            "",
            "*",
            "*.run",
            "a,b",
            "a b",
            "a\nb",
            "!a",
            "@a",
            "-oProxyCommand=x",
            "[a]:22",
        ] {
            assert!(!plain(host), "{host:?}");
        }
        assert!(host_key("ssh-ed25519 AAAA+/=="));
        assert!(host_key("sk-ssh-ed25519@openssh.com AAAA"));
        for key in [
            "",
            "ssh-ed25519",
            "ssh-ed25519 ",
            " AAAA",
            "ssh-ed25519 AAAA comment",
            "ssh-ed25519 AAAA\nssh.other.host ssh-ed25519 BBBB",
            "ssh-ed25519\tAAAA",
            "@cert-authority AAAA",
            "ssh-ed25519 AA*A",
        ] {
            assert!(!host_key(key), "{key:?}");
        }
    }
}
