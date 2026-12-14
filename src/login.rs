//! `isles login`: sign in through the browser, or with a key from stdin.

use std::io::{BufRead, IsTerminal};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use crate::api::{self, Api};

pub async fn run(with_key: bool) -> anyhow::Result<()> {
    if with_key || !std::io::stdin().is_terminal() {
        return with_pasted_key().await;
    }
    let http = reqwest::Client::new();
    let url = api::api_url();
    let started = http
        .post(format!("{url}/v1/cli-logins"))
        .json(&json!({ "name": machine_name() }))
        .send()
        .await
        .with_context(|| format!("could not reach {url}"))?;
    // Not set up, or an API from before there was browser sign-in.
    if matches!(
        started.status(),
        StatusCode::SERVICE_UNAVAILABLE | StatusCode::NOT_FOUND
    ) {
        eprintln!("browser sign-in is not available here");
        return with_pasted_key().await;
    }
    let started = reply(started).await?;
    let text = |field: &str| started[field].as_str().unwrap_or_default();
    let address = text("verification_uri_complete");
    eprintln!("code: {}", text("user_code"));
    eprintln!("approve it at {address}");
    if can_open(address) {
        let _ = webbrowser::open(address);
    }

    let interval = Duration::from_secs(started["interval"].as_u64().unwrap_or(2).max(1));
    let expires =
        Instant::now() + Duration::from_secs(started["expires_in"].as_u64().unwrap_or(600));
    let ask = json!({ "device_code": text("device_code") });
    let granted = loop {
        tokio::time::sleep(interval).await;
        if Instant::now() >= expires {
            bail!("the sign-in ran out; run `isles login` again");
        }
        let asked = http.post(format!("{url}/v1/cli-logins/token")).json(&ask);
        let asked = asked
            .send()
            .await
            .with_context(|| format!("could not reach {url}"))?;
        let status = asked.status();
        let body: Value = asked.json().await.unwrap_or_default();
        if status.is_success() {
            break body;
        }
        match body["error"]["code"].as_str() {
            Some("authorization_pending" | "rate_limited") => {}
            Some("denied") => bail!("the sign-in was denied"),
            Some("expired") => bail!("the sign-in ran out; run `isles login` again"),
            _ => bail!("{}", refusal(status, &body)),
        }
    };
    api::save_key(granted["key"].as_str().context("the reply has no key")?)?;
    eprintln!(
        "signed in to {}",
        granted["org"].as_str().unwrap_or_default()
    );
    Ok(())
}

async fn with_pasted_key() -> anyhow::Result<()> {
    eprintln!("Paste an API key and press Enter:");
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    let key = line.trim().to_string();
    if !key.starts_with("isl_") {
        bail!("that does not look like an API key; they start with isl_");
    }
    // Check the key works before saving it.
    Api::with_key(key.clone())?
        .call(Method::GET, "/v1/sandboxes", None)
        .await?;
    api::save_key(&key)
}

async fn reply(response: reqwest::Response) -> anyhow::Result<Value> {
    let status = response.status();
    let body: Value = response.json().await.unwrap_or_default();
    if !status.is_success() {
        bail!("{}", refusal(status, &body));
    }
    Ok(body)
}

fn refusal(status: StatusCode, body: &Value) -> String {
    match body["error"]["message"].as_str() {
        Some(message) => message.to_string(),
        None => status.to_string(),
    }
}

/// This machine's name as the API takes one: up to 64 printable characters.
fn machine_name() -> String {
    let name = gethostname::gethostname();
    let name: String = name
        .to_string_lossy()
        .chars()
        .filter(|c| c.is_ascii_graphic() || c.is_alphanumeric())
        .take(64)
        .collect();
    if name.is_empty() { "cli".into() } else { name }
}

/// Only a web address is opened, and only where there is a desktop to open it on.
fn can_open(address: &str) -> bool {
    #[cfg(all(unix, not(target_os = "macos")))]
    if ["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .all(|name| std::env::var_os(name).is_none_or(|value| value.is_empty()))
    {
        return false;
    }
    address.starts_with("https://") || address.starts_with("http://")
}
