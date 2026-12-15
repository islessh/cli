use std::io::Read;

use anyhow::{Context, bail};
use clap::Subcommand;
use reqwest::Method;
use serde_json::json;

use crate::api::Api;

#[derive(Subcommand)]
pub enum Command {
    /// List them
    ///
    /// List them. Secret values are never shown.
    Ls {
        /// This sandbox's own, not the ones every sandbox inherits.
        #[arg(short, long, value_name = "NAME")]
        sandbox: Option<String>,
        /// Those of this environment instead of the default one.
        #[arg(long, value_name = "NAME", conflicts_with = "sandbox")]
        environment: Option<String>,
    },
    /// Set them
    ///
    /// Set them: `isles env set KEY=VALUE ...`. A lone `KEY` takes its value
    /// from stdin, which keeps a secret out of the shell's history.
    Set {
        /// Set them on this sandbox only.
        #[arg(short, long, value_name = "NAME")]
        sandbox: Option<String>,
        /// Set them in this environment instead of the default one.
        #[arg(long, value_name = "NAME", conflicts_with = "sandbox")]
        environment: Option<String>,
        /// Store them as secrets: their values cannot be read back.
        #[arg(long)]
        secret: bool,
        #[arg(required = true, value_name = "KEY[=VALUE]")]
        entries: Vec<String>,
    },
    /// Remove them.
    Rm {
        /// Remove them from this sandbox only.
        #[arg(short, long, value_name = "NAME")]
        sandbox: Option<String>,
        /// Remove them from this environment instead of the default one.
        #[arg(long, value_name = "NAME", conflicts_with = "sandbox")]
        environment: Option<String>,
        #[arg(required = true, value_name = "KEY")]
        names: Vec<String>,
    },
}

fn path(sandbox: Option<&str>, environment: Option<&str>) -> String {
    match sandbox {
        Some(name) => format!("/v1/sandboxes/{name}/env"),
        None => format!("/v1/environments/{}/env", environment.unwrap_or("default")),
    }
}

pub async fn run(api: &Api, command: Command) -> anyhow::Result<()> {
    match command {
        Command::Ls {
            sandbox,
            environment,
        } => {
            let reply = api
                .call(
                    Method::GET,
                    &path(sandbox.as_deref(), environment.as_deref()),
                    None,
                )
                .await?;
            println!("{:<32}  {:<8}  VALUE", "NAME", "KIND");
            for entry in reply["env"].as_array().into_iter().flatten() {
                let field = |name: &str| entry[name].as_str().unwrap_or_default();
                // JSON-encoded so a value with newlines stays on one line.
                let value = entry["value"]
                    .as_str()
                    .map(|value| json!(value).to_string());
                println!(
                    "{:<32}  {:<8}  {}",
                    field("name"),
                    field("kind"),
                    value.as_deref().unwrap_or("-")
                );
            }
        }
        Command::Set {
            sandbox,
            environment,
            secret,
            entries,
        } => {
            if entries.iter().filter(|entry| !entry.contains('=')).count() > 1 {
                bail!("only one value can come from stdin: pass the others as KEY=VALUE");
            }
            for entry in entries {
                let (name, value) = match entry.split_once('=') {
                    Some((name, value)) => (name.to_string(), value.to_string()),
                    None => {
                        let mut value = String::new();
                        std::io::stdin()
                            .read_to_string(&mut value)
                            .context("could not read the value from stdin")?;
                        // Drop the one trailing newline a terminal or `echo` adds.
                        let value = value
                            .strip_suffix('\n')
                            .map(|value| value.strip_suffix('\r').unwrap_or(value))
                            .unwrap_or(&value);
                        (entry, value.to_string())
                    }
                };
                let body =
                    json!({ "kind": if secret { "secret" } else { "variable" }, "value": value });
                api.call(
                    Method::PUT,
                    &format!(
                        "{}/{name}",
                        path(sandbox.as_deref(), environment.as_deref())
                    ),
                    Some(body),
                )
                .await?;
            }
        }
        Command::Rm {
            sandbox,
            environment,
            names,
        } => {
            for name in names {
                api.call(
                    Method::DELETE,
                    &format!(
                        "{}/{name}",
                        path(sandbox.as_deref(), environment.as_deref())
                    ),
                    None,
                )
                .await?;
            }
        }
    }
    Ok(())
}

#[derive(Subcommand)]
pub enum EnvironmentCommand {
    /// List environments
    ///
    /// List environments, with the current version of each and how many
    /// sandboxes use it.
    Ls,
    /// Create an empty environment
    ///
    /// Create an empty environment; `isles env set --environment NAME ...`
    /// fills it. An existing one is left unchanged.
    New {
        name: String,
        /// What it is for.
        #[arg(long, value_name = "TEXT")]
        description: Option<String>,
    },
    /// Remove environments and their contents
    ///
    /// Remove environments and their contents. Refused while sandboxes created
    /// in one exist.
    Rm {
        #[arg(required = true)]
        names: Vec<String>,
    },
    /// List an environment's versions
    ///
    /// List an environment's versions, newest first, with what each changed.
    Versions {
        #[arg(default_value = "default")]
        name: String,
    },
    /// Show what changed between two versions of an environment
    ///
    /// Show what changed between two versions of an environment, by name.
    /// Without TO, compares with the newest.
    Diff {
        name: String,
        from: u32,
        to: Option<u32>,
    },
}

pub async fn environments(api: &Api, command: EnvironmentCommand) -> anyhow::Result<()> {
    match command {
        EnvironmentCommand::Ls => {
            let reply = api.call(Method::GET, "/v1/environments", None).await?;
            println!(
                "{:<40}  {:>7}  {:>7}  {:>9}  DESCRIPTION",
                "NAME", "VERSION", "ENTRIES", "SANDBOXES"
            );
            for environment in reply["environments"].as_array().into_iter().flatten() {
                let text = |name: &str| environment[name].as_str().unwrap_or_default();
                println!(
                    "{:<40}  {:>7}  {:>7}  {:>9}  {}",
                    text("name"),
                    environment["version"],
                    environment["entries"],
                    environment["sandboxes"],
                    text("description")
                );
            }
        }
        EnvironmentCommand::New { name, description } => {
            api.call(
                Method::PUT,
                &format!("/v1/environments/{name}"),
                Some(json!({ "description": description })),
            )
            .await?;
        }
        EnvironmentCommand::Rm { names } => {
            for name in names {
                api.call(Method::DELETE, &format!("/v1/environments/{name}"), None)
                    .await
                    .with_context(|| format!("could not remove {name}"))?;
            }
        }
        EnvironmentCommand::Versions { name } => {
            let reply = api
                .call(
                    Method::GET,
                    &format!("/v1/environments/{name}/versions"),
                    None,
                )
                .await?;
            println!("{:>7}  {:<20}  {:<42}  CHANGES", "VERSION", "MADE", "BY");
            for version in reply["versions"].as_array().into_iter().flatten() {
                let changes = version["changes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|change| {
                        let sign = match change["change"].as_str() {
                            Some("added") => '+',
                            Some("removed") => '-',
                            _ => '~',
                        };
                        format!("{sign}{}", change["name"].as_str().unwrap_or_default())
                    });
                println!(
                    "{:>7}  {:<20}  {:<42}  {}",
                    version["version"],
                    version["created_at"].as_str().unwrap_or_default(),
                    version["created_by"].as_str().unwrap_or("-"),
                    changes.collect::<Vec<_>>().join(" ")
                );
            }
        }
        EnvironmentCommand::Diff { name, from, to } => {
            let to = match to {
                Some(to) => json!(to),
                None => api
                    .call(Method::GET, &format!("/v1/environments/{name}"), None)
                    .await?["version"]
                    .clone(),
            };
            let reply = api
                .call(
                    Method::GET,
                    &format!("/v1/environments/{name}/diff?from={from}&to={to}"),
                    None,
                )
                .await?;
            for (list, sign) in [("added", '+'), ("changed", '~'), ("removed", '-')] {
                for entry in reply[list].as_array().into_iter().flatten() {
                    println!(
                        "{sign} {:<32}  {}",
                        entry["name"].as_str().unwrap_or_default(),
                        entry["kind"].as_str().unwrap_or_default()
                    );
                }
            }
        }
    }
    Ok(())
}
