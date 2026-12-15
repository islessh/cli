use std::io::Read;

use anyhow::{Context, bail};
use clap::Subcommand;
use reqwest::Method;
use serde_json::{Map, Value, json};

use crate::api::Api;

#[derive(Subcommand)]
pub enum Command {
    /// List connections
    ///
    /// Shows the environments that include each connection and the address
    /// sandboxes reach it at.
    Ls,
    /// List connection presets
    ///
    /// A preset is a provider that needs only a key to create a connection.
    Presets,
    /// Create a connection
    ///
    /// `isles connection add claude --preset anthropic <key`. Reads the key
    /// from stdin. Isles never shows it again.
    Add {
        name: String,
        /// One of `isles connection presets`, or `custom` with --host,
        /// --header and --var.
        #[arg(long, default_value = "custom")]
        preset: String,
        /// A host the key may be sent to, in place of the preset's. Repeatable.
        #[arg(long = "host", value_name = "HOST")]
        hosts: Vec<String>,
        /// The request header that carries the key.
        #[arg(long)]
        header: Option<String>,
        /// The header's value, with `{secret}` where the key goes: `Bearer {secret}`.
        #[arg(long)]
        format: Option<String>,
        /// A variable to set in the sandbox, with `{url}` for the connection's
        /// address and `{token}` for the sandbox's token. Repeatable.
        #[arg(long = "var", value_name = "NAME=VALUE")]
        variables: Vec<String>,
        /// The connection is an MCP server at this path on the first host:
        /// `--mcp /mcp`. Every agent that runs on a connection gets it.
        #[arg(long, value_name = "PATH")]
        mcp: Option<String>,
        /// Do not add it to the default environment: no sandbox can use it
        /// until an environment includes it.
        #[arg(long)]
        detached: bool,
    },
    /// Create a connection by signing in to a subscription
    ///
    /// `isles connection sign-in chatgpt` prints a page to open and a code to
    /// enter there, then waits. `isles connection sign-in claude` reads
    /// the token printed by `claude setup-token` from stdin. Signing in again under
    /// the same name renews that connection's tokens.
    SignIn {
        /// `claude` or `chatgpt`.
        provider: String,
        /// Name for the connection. Defaults to the provider.
        #[arg(long)]
        name: Option<String>,
    },
    /// Connect GitHub repositories
    ///
    /// Uses an installation of the Isles GitHub App. Sandboxes can clone and
    /// push to the repositories the connection covers.
    Github {
        #[command(subcommand)]
        command: Github,
    },
    /// Replace a connection's key with one read from stdin.
    Rotate { name: String },
    /// Block every request through a connection
    ///
    /// The connection stays until removed. `unblock` lets requests through again.
    Block { name: String },
    /// Let requests through a blocked connection again.
    Unblock { name: String },
    /// Add a connection to an environment
    ///
    /// Uses the default environment unless --environment is set. Its sandboxes
    /// can use the connection from their next start.
    Attach {
        name: String,
        /// The environment, instead of the default one.
        #[arg(long, value_name = "NAME")]
        environment: Option<String>,
    },
    /// Remove a connection from an environment
    ///
    /// Uses the default environment unless --environment is set. Sandboxes lose
    /// the connection at once.
    Detach {
        name: String,
        /// The environment, instead of the default one.
        #[arg(long, value_name = "NAME")]
        environment: Option<String>,
    },
    /// Remove connections and their keys.
    Rm {
        #[arg(required = true)]
        names: Vec<String>,
    },
}

#[derive(Subcommand)]
pub enum Github {
    /// Print the link to install the App
    ///
    /// Also prints the state to pass to `finish`.
    Install {
        /// Name for the connection.
        #[arg(long, default_value = "github")]
        name: String,
    },
    /// Create the connection from an installation
    ///
    /// Takes the installation ID and code from GitHub, and the state from
    /// `install`.
    Finish {
        installation_id: u64,
        code: String,
        state: String,
    },
    /// List the repositories the installation can reach
    Repos { name: String },
    /// Set the repositories the connection covers
    ///
    /// Each as owner/name. With none, no sandbox gets the connection.
    Cover {
        name: String,
        repositories: Vec<String>,
        /// Narrow what its token may do: `--permission contents=read`. Repeatable.
        #[arg(long = "permission", value_name = "NAME=LEVEL")]
        permissions: Vec<String>,
    },
}

fn read_secret() -> anyhow::Result<String> {
    let mut value = String::new();
    std::io::stdin()
        .read_to_string(&mut value)
        .context("could not read the key from stdin")?;
    let value = value.trim();
    if value.is_empty() {
        bail!("no key on stdin");
    }
    Ok(value.to_string())
}

fn environment_path(name: &str, environment: Option<&str>) -> String {
    format!(
        "/v1/environments/{}/connections/{name}",
        environment.unwrap_or("default")
    )
}

pub async fn run(api: &Api, command: Command) -> anyhow::Result<()> {
    match command {
        Command::Ls => {
            let reply = api.call(Method::GET, "/v1/connections", None).await?;
            println!(
                "{:<24}  {:<20}  {:<32}  {:<13}  {:<20}  {:<20}  URL",
                "NAME", "PRESET", "HOSTS", "STATE", "AGENTS", "ENVIRONMENTS"
            );
            for connection in reply["connections"].as_array().into_iter().flatten() {
                let joined = |name: &str| {
                    connection[name]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(",")
                };
                let field = |name: &str| connection[name].as_str().unwrap_or_default();
                let state = match field("status") {
                    "ok" => "open",
                    other => other,
                };
                println!(
                    "{:<24}  {:<20}  {:<32}  {:<13}  {:<20}  {:<20}  {}",
                    field("name"),
                    field("preset"),
                    joined("hosts"),
                    state,
                    joined("agents"),
                    joined("environments"),
                    field("url")
                );
            }
        }
        Command::Presets => {
            let reply = api
                .call(Method::GET, "/v1/connection-presets", None)
                .await?;
            println!(
                "{:<12}  {:<24}  {:<16}  VARIABLES",
                "NAME", "HOSTS", "HEADER"
            );
            for preset in reply["presets"].as_array().into_iter().flatten() {
                let hosts = preset["hosts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(",");
                let variables = preset["variables"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(name, _)| name.as_str())
                    .collect::<Vec<_>>()
                    .join(",");
                println!(
                    "{:<12}  {:<24}  {:<16}  {}",
                    preset["name"].as_str().unwrap_or_default(),
                    hosts,
                    preset["header"].as_str().unwrap_or_default(),
                    variables
                );
            }
        }
        Command::Add {
            name,
            preset,
            hosts,
            header,
            format,
            variables,
            mcp,
            detached,
        } => {
            let mut body = Map::new();
            body.insert("name".into(), json!(name));
            body.insert("preset".into(), json!(preset));
            if !hosts.is_empty() {
                body.insert("hosts".into(), json!(hosts));
            }
            if let Some(header) = header {
                body.insert("header".into(), json!(header));
            }
            if let Some(format) = format {
                body.insert("format".into(), json!(format));
            }
            if !variables.is_empty() {
                let mut set = Map::new();
                for variable in variables {
                    let (key, value) = variable
                        .split_once('=')
                        .with_context(|| format!("--var takes NAME=VALUE, got {variable}"))?;
                    set.insert(key.to_string(), json!(value));
                }
                body.insert("variables".into(), Value::Object(set));
            }
            if let Some(mcp) = mcp {
                body.insert("mcp".into(), json!(mcp));
            }
            body.insert("secret".into(), json!(read_secret()?));
            api.call(Method::POST, "/v1/connections", Some(Value::Object(body)))
                .await?;
            if !detached {
                api.call(Method::PUT, &environment_path(&name, None), None)
                    .await?;
            }
        }
        Command::SignIn { provider, name } => {
            let mut body = Map::new();
            body.insert("provider".into(), json!(provider));
            if let Some(name) = name {
                body.insert("connection".into(), json!(name));
            }
            let sign_in = api
                .call(Method::POST, "/v1/sign-ins", Some(Value::Object(body)))
                .await?;
            let path = format!(
                "/v1/sign-ins/{}",
                sign_in["id"].as_str().unwrap_or_default()
            );
            let connection = match sign_in["flow"].as_str() {
                Some("token") => {
                    eprintln!(
                        "Run `{}` where you are signed in, and paste the token it prints here, then end the input (Ctrl-D):",
                        sign_in["command"].as_str().unwrap_or_default()
                    );
                    api.call(
                        Method::POST,
                        &path,
                        Some(json!({ "token": read_secret()? })),
                    )
                    .await?
                }
                _ => {
                    eprintln!(
                        "Open {} and enter the code {}",
                        sign_in["url"].as_str().unwrap_or_default(),
                        sign_in["code"].as_str().unwrap_or_default()
                    );
                    eprintln!("Waiting for you to sign in there...");
                    let interval = std::time::Duration::from_secs(
                        sign_in["interval"].as_u64().unwrap_or(5).clamp(1, 60),
                    );
                    loop {
                        tokio::time::sleep(interval).await;
                        let poll = api.call(Method::POST, &path, None).await?;
                        if poll["status"].as_str() != Some("pending") {
                            break poll;
                        }
                    }
                }
            };
            println!(
                "signed in: connection {}",
                connection["name"].as_str().unwrap_or_default()
            );
        }
        Command::Github { command } => github(api, command).await?,
        Command::Rotate { name } => {
            api.call(
                Method::PATCH,
                &format!("/v1/connections/{name}"),
                Some(json!({ "secret": read_secret()? })),
            )
            .await?;
        }
        Command::Block { name } => {
            api.call(
                Method::PATCH,
                &format!("/v1/connections/{name}"),
                Some(json!({ "blocked": true })),
            )
            .await?;
        }
        Command::Unblock { name } => {
            api.call(
                Method::PATCH,
                &format!("/v1/connections/{name}"),
                Some(json!({ "blocked": false })),
            )
            .await?;
        }
        Command::Attach { name, environment } => {
            let path = environment_path(&name, environment.as_deref());
            api.call(Method::PUT, &path, None).await?;
        }
        Command::Detach { name, environment } => {
            let path = environment_path(&name, environment.as_deref());
            api.call(Method::DELETE, &path, None).await?;
        }
        Command::Rm { names } => {
            for name in names {
                api.call(Method::DELETE, &format!("/v1/connections/{name}"), None)
                    .await?;
            }
        }
    }
    Ok(())
}

async fn github(api: &Api, command: Github) -> anyhow::Result<()> {
    match command {
        Github::Install { name } => {
            let install = api
                .call(
                    Method::GET,
                    &format!("/v1/github/install?connection={name}"),
                    None,
                )
                .await?;
            println!("{}", install["url"].as_str().unwrap_or_default());
            eprintln!(
                "Install it there, then run: isles connection github finish <installation id> <code> {}",
                install["state"].as_str().unwrap_or_default()
            );
        }
        Github::Finish {
            installation_id,
            code,
            state,
        } => {
            let body = json!({ "installation_id": installation_id, "code": code, "state": state });
            let connection = api
                .call(Method::POST, "/v1/github/install", Some(body))
                .await?;
            println!(
                "connection {} to {}",
                connection["name"].as_str().unwrap_or_default(),
                connection["github"]["account"].as_str().unwrap_or_default()
            );
        }
        Github::Repos { name } => {
            let reply = api
                .call(
                    Method::GET,
                    &format!("/v1/connections/{name}/repositories"),
                    None,
                )
                .await?;
            for repository in reply["repositories"].as_array().into_iter().flatten() {
                println!("{}", repository["name"].as_str().unwrap_or_default());
            }
        }
        Github::Cover {
            name,
            repositories,
            permissions,
        } => {
            let mut body = Map::new();
            body.insert("repositories".into(), json!(repositories));
            if !permissions.is_empty() {
                let mut set = Map::new();
                for permission in permissions {
                    let (key, level) = permission.split_once('=').with_context(|| {
                        format!("--permission takes NAME=LEVEL, got {permission}")
                    })?;
                    set.insert(key.to_string(), json!(level));
                }
                body.insert("permissions".into(), Value::Object(set));
            }
            api.call(
                Method::PATCH,
                &format!("/v1/connections/{name}"),
                Some(Value::Object(body)),
            )
            .await?;
        }
    }
    Ok(())
}
