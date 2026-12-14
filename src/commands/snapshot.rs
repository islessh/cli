use clap::Subcommand;
use reqwest::Method;

use crate::api::Api;

#[derive(Subcommand)]
pub enum Command {
    /// Save a sandbox as it is now
    ///
    /// Save a sandbox as it is now: its disk, and its memory if it is running.
    /// Inside a sandbox the name may be omitted: it saves itself.
    New { name: Option<String> },
    /// List snapshots.
    Ls,
    /// Remove a snapshot
    ///
    /// Remove a snapshot. Sandboxes created from it are unaffected.
    Rm { id: String },
}

pub async fn run(api: &Api, command: Command) -> anyhow::Result<()> {
    match command {
        // main routes `new` to `save`, since inside a sandbox it needs no key.
        Command::New { .. } => unreachable!("handled in main"),
        Command::Ls => {
            let reply = api.call(Method::GET, "/v1/snapshots", None).await?;
            println!("{:<14}  {:<24}  CREATED", "ID", "FROM");
            for snapshot in reply["snapshots"].as_array().into_iter().flatten() {
                let field = |name: &str| snapshot[name].as_str().unwrap_or_default().to_string();
                println!(
                    "{:<14}  {:<24}  {}",
                    field("id"),
                    field("source"),
                    field("created_at")
                );
            }
        }
        Command::Rm { id } => {
            api.call(Method::DELETE, &format!("/v1/snapshots/{id}"), None)
                .await?;
        }
    }
    Ok(())
}

/// `path` is `/v1/sandboxes/<name>`, or `/v1/self` on the sandbox's own node.
pub async fn save(api: &Api, path: &str) -> anyhow::Result<()> {
    let snapshot = api
        .call(Method::POST, &format!("{path}/snapshots"), None)
        .await?;
    println!("{}", snapshot["id"].as_str().unwrap_or_default());
    Ok(())
}
