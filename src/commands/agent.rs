use clap::Subcommand;
use reqwest::Method;
use serde_json::{Map, Value, json};

use crate::api::Api;

#[derive(Subcommand)]
pub enum Command {
    /// List agents
    ///
    /// Shows each agent's connection and model, and the presets it can use.
    Ls {
        /// Use this environment instead of the default one.
        #[arg(long, value_name = "NAME")]
        environment: Option<String>,
    },
    /// Turn on an agent with a connection as its login
    ///
    /// Such as `isles agent use codex chatgpt`. Without --environment, this also
    /// attaches the connection to the default environment. Sandboxes get the
    /// change at their next start.
    Use {
        agent: String,
        connection: String,
        /// The model to use. Without it, the model stays the same, unless the new
        /// connection has another preset.
        #[arg(long)]
        model: Option<String>,
        /// Use this environment instead of the default one.
        #[arg(long, value_name = "NAME")]
        environment: Option<String>,
    },
    /// Change the model an agent uses
    ///
    /// Use `-` for the default model. Sandboxes get the change at their next start.
    Model {
        agent: String,
        model: String,
        /// Use this environment instead of the default one.
        #[arg(long, value_name = "NAME")]
        environment: Option<String>,
    },
    /// Turn off an agent
    ///
    /// The connection it used stays attached to its environments.
    Clear {
        agent: String,
        /// Use this environment instead of the default one.
        #[arg(long, value_name = "NAME")]
        environment: Option<String>,
    },
}

fn agents_path(environment: Option<&str>) -> String {
    match environment {
        None | Some("default") => "/v1/agents".into(),
        Some(name) => format!("/v1/environments/{name}/agents"),
    }
}

pub async fn run(api: &Api, command: Command) -> anyhow::Result<()> {
    let put = |environment: Option<String>, agent: String, body: Value| async move {
        let path = agents_path(environment.as_deref());
        api.call(Method::PUT, &format!("{path}/{agent}"), Some(body))
            .await
    };
    match command {
        Command::Ls { environment } => {
            let path = agents_path(environment.as_deref());
            let reply = api.call(Method::GET, &path, None).await?;
            println!(
                "{:<14}  {:<24}  {:<36}  {:<9}  RUNS ON",
                "NAME", "CONNECTION", "MODEL", "STATE"
            );
            for agent in reply["agents"].as_array().into_iter().flatten() {
                let field = |name: &str| agent[name].as_str().unwrap_or("-");
                let presets = agent["accepts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|accept| accept["preset"].as_str());
                let presets = presets.collect::<Vec<_>>().join(",");
                let state = match (
                    agent["connection"].is_null(),
                    agent["ready"].as_bool().unwrap_or_default(),
                ) {
                    (true, _) => "-",
                    (false, true) => "ready",
                    (false, false) => "not ready",
                };
                println!(
                    "{:<14}  {:<24}  {:<36}  {:<9}  {}",
                    field("name"),
                    field("connection"),
                    field("model"),
                    state,
                    presets
                );
            }
        }
        Command::Use {
            agent,
            connection,
            model,
            environment,
        } => {
            let mut body = Map::new();
            body.insert("connection".into(), json!(connection));
            if let Some(model) = model {
                body.insert("model".into(), json!(model));
            }
            put(environment, agent, Value::Object(body)).await?;
        }
        Command::Model {
            agent,
            model,
            environment,
        } => {
            put(
                environment,
                agent,
                json!({ "model": if model == "-" { Value::Null } else { json!(model) } }),
            )
            .await?;
        }
        Command::Clear { agent, environment } => {
            let path = agents_path(environment.as_deref());
            api.call(Method::DELETE, &format!("{path}/{agent}"), None)
                .await?;
        }
    }
    Ok(())
}
