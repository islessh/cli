use anyhow::{Context, bail};
use reqwest::Method;
use serde_json::{Value, json};

use crate::api::Api;

fn text<'a>(value: &'a Value, field: &str) -> &'a str {
    value[field].as_str().unwrap_or_default()
}

pub async fn new(
    api: &Api,
    name: Option<String>,
    from: Option<String>,
    idle: Option<u32>,
    size: Option<u32>,
    environment: Option<String>,
) -> anyhow::Result<()> {
    let mut body = json!({ "from_snapshot": from, "idle_timeout": idle, "size": size });
    // Sent only when set: not every API version accepts the field.
    if let Some(environment) = environment {
        body["environment"] = json!(environment);
    }
    let sandbox = match &name {
        Some(name) => {
            api.call(Method::PUT, &format!("/v1/sandboxes/{name}"), Some(body))
                .await?
        }
        None => api.call(Method::POST, "/v1/sandboxes", Some(body)).await?,
    };
    println!("{}", text(&sandbox, "name"));
    Ok(())
}

pub async fn idle(api: &Api, name: &str, seconds: u32) -> anyhow::Result<()> {
    api.call(
        Method::PATCH,
        &format!("/v1/sandboxes/{name}"),
        Some(json!({ "idle_timeout": seconds })),
    )
    .await?;
    Ok(())
}

pub async fn list(api: &Api) -> anyhow::Result<()> {
    let reply = api.call(Method::GET, "/v1/sandboxes", None).await?;
    let sandboxes = reply["sandboxes"].as_array().cloned().unwrap_or_default();
    let width = sandboxes
        .iter()
        .map(|sandbox| text(sandbox, "name").len())
        .max()
        .unwrap_or(0)
        .max(4);
    println!("{:<width$}  {:<8}  HOST", "NAME", "STATE");
    for sandbox in &sandboxes {
        println!(
            "{:<width$}  {:<8}  {}",
            text(sandbox, "name"),
            text(sandbox, "state"),
            text(sandbox, "host")
        );
    }
    Ok(())
}

pub async fn remove(api: &Api, names: Vec<String>) -> anyhow::Result<()> {
    for name in names {
        api.call(Method::DELETE, &format!("/v1/sandboxes/{name}"), None)
            .await
            .with_context(|| format!("removing {name}"))?;
    }
    Ok(())
}

// In `stop`, `url` and `expose`, `path` is `/v1/sandboxes/<name>`, or
// `/v1/self` when asking the sandbox's own node.

pub async fn stop(api: &Api, path: &str) -> anyhow::Result<()> {
    api.call(Method::POST, &format!("{path}/stop"), None)
        .await?;
    Ok(())
}

pub async fn sleep(api: &Api) -> anyhow::Result<()> {
    api.call(Method::POST, "/v1/self/sleep", None).await?;
    Ok(())
}

pub async fn whoami(api: &Api) -> anyhow::Result<()> {
    let sandbox = api.call(Method::GET, "/v1/self", None).await?;
    println!("name   {}", text(&sandbox, "name"));
    println!("org    {}", text(&sandbox, "org"));
    println!("host   {}", text(&sandbox, "host"));
    println!("state  {}", text(&sandbox, "state"));
    for entry in sandbox["exposed"].as_array().into_iter().flatten() {
        let kind = text(entry, "kind");
        println!(
            "exposed {} {kind} {}",
            entry["port"],
            text(entry, if kind == "raw" { "address" } else { "url" })
        );
    }
    Ok(())
}

pub async fn start(api: &Api, name: &str) -> anyhow::Result<()> {
    api.call(Method::POST, &format!("/v1/sandboxes/{name}/start"), None)
        .await?;
    Ok(())
}

pub async fn fork(api: &Api, name: &str, names: Vec<String>, count: usize) -> anyhow::Result<()> {
    let body = json!({ "names": names, "count": count });
    let reply = api
        .call(
            Method::POST,
            &format!("/v1/sandboxes/{name}/fork"),
            Some(body),
        )
        .await?;
    for sandbox in reply["sandboxes"].as_array().into_iter().flatten() {
        println!("{}", text(sandbox, "name"));
    }
    Ok(())
}

pub async fn egress(
    api: &Api,
    name: &str,
    mode: String,
    cidrs: Vec<String>,
    domains: Vec<String>,
) -> anyhow::Result<()> {
    let body = json!({ "mode": mode, "cidrs": cidrs, "domains": domains });
    api.call(
        Method::PUT,
        &format!("/v1/sandboxes/{name}/egress"),
        Some(body),
    )
    .await?;
    Ok(())
}

/// A port's address: the port goes into the first label of the sandbox's hostname.
fn port_url(sandbox: &Value, port: u16) -> String {
    let host = text(sandbox, "host");
    match host.split_once('.') {
        Some((label, domain)) => format!("https://{label}-{port}.{domain}/"),
        None => format!("https://{host}-{port}/"),
    }
}

pub async fn url(api: &Api, path: &str, port: Option<u16>) -> anyhow::Result<()> {
    let sandbox = api.call(Method::GET, path, None).await?;
    let Some(port) = port else {
        println!("{}", text(&sandbox, "host"));
        return Ok(());
    };
    let is_public =
        |entry: &Value| entry["port"].as_u64() == Some(port.into()) && entry["kind"] == "https";
    let public = sandbox["exposed"]
        .as_array()
        .into_iter()
        .flatten()
        .any(is_public);
    if public {
        println!("{}", port_url(&sandbox, port));
        return Ok(());
    }
    // A private port's URL carries the sandbox's token, so it opens in a browser as is.
    match sandbox["url_token"].as_str() {
        Some(token) => println!("{}?isles_token={token}", port_url(&sandbox, port)),
        None => bail!(
            "port {port} is not exposed, and this key cannot open the sandbox's private ports: it needs the sandboxes:use permission"
        ),
    }
    Ok(())
}

pub async fn expose(
    api: &Api,
    path: &str,
    port: u16,
    raw: bool,
    close: bool,
) -> anyhow::Result<()> {
    let path = format!("{path}/exposed/{port}");
    if close {
        api.call(Method::DELETE, &path, None).await?;
        return Ok(());
    }
    let sandbox = api
        .call(
            Method::PUT,
            &path,
            Some(json!({ "kind": if raw { "raw" } else { "https" } })),
        )
        .await?;
    let entry = sandbox["exposed"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry["port"].as_u64() == Some(port.into()));
    if let Some(entry) = entry {
        println!("{}", text(entry, if raw { "address" } else { "url" }));
    }
    Ok(())
}
