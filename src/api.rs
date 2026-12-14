use std::io::BufRead;
use std::path::Path;

use anyhow::{Context, anyhow, bail};
use reqwest::Method;
use serde_json::Value;

use crate::credentials::{self, Place};

const DEFAULT_API: &str = "https://api.isles.sh";
// A sandbox's gateway. The node behind it answers `/v1/self` for the sandbox
// on that link, so no key is needed.
const SANDBOX_GATEWAY: &str = "http://172.16.0.1";
// Present in every sandbox and nowhere else.
const GUEST_AGENT: &str = "/usr/local/bin/isles-guest";

pub struct Api {
    http: reqwest::Client,
    url: String,
    /// None when talking to the sandbox's own node.
    key: Option<String>,
}

pub fn in_sandbox() -> bool {
    Path::new(GUEST_AGENT).exists()
}

fn api_url() -> String {
    let url = std::env::var("ISLES_API_URL").unwrap_or_else(|_| DEFAULT_API.into());
    url.trim_end_matches('/').to_string()
}

/// The name the saved key goes under. A key for another API is kept apart,
/// so that a development key does not replace the real one.
fn account() -> String {
    let url = api_url();
    if url == DEFAULT_API {
        "api-key".into()
    } else {
        url
    }
}

pub async fn login() -> anyhow::Result<()> {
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
    match credentials::save(&account(), &key)? {
        Place::Keychain => eprintln!("saved to the system keychain"),
        Place::File(file) => eprintln!("saved to {}", file.display()),
    }
    Ok(())
}

pub fn logout() -> anyhow::Result<()> {
    if credentials::remove(&account())? {
        eprintln!("removed the saved key");
    } else {
        eprintln!("no saved key");
    }
    Ok(())
}

impl Api {
    /// Uses `ISLES_API_KEY`, falling back to the key saved by `isles login`.
    pub fn from_env() -> anyhow::Result<Self> {
        let key = match std::env::var("ISLES_API_KEY") {
            Ok(key) if !key.is_empty() => key,
            _ => credentials::load(&account())
                .ok_or_else(|| anyhow!("no API key: set ISLES_API_KEY or run `isles login`"))?,
        };
        Self::with_key(key)
    }

    fn with_key(key: String) -> anyhow::Result<Self> {
        Ok(Api {
            http: reqwest::Client::builder().build()?,
            url: api_url(),
            key: Some(key),
        })
    }

    /// A keyless client for the sandbox this runs in. Its paths are under `/v1/self`.
    pub fn for_this_sandbox() -> anyhow::Result<Self> {
        // The gateway is only reachable directly, never through a proxy.
        let http = reqwest::Client::builder().no_proxy().build()?;
        Ok(Api {
            http,
            url: SANDBOX_GATEWAY.into(),
            key: None,
        })
    }

    pub async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> anyhow::Result<Value> {
        let request = self.http.request(method, format!("{}{path}", self.url));
        let mut request = match &self.key {
            Some(key) => request.bearer_auth(key),
            None => request.header("isles-sandbox", "self"),
        };
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request
            .send()
            .await
            .with_context(|| format!("could not reach {}", self.url))?;
        let status = response.status();
        let text = response.text().await?;
        let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if !status.is_success() {
            match parsed["error"]["message"].as_str() {
                Some(message) => bail!("{message}"),
                None => bail!("{status}: {text}"),
            }
        }
        Ok(parsed)
    }

    pub async fn sandbox(&self, name: &str) -> anyhow::Result<Value> {
        self.call(Method::GET, &format!("/v1/sandboxes/{name}"), None)
            .await
    }
}
