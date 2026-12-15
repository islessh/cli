use clap::Subcommand;
use reqwest::Method;
use serde_json::{Map, Value, json};

use crate::api::Api;

#[derive(Subcommand)]
pub enum Command {
    /// List agents
    ///
    /// Shows each agent's connection and the connection kinds it supports.
    Ls,
    /// Run an agent on a connection
    ///
    /// `isles agent use codex chatgpt`. Adds the connection to the default
    /// environment when it is missing there.
    Use {
        agent: String,
        connection: String,
        /// The model it starts with, instead of the connection's default.
        #[arg(long)]
        model: Option<String>,
    },
    /// Change the model an agent starts with
    ///
    /// `-` restores the default.
    Model { agent: String, model: String },
    /// Take an agent off its connection
    ///
    /// The connection stays in the default environment.
    Clear { agent: String },
}

pub async fn run(api: &Api, command: Command) -> anyhow::Result<()> {
    let put = |agent: String, body: Value| async move {
        api.call(Method::PUT, &format!("/v1/agents/{agent}"), Some(body))
            .await
    };
    match command {
        Command::Ls => {
            let reply = api.call(Method::GET, "/v1/agents", None).await?;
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
        } => {
            let mut body = Map::new();
            body.insert("connection".into(), json!(connection));
            if let Some(model) = model {
                body.insert("model".into(), json!(model));
            }
            put(agent, Value::Object(body)).await?;
        }
        Command::Model { agent, model } => {
            put(
                agent,
                json!({ "model": if model == "-" { Value::Null } else { json!(model) } }),
            )
            .await?;
        }
        Command::Clear { agent } => {
            api.call(Method::DELETE, &format!("/v1/agents/{agent}"), None)
                .await?;
        }
    }
    Ok(())
}
