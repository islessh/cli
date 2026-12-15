use std::path::PathBuf;

use anyhow::{Context, anyhow, bail};
use clap::Subcommand;
use reqwest::Method;
use serde_json::json;

use crate::api::Api;

#[derive(Subcommand)]
pub enum KeyCommand {
    /// Let a public key log in to every sandbox in the org
    ///
    /// Let a public key log in to every sandbox in the org. Without a file,
    /// uses the first of ~/.ssh/id_ed25519.pub, id_ecdsa.pub and id_rsa.pub
    /// that exists.
    Add {
        file: Option<PathBuf>,
        /// Name for the key. Defaults to the key's comment.
        #[arg(long)]
        name: Option<String>,
    },
    /// List the keys that can log in.
    Ls,
    /// Remove a key
    ///
    /// Remove a key. It stops working at once.
    Rm { id: String },
}

fn default_key() -> anyhow::Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .ok_or_else(|| anyhow!("no home directory"))?;
    let dir = PathBuf::from(home).join(".ssh");
    let found = ["id_ed25519.pub", "id_ecdsa.pub", "id_rsa.pub"]
        .iter()
        .map(|name| dir.join(name))
        .find(|path| path.exists());
    found.ok_or_else(|| {
        anyhow!(
            "no public key in {}: create one with ssh-keygen or pass a file",
            dir.display()
        )
    })
}

pub async fn keys(api: &Api, command: KeyCommand) -> anyhow::Result<()> {
    match command {
        KeyCommand::Add { file, name } => {
            let path = match file {
                Some(path) => path,
                None => default_key()?,
            };
            let public_key = std::fs::read_to_string(&path)
                .with_context(|| format!("could not read {}", path.display()))?;
            if public_key.contains("PRIVATE KEY") {
                bail!(
                    "{} is a private key: pass the .pub file next to it",
                    path.display()
                );
            }
            let body = json!({ "public_key": public_key.trim(), "name": name.unwrap_or_default() });
            let key = api.call(Method::POST, "/v1/ssh-keys", Some(body)).await?;
            println!("{}", key["id"].as_str().unwrap_or_default());
        }
        KeyCommand::Ls => {
            let reply = api.call(Method::GET, "/v1/ssh-keys", None).await?;
            println!("{:<36}  {:<24}  KEY", "ID", "NAME");
            for key in reply["keys"].as_array().into_iter().flatten() {
                let field = |name: &str| key[name].as_str().unwrap_or_default().to_string();
                let public_key = field("public_key");
                let (kind, encoded) = public_key.split_once(' ').unwrap_or((&public_key, ""));
                let tail = &encoded[encoded.len().saturating_sub(12)..];
                println!(
                    "{:<36}  {:<24}  {kind} ...{tail}",
                    field("id"),
                    field("name")
                );
            }
        }
        KeyCommand::Rm { id } => {
            api.call(Method::DELETE, &format!("/v1/ssh-keys/{id}"), None)
                .await?;
        }
    }
    Ok(())
}

/// Runs the system `ssh` and returns its exit code.
pub async fn connect(api: &Api, name: &str, args: Vec<String>) -> anyhow::Result<i32> {
    let sandbox = api.sandbox(name).await?;
    let ssh = &sandbox["ssh"];
    let (host, user) = (
        ssh["host"].as_str().unwrap_or_default(),
        ssh["user"].as_str().unwrap_or_default(),
    );
    if host.is_empty() || user.is_empty() {
        bail!("the API returned no SSH address for {name}");
    }
    // Both end up in one ssh argument, which must not parse as an option.
    let plain = |text: &str| {
        !text.starts_with('-')
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
    };
    if !plain(host) || !plain(user) {
        bail!("the API returned an unusable SSH address for {name}");
    }
    let mut command = std::process::Command::new("ssh");
    command
        .arg("-p")
        .arg(ssh["port"].as_u64().unwrap_or(22).to_string());
    // Connect to the override address but still verify the host key under the real name.
    if let Some(address) = std::env::var("ISLES_NODE_ADDRESS")
        .ok()
        .filter(|address| !address.is_empty())
    {
        command
            .arg("-o")
            .arg(format!("HostName={address}"))
            .arg("-o")
            .arg(format!("HostKeyAlias={host}"));
    }
    let status = command
        .arg(format!("{user}@{host}"))
        .args(args)
        .status()
        .context("could not run ssh: check that OpenSSH is installed")?;
    Ok(status.code().unwrap_or(255))
}
