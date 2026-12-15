//! What `isles ssh` sets up before a login: the gateway's host keys in a
//! known-hosts file of the CLI's own, and an SSH key the organization knows.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::Context;
use reqwest::{Method, StatusCode};
use serde_json::json;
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

/// Writes `domain`'s host keys to the CLI's known-hosts file, for every host
/// under it on any port, and returns the file.
pub fn trust(domain: &str, keys: &[String]) -> anyhow::Result<PathBuf> {
    let file = credentials::config_dir()?.join("known_hosts");
    let patterns = format!("*.{domain},[*.{domain}]:*");
    let old = std::fs::read_to_string(&file).unwrap_or_default();
    let mut lines: Vec<String> = old
        .lines()
        .filter(|line| line.split_whitespace().next() != Some(&patterns))
        .map(String::from)
        .collect();
    lines.extend(keys.iter().map(|key| format!("{patterns} {key}")));
    let new = lines.join("\n") + "\n";
    if new != old {
        std::fs::create_dir_all(file.parent().context("no config directory")?)?;
        let fresh = file.with_extension("new");
        std::fs::write(&fresh, &new)
            .and_then(|()| std::fs::rename(&fresh, &file))
            .with_context(|| format!("could not write {}", file.display()))?;
    }
    Ok(file)
}

/// A public key on this machine.
struct Local {
    /// `<type> <base64>`.
    line: String,
    /// The `.pub` file, for a key that is not only in the agent.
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

    fn hint(&self) -> String {
        let add = match &self.file {
            Some(file) => format!("isles ssh-key add {}", file.display()),
            None => "isles ssh-key add".into(),
        };
        format!("this API key cannot manage SSH keys: run `{add}` with an API key that can")
    }
}

/// Makes sure the organization has one of this machine's keys, adding one
/// if it has none, and making one if there is none.
pub async fn prepare(api: &Api) -> anyhow::Result<Identity> {
    let mut local = local_keys();
    let listed = api.ask(Method::GET, "/v1/ssh-keys", None).await?;
    let known: Option<HashSet<String>> = match &listed {
        Ok(reply) => Some(
            reply["keys"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|key| key["public_key"].as_str().map(String::from))
                .collect(),
        ),
        Err(refused) if refused.status == StatusCode::FORBIDDEN => None,
        Err(refused) => return Err(anyhow::anyhow!("{refused}")),
    };
    if let Some(known) = &known
        && let Some(key) = local.iter().find(|key| known.contains(&key.line))
    {
        return Ok(key.identity());
    }
    let created = local.is_empty();
    if created {
        local.push(create()?);
    }
    let key = &local[0];
    if known.is_none() {
        // Not allowed to look: the key may well be there. Said only if ssh fails.
        let identity = if key.own {
            key.identity()
        } else {
            Identity::default()
        };
        return Ok(Identity {
            hint: Some(key.hint()),
            ..identity
        });
    }
    let name = login::machine_name();
    let body = json!({ "public_key": key.line, "name": name });
    match api.ask(Method::POST, "/v1/ssh-keys", Some(body)).await? {
        Ok(_) => match &key.file {
            Some(file) if created => eprintln!(
                "created SSH key {} and added it to the organization as {name}",
                file.with_extension("").display()
            ),
            Some(file) => eprintln!(
                "added {} to the organization's SSH keys as {name}",
                file.display()
            ),
            None => eprintln!("added your ssh-agent key to the organization's SSH keys as {name}"),
        },
        Err(Refused {
            status: StatusCode::CONFLICT,
            ..
        }) => {}
        Err(refused) if refused.status == StatusCode::FORBIDDEN => eprintln!("{}", key.hint()),
        Err(refused) => eprintln!("could not add your SSH key: {refused}"),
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

/// An Ed25519 key for isles alone, without a passphrase, in the config directory.
fn create() -> anyhow::Result<Local> {
    let dir = credentials::config_dir()?;
    std::fs::create_dir_all(&dir)?;
    let private = dir.join(OWN_KEY);
    let public = private.with_extension("pub");
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| anyhow::anyhow!("no random source: {e}"))?;
    let mut key = PrivateKey::from(Ed25519Keypair::from_seed(&seed));
    key.set_comment(format!("isles@{}", login::machine_name()));
    let text = key
        .to_openssh(LineEnding::LF)
        .context("could not encode the key")?;
    credentials::write_private(&private, &text)
        .with_context(|| format!("could not write {}", private.display()))?;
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
