use clap::Subcommand;
use reqwest::Method;
use serde_json::json;

use crate::api::Api;

#[derive(Subcommand)]
pub enum Command {
    /// Create an API key
    ///
    /// Prints the key, which Isles never shows again. It cannot have more
    /// permissions than the key you create it with.
    Create {
        name: String,
        /// A permission, such as sandboxes:use. Repeatable, or comma-separated.
        /// In each area, manage includes use and read, and use includes read.
        #[arg(
            short = 'p',
            long = "permission",
            value_name = "PERMISSION",
            required = true,
            value_delimiter = ','
        )]
        permissions: Vec<String>,
        /// Limit the key to this sandbox. Repeatable. By default, it can use every
        /// sandbox.
        #[arg(long = "sandbox", value_name = "NAME")]
        sandboxes: Vec<String>,
        /// Limit the key to this environment and its sandboxes. Repeatable. By
        /// default, it can use every environment.
        #[arg(long = "environment", value_name = "NAME")]
        environments: Vec<String>,
        /// When the key expires, such as 2027-01-31T00:00:00Z. By default, never.
        #[arg(long, value_name = "TIME")]
        expires: Option<String>,
    },
    /// List API keys
    ///
    /// Shows each key's permissions, limits and expiry, not the key itself.
    Ls,
    /// Revoke an API key
    ///
    /// The key stops working within a few seconds.
    Rm { id: String },
}

pub async fn run(api: &Api, command: Command) -> anyhow::Result<()> {
    match command {
        Command::Create {
            name,
            permissions,
            sandboxes,
            environments,
            expires,
        } => {
            let mut body = json!({ "name": name, "permissions": permissions });
            if !sandboxes.is_empty() {
                body["sandboxes"] = json!(sandboxes);
            }
            if !environments.is_empty() {
                body["environments"] = json!(environments);
            }
            if let Some(expires) = expires {
                body["expires_at"] = json!(expires);
            }
            let key = api.call(Method::POST, "/v1/keys", Some(body)).await?;
            // Only the key goes to stdout, so it can be piped.
            eprintln!("created {}", key["id"].as_str().unwrap_or_default());
            println!("{}", key["key"].as_str().unwrap_or_default());
        }
        Command::Ls => {
            let reply = api.call(Method::GET, "/v1/keys", None).await?;
            println!(
                "{:<36}  {:<20}  {:<12}  {:<20}  PERMISSIONS",
                "ID", "NAME", "PREFIX", "EXPIRES"
            );
            for key in reply["keys"].as_array().into_iter().flatten() {
                let field = |name: &str| key[name].as_str().unwrap_or_default().to_string();
                let list = |name: &str| {
                    key[name].as_array().map(|names| {
                        names
                            .iter()
                            .filter_map(|name| name.as_str())
                            .collect::<Vec<_>>()
                            .join(",")
                    })
                };
                let mut scope = list("permissions").unwrap_or_default();
                for limit in ["sandboxes", "environments"] {
                    if let Some(names) = list(limit) {
                        scope.push_str(&format!("  {limit}={names}"));
                    }
                }
                let expires = key["expires_at"].as_str().unwrap_or("never");
                println!(
                    "{:<36}  {:<20}  {:<12}  {:<20}  {scope}",
                    field("id"),
                    field("name"),
                    field("prefix"),
                    expires
                );
            }
        }
        Command::Rm { id } => {
            api.call(Method::DELETE, &format!("/v1/keys/{id}"), None)
                .await?;
        }
    }
    Ok(())
}
