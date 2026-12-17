use crate::api::Api;
use anyhow::{Context, Result, ensure};
use reqwest::Method;
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Target {
    Https { url: String },
    Raw { address: String },
}
#[derive(Deserialize)]
pub(super) struct Port {
    port: u16,
    #[serde(flatten)]
    target: Target,
}
impl Port {
    fn address(&self) -> &str {
        match &self.target {
            Target::Https { url } => url,
            Target::Raw { address } => address,
        }
    }
}
#[derive(Deserialize)]
pub(super) struct Endpoints {
    pub host: String,
    pub ports: Vec<Port>,
    url_token: Option<String>,
}
impl Endpoints {
    fn find(&self, port: u16) -> Option<&Port> {
        self.ports.iter().find(|p| p.port == port)
    }
}
pub(super) fn show(vm: Endpoints) {
    println!("{:<5}  {:<5}  ADDRESS", "PORT", "KIND");
    for p in vm.ports {
        let kind = match p.target {
            Target::Raw { .. } => "raw",
            Target::Https { .. } => "https",
        };
        println!("{:<5}  {kind:<5}  {}", p.port, p.address())
    }
}
pub async fn list(api: &Api, path: &str) -> Result<()> {
    show(api.read(Method::GET, path, None).await?);
    Ok(())
}
pub async fn url(api: &Api, path: &str, port: Option<u16>) -> Result<()> {
    let vm: Endpoints = api.read(Method::GET, path, None).await?;
    let Some(port) = port else {
        println!("{}", vm.host);
        return Ok(());
    };
    ensure!(port > 0, "invalid port");
    if let Some(p) = vm.find(port) {
        match &p.target {
            Target::Https { url } => {
                println!("{url}");
                return Ok(());
            }
            Target::Raw { address } => eprintln!("TCP and UDP are public at {address}"),
        }
    }
    let token = vm.url_token.context("private URLs require sandboxes:use")?;
    let (label, domain) = vm.host.split_once('.').context("invalid sandbox address")?;
    let mut url = reqwest::Url::parse(&format!("https://{label}--{port}.{domain}/"))?;
    url.query_pairs_mut().append_pair("isles_token", &token);
    eprintln!("This private URL contains a sandbox token. Keep it secret.");
    println!("{url}");
    Ok(())
}
pub async fn expose(api: &Api, path: &str, port: u16, raw: bool, close: bool) -> Result<()> {
    ensure!(port > 0, "invalid port");
    let dest = format!("{path}/ports/{port}");
    if close {
        api.call(Method::DELETE, &dest, None).await?;
        return Ok(());
    }
    let kind = if raw { "raw" } else { "https" };
    let vm: Endpoints = api
        .read(Method::PUT, &dest, Some(json!({"kind":kind})))
        .await?;
    println!(
        "{}",
        vm.find(port)
            .context("port missing from response")?
            .address()
    );
    Ok(())
}
