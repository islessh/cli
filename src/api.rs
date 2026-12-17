use crate::credentials::{self, Place};
use anyhow::{Context, Result, ensure};
use reqwest::{Client, Method, StatusCode, Url};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{path::Path, time::Duration};

const PUBLIC: &str = "https://api.isles.sh";
pub struct Api {
    http: Client,
    base: String,
    key: Option<String>,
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
    Path::new("/usr/local/bin/isles-guest").exists()
}

fn origin(raw: &str) -> Result<String> {
    let url = Url::parse(raw)?;
    let local = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    ensure!(
        (url.scheme() == "https" || local && url.scheme() == "http")
            && url.host().is_some()
            && url.path() == "/"
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "ISLES_API_URL must be an HTTPS origin or a loopback URL"
    );
    Ok(url.origin().ascii_serialization())
}
pub fn api_url() -> Result<String> {
    origin(&std::env::var("ISLES_API_URL").unwrap_or_else(|_| PUBLIC.into()))
}
fn account() -> Result<String> {
    let url = api_url()?;
    Ok(if url == PUBLIC { "api-key".into() } else { url })
}
pub fn save_key(key: &str) -> Result<()> {
    match credentials::save(&account()?, key)? {
        Place::Keychain => eprintln!("saved to the system keychain"),
        Place::File(file) => eprintln!("saved to {}", file.display()),
    }
    Ok(())
}
pub fn logout() -> Result<()> {
    if credentials::remove(&account()?)? {
        eprintln!("removed the saved API key")
    } else {
        eprintln!("no saved API key")
    }
    Ok(())
}
pub fn client() -> reqwest::ClientBuilder {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(300))
}
impl Api {
    pub fn from_env() -> Result<Self> {
        if let Some(key) = std::env::var("ISLES_API_KEY")
            .ok()
            .filter(|key| !key.is_empty())
        {
            return Self::with_key(key);
        }
        let key =
            credentials::load(&account()?).context("run 'isles login' or set ISLES_API_KEY")?;
        Ok(Self {
            saved: true,
            ..Self::with_key(key)?
        })
    }
    pub fn with_key(key: String) -> Result<Self> {
        Ok(Self {
            http: client().build()?,
            base: api_url()?,
            key: Some(key),
            saved: false,
        })
    }
    pub fn for_this_sandbox() -> Result<Self> {
        Ok(Self {
            http: client().no_proxy().build()?,
            base: "http://172.16.0.1".into(),
            key: None,
            saved: false,
        })
    }
    pub async fn read<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<T> {
        serde_json::from_value(self.call(method, path, body).await?)
            .context("unexpected API response")
    }
    pub async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        Ok(self.ask(method, path, body).await??)
    }
    pub async fn ask(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Result<Value, Refused>> {
        let target = format!("{}{path}", self.base);
        let url = Url::parse(&target)?;
        ensure!(
            path.starts_with("/v1/") && !path.contains('#') && url.as_str() == target,
            "invalid API path"
        );
        let req = self.http.request(method, url);
        let mut req = match &self.key {
            Some(key) => req.bearer_auth(key),
            None => req.header("isles-sandbox", "self"),
        };
        if let Some(body) = body {
            req = req.json(&body)
        }
        let response = req
            .send()
            .await
            .with_context(|| format!("could not reach {}", self.base))?;
        let status = response.status();
        if status == StatusCode::NO_CONTENT {
            return Ok(Ok(Value::Null));
        }
        let request = response
            .headers()
            .get("x-request-id")
            .and_then(|h| h.to_str().ok())
            .map(str::to_owned);
        let value = response.json::<Value>().await;
        if status.is_success() {
            return Ok(Ok(value.context("invalid API response")?));
        }
        let problem = value.unwrap_or_default();
        let mut message = problem["error"]["message"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| status.to_string());
        if self.saved && status == StatusCode::UNAUTHORIZED {
            message.push_str(". Run 'isles login' again")
        }
        if let Some(id) = request {
            message.push_str(&format!(" (request {id})"))
        }
        Ok(Err(Refused { status, message }))
    }
    pub async fn sandbox(&self, name: &str) -> Result<Value> {
        self.call(Method::GET, &crate::commands::sandbox::path(name)?, None)
            .await
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn api_keys_require_tls_except_on_loopback() {
        for url in [
            "http://example.org",
            "https://x@y",
            "https://x/secret",
            "ftp://localhost",
        ] {
            assert!(origin(url).is_err())
        }
        assert_eq!(origin("http://[::1]:5888/").unwrap(), "http://[::1]:5888");
    }
}
