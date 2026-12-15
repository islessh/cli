use std::path::Path;

use anyhow::{Context, anyhow};
use reqwest::{Method, StatusCode};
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
    /// Whether the key is the one `isles login` saved.
    saved: bool,
}

#[derive(Debug)]
pub struct Refused {
    pub status: StatusCode,
    pub message: String,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Refused {}

pub fn in_sandbox() -> bool {
    Path::new(GUEST_AGENT).exists()
}

pub fn api_url() -> String {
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

pub fn save_key(key: &str) -> anyhow::Result<()> {
    match credentials::save(&account(), key)? {
        Place::Keychain => eprintln!("saved to the system keychain"),
        Place::File(file) => eprintln!("saved to {}", file.display()),
    }
    Ok(())
}

pub fn logout() -> anyhow::Result<()> {
    if credentials::remove(&account())? {
        eprintln!("removed the saved API key");
    } else {
        eprintln!("no saved API key");
    }
    Ok(())
}

impl Api {
    /// Uses `ISLES_API_KEY`, falling back to the key saved by `isles login`.
    pub fn from_env() -> anyhow::Result<Self> {
        if let Ok(key) = std::env::var("ISLES_API_KEY")
            && !key.is_empty()
        {
            return Self::with_key(key);
        }
        let key = credentials::load(&account())
            .ok_or_else(|| anyhow!("no API key: set ISLES_API_KEY or run `isles login`"))?;
        Ok(Api {
            saved: true,
            ..Self::with_key(key)?
        })
    }

    pub fn with_key(key: String) -> anyhow::Result<Self> {
        Ok(Api {
            http: reqwest::Client::builder().build()?,
            url: api_url(),
            key: Some(key),
            saved: false,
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
            saved: false,
        })
    }

    pub async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> anyhow::Result<Value> {
        match self.ask(method, path, body).await? {
            Ok(value) => Ok(value),
            Err(refused) => Err(refused.into()),
        }
    }

    /// Like `call`, but a refusal comes back with its status.
    pub async fn ask(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> anyhow::Result<Result<Value, Refused>> {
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
            let message = match parsed["error"]["message"].as_str() {
                Some(message) if self.saved && status == StatusCode::UNAUTHORIZED => {
                    format!("{message}: run `isles login` again")
                }
                Some(message) => message.to_string(),
                None => format!("{status}: {text}"),
            };
            return Ok(Err(Refused { status, message }));
        }
        Ok(Ok(parsed))
    }

    pub async fn sandbox(&self, name: &str) -> anyhow::Result<Value> {
        self.call(Method::GET, &format!("/v1/sandboxes/{name}"), None)
            .await
    }
}
