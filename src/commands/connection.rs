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
    /// List connections and the environments that include each
    Ls,
    /// List the providers
    ///
    /// List the providers a connection can be created for with only a key
    Presets,
    /// Create a connection
    ///
    /// `isles connection add claude --preset anthropic <key`. The key is read
    /// from stdin and is never shown again.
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
        /// A variable set in the sandbox, with `{url}` for the address it
        /// reaches the first host at and `{token}` for its token. Repeatable.
        #[arg(long = "var", value_name = "NAME=VALUE")]
        variables: Vec<String>,
        /// Do not add it to the default environment: no sandbox can use it
        /// until an environment includes it.
        #[arg(long)]
        detached: bool,
    },
    /// Create a connection by signing in to a subscription
    ///
    /// `isles connection sign-in chatgpt` prints a page to open and a code to
    /// enter there, then waits; `isles connection sign-in claude` reads the
    /// token printed by `claude setup-token` from stdin. Signing in again under
    /// the same name renews that connection's tokens.
    SignIn {
        /// `claude` or `chatgpt`.
        provider: String,
        /// Name for the connection. Defaults to the provider.
        #[arg(long)]
        name: Option<String>,
    },
    /// Replace its key with one read from stdin.
    Rotate { name: String },
    /// Refuse every request through it
    ///
    /// Refuse every request through it from now on, without removing it
    Block { name: String },
    /// Let requests through it again.
    Unblock { name: String },
    /// Add it to the default environment
    ///
    /// Every sandbox can use it from its next start.
    Attach { name: String },
    /// Remove it from the default environment
    ///
    /// Sandboxes lose it at once.
    Detach { name: String },
    /// Remove connections and their keys.
    Rm {
        #[arg(required = true)]
        names: Vec<String>,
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

fn default_environment_path(name: &str) -> String {
    format!("/v1/environments/default/connections/{name}")
}

pub async fn run(api: &Api, command: Command) -> anyhow::Result<()> {
    match command {
        Command::Ls => {
            let reply = api.call(Method::GET, "/v1/connections", None).await?;
            println!(
                "{:<24}  {:<20}  {:<32}  {:<13}  {:<20}  ENVIRONMENTS",
                "NAME", "PRESET", "HOSTS", "STATE", "AGENTS"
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
                    "{:<24}  {:<20}  {:<32}  {:<13}  {:<20}  {}",
                    field("name"),
                    field("preset"),
                    joined("hosts"),
                    state,
                    joined("agents"),
                    joined("environments")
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
            body.insert("secret".into(), json!(read_secret()?));
            api.call(Method::POST, "/v1/connections", Some(Value::Object(body)))
                .await?;
            if !detached {
                api.call(Method::PUT, &default_environment_path(&name), None)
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
        Command::Attach { name } => {
            api.call(Method::PUT, &default_environment_path(&name), None)
                .await?;
        }
        Command::Detach { name } => {
            api.call(Method::DELETE, &default_environment_path(&name), None)
                .await?;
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
