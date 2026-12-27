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
    /// Shows the environments each connection is attached to, and the address
    /// that sandboxes send requests to.
    Ls,
    /// List connection presets
    ///
    /// A preset has a provider's settings, so you only need a key to connect it.
    Presets,
    /// Create a connection
    ///
    /// Reads the key from stdin: `isles connection add claude --preset anthropic
    /// < key.txt`. Isles never shows the key again. Also attaches the connection
    /// to the default environment.
    Add {
        name: String,
        /// A name from `isles connection presets`, or `custom` to set --host,
        /// --header, --format and --var yourself.
        #[arg(long, default_value = "custom")]
        preset: String,
        /// A host that Isles may send the key to, such as `api.example.com`.
        /// Replaces the preset's hosts. Repeatable.
        #[arg(long = "host", value_name = "HOST")]
        hosts: Vec<String>,
        /// The request header that carries the key.
        #[arg(long)]
        header: Option<String>,
        /// The header's value, with `{secret}` for the key, such as `Bearer {secret}`.
        #[arg(long)]
        format: Option<String>,
        /// An environment variable that sandboxes get. `{url}` stands for the
        /// connection's address and `{token}` for the sandbox's token. Repeatable.
        #[arg(long = "var", value_name = "NAME=VALUE")]
        variables: Vec<String>,
        /// The full HTTPS URL of an MCP server. Choose which agents can use it with
        /// `isles connection attach --agent`.
        #[arg(long, value_name = "URL")]
        mcp: Option<String>,
        /// Do not attach it to the default environment. No sandbox can use it
        /// until you attach it to one.
        #[arg(long)]
        detached: bool,
    },
    /// Create a connection by signing in to a subscription
    ///
    /// For `chatgpt`, open the page it prints and enter the code. For `claude`,
    /// run `claude setup-token` and pass the token it prints on stdin. To use the
    /// connection, turn on an agent with `isles agent use`.
    SignIn {
        /// `claude` or `chatgpt`.
        provider: String,
        /// Name for the connection. Defaults to the provider. To renew a sign-in,
        /// use the name of its connection.
        #[arg(long)]
        name: Option<String>,
    },
    /// Connect GitHub repositories
    ///
    /// Install the Isles GitHub App, then choose which repositories sandboxes can
    /// use. Attach the connection to an environment to give its sandboxes access.
    Github {
        #[command(subcommand)]
        command: Github,
    },
    /// Replace a connection's key with one read from stdin
    Rotate { name: String },
    /// Block every request through a connection
    ///
    /// The connection stays attached. To allow requests again, use
    /// `isles connection unblock`.
    Block { name: String },
    /// Allow requests through a blocked connection again
    Unblock { name: String },
    /// Attach a connection to an environment
    ///
    /// Its sandboxes can use the connection from their next start.
    Attach {
        name: String,
        /// A coding agent that can use this MCP server in the environment. Replaces
        /// the current selection. Repeatable.
        #[arg(long = "agent", value_name = "AGENT", value_parser = ["claude-code", "codex", "opencode"])]
        agents: Vec<String>,
        /// Turn the MCP server off for every agent without detaching it.
        #[arg(long, conflicts_with = "agents")]
        clear_agents: bool,
        /// Use this environment instead of the default one.
        #[arg(long, value_name = "NAME")]
        environment: Option<String>,
    },
    /// Detach a connection from an environment
    ///
    /// Its sandboxes lose access immediately. Agents that use the connection there
    /// are turned off.
    Detach {
        name: String,
        /// Use this environment instead of the default one.
        #[arg(long, value_name = "NAME")]
        environment: Option<String>,
    },
    /// Remove connections and their keys
    ///
    /// Sandboxes lose access immediately.
    Rm {
        #[arg(required = true)]
        names: Vec<String>,
    },
}

#[derive(Subcommand)]
pub enum Github {
    /// Print the link to install the GitHub App
    ///
    /// Also prints the command to run next, with a state that works for an hour.
    Install {
        /// Name for the connection.
        #[arg(long, default_value = "github")]
        name: String,
    },
    /// Create the connection after you install the GitHub App
    ///
    /// GitHub gives you the installation ID and the code. The state is from
    /// `isles connection github install`.
    Finish {
        installation_id: u64,
        code: String,
        state: String,
    },
    /// List the repositories you can choose from
    Repos { name: String },
    /// Choose the repositories sandboxes can use
    ///
    /// Write each as owner/name. The list replaces the one before. Without any,
    /// no sandbox can use the connection.
    Cover {
        name: String,
        repositories: Vec<String>,
        /// A GitHub permission to give, such as `contents=read` or
        /// `pull_requests=write`. Replaces the ones before. If you never set any,
        /// the token gets all of the App's permissions. Repeatable.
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
                        "run `{}` where you are signed in, paste the token it prints here, then end the input with Ctrl-D:",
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
                        "open {} and enter the code {}",
                        sign_in["url"].as_str().unwrap_or_default(),
                        sign_in["code"].as_str().unwrap_or_default()
                    );
                    eprintln!("waiting for the sign-in");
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
        Command::Attach {
            name,
            environment,
            agents,
            clear_agents,
        } => {
            let path = environment_path(&name, environment.as_deref());
            let body = (clear_agents || !agents.is_empty()).then(|| json!({"mcp_agents":agents}));
            api.call(Method::PUT, &path, body).await?;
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
                "install the GitHub App there, then run: isles connection github finish <installation id> <code> {}",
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
