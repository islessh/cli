mod inventory;
mod power;
pub use inventory::{list, signed_in, whoami};
pub use power::{active, idle, new, resize, sleep, sleep_named, start, stop};

use crate::api::Api;
use anyhow::{Context, Result, ensure};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
struct AbuseHold {
    reason: String,
}

impl AbuseHold {
    fn status(&self) -> &'static str {
        match self.reason.as_str() {
            "service_fanout" => "paused (same login or database port on many hosts)",
            "network_scan" | "scanning" => "paused (many network destinations)",
            "port_scan" => "paused (many destination ports)",
            "flood" => "paused (high outbound traffic)",
            _ => "paused",
        }
    }
}

#[derive(Deserialize)]
struct Machine {
    id: String,
    name: String,
    state: String,
    size: u32,
    health: String,
    operation: Option<String>,
    archived: bool,
    host: String,
    delete_at: Option<String>,
    stopped_for: Option<String>,
    abuse_hold: Option<AbuseHold>,
}
impl Machine {
    fn status(&self) -> Result<()> {
        ensure!(self.health == "healthy", "{} is {}", self.name, self.health);
        if let Some(op) = &self.operation {
            anyhow::bail!("{} has an operation in progress ({op})", self.name)
        }
        Ok(())
    }
}
#[derive(Deserialize)]
struct Page {
    sandboxes: Vec<Machine>,
    next: Option<String>,
}

pub async fn remove(api: &Api, names: Vec<String>) -> Result<()> {
    for name in &names {
        path(name)?;
    }
    for name in names {
        api.call(Method::DELETE, &path(&name)?, None)
            .await
            .with_context(|| format!("could not remove {name}"))?;
    }
    Ok(())
}

pub async fn fork(api: &Api, name: &str, names: Vec<String>, count: usize) -> Result<()> {
    let body = if names.is_empty() {
        ensure!((1..=64).contains(&count), "choose between 1 and 64 copies");
        json!({"count":count})
    } else {
        json!({"names":names})
    };
    let result: Page = api
        .read(Method::POST, &format!("{}/fork", path(name)?), Some(body))
        .await?;
    for copy in result.sandboxes {
        println!("{}", copy.name);
    }
    Ok(())
}
pub async fn egress(
    api: &Api,
    name: &str,
    mode: String,
    cidrs: Vec<String>,
    domains: Vec<String>,
) -> Result<()> {
    let rules = json!({"mode":mode,"cidrs":cidrs,"domains":domains});
    api.call(Method::PUT, &format!("{}/egress", path(name)?), Some(rules))
        .await?;
    Ok(())
}
pub fn path(name: &str) -> Result<String> {
    ensure!(
        !name.is_empty()
            && name.len() <= 40
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
        "invalid sandbox name"
    );
    Ok(format!("/v1/sandboxes/{name}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_are_single_segments() {
        for name in ["", "a/b", "..", "?x", "x#", "%2e", "a\n"] {
            assert!(super::path(name).is_err())
        }
    }
}
