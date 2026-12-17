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
    let body = json!({ "from_snapshot": from, "idle_timeout": idle, "size": size, "environment": environment });
    let sandbox = match &name {
        Some(name) => {
            api.call(Method::PUT, &format!("/v1/sandboxes/{name}"), Some(body))
                .await?
        }
        None => api.call(Method::POST, "/v1/sandboxes", Some(body)).await?,
    };
    started(api, &sandbox).await?;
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
            if sandbox["archived"] == true {
                "archived"
            } else {
                text(sandbox, "state")
            },
            match sandbox["delete_at"].as_str() {
                Some(at) => format!("{}  deleted on {}", text(sandbox, "host"), &at[..10]),
                None => text(sandbox, "host").to_string(),
            }
        );
    }
    Ok(())
}

pub async fn remove(api: &Api, names: Vec<String>) -> anyhow::Result<()> {
    for name in names {
        api.call(Method::DELETE, &format!("/v1/sandboxes/{name}"), None)
            .await
            .with_context(|| format!("could not remove {name}"))?;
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

pub async fn sleep_named(api: &Api, name: &str) -> anyhow::Result<()> {
    let sandbox = api.sandbox(name).await?;
    match text(&sandbox, "state") {
        "asleep" => Ok(()),
        "running" => crate::node::Node::from_sandbox(&sandbox)?.sleep().await,
        state => bail!("sandbox {name} is {state}: only a running sandbox can sleep"),
    }
}

pub async fn signed_in(api: &Api) -> anyhow::Result<()> {
    let me = api.call(Method::GET, "/v1/whoami", None).await?;
    println!(
        "organization  {} ({})",
        text(&me, "org"),
        text(&me, "org_name")
    );
    if me["key"].is_object() {
        let key = &me["key"];
        println!(
            "api key       {} ({})",
            text(key, "name"),
            text(key, "prefix")
        );
    }
    Ok(())
}

pub async fn whoami(api: &Api) -> anyhow::Result<()> {
    let sandbox = api.call(Method::GET, "/v1/self", None).await?;
    println!("name          {}", text(&sandbox, "name"));
    println!("organization  {}", text(&sandbox, "org"));
    println!("host          {}", text(&sandbox, "host"));
    println!("state         {}", text(&sandbox, "state"));
    println!(
        "size          {} ({} vCPUs, {} GiB)",
        sandbox["size"],
        sandbox["vcpus"],
        sandbox["memory_mib"].as_u64().unwrap_or_default() / 1024
    );
    println!(
        "idle timeout  {}",
        idle_timeout(sandbox["idle_timeout"].as_u64().unwrap_or_default())
    );
    let egress = &sandbox["egress"];
    let allowed: Vec<&str> = ["domains", "cidrs"]
        .iter()
        .flat_map(|field| egress[*field].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .collect();
    let egress = format!("{} {}", text(egress, "mode"), allowed.join(", "));
    println!("egress        {}", egress.trim_end());
    let outdated = if sandbox["environment_outdated"] == true {
        " (changed: restart to apply)"
    } else {
        ""
    };
    println!("environment   {}{outdated}", text(&sandbox, "environment"));
    for entry in sandbox["ports"].as_array().into_iter().flatten() {
        let kind = text(entry, "kind");
        println!(
            "port          {} {kind} {}",
            entry["port"],
            text(entry, if kind == "raw" { "address" } else { "url" })
        );
    }
    Ok(())
}

fn idle_timeout(seconds: u64) -> String {
    match seconds {
        0 => "never".into(),
        s if s % 3600 == 0 => format!("{}h", s / 3600),
        s if s % 60 == 0 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

pub async fn start(api: &Api, name: &str) -> anyhow::Result<()> {
    let sandbox = api
        .call(Method::POST, &format!("/v1/sandboxes/{name}/start"), None)
        .await?;
    started(api, &sandbox).await
}

/// Wait for an archived sandbox that takes longer to start than one request may.
async fn started(api: &Api, sandbox: &Value) -> anyhow::Result<()> {
    let name = text(sandbox, "name");
    let mut state = text(sandbox, "state").to_string();
    if state != "starting" {
        return Ok(());
    }
    while state == "starting" {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let now = api
            .call(Method::GET, &format!("/v1/sandboxes/{name}"), None)
            .await?;
        state = text(&now, "state").to_string();
    }
    if state == "stopped" {
        bail!("sandbox {name} did not start: try again");
    }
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

/// A port's address: `web.isles.run` has port 3000 at `web--3000.isles.run`.
fn port_url(sandbox: &Value, port: u16) -> String {
    let host = text(sandbox, "host");
    match host.split_once('.') {
        Some((label, domain)) => format!("https://{label}--{port}.{domain}/"),
        None => format!("https://{host}--{port}/"),
    }
}

pub async fn url(api: &Api, path: &str, port: Option<u16>) -> anyhow::Result<()> {
    let sandbox = api.call(Method::GET, path, None).await?;
    let Some(port) = port else {
        println!("{}", text(&sandbox, "host"));
        return Ok(());
    };
    let open = super::ports::open(&sandbox);
    let entry = open
        .iter()
        .find(|entry| entry["port"].as_u64() == Some(port.into()));
    let note = match entry {
        Some(entry) if entry["kind"] == "https" => {
            println!("{}", port_url(&sandbox, port));
            return Ok(());
        }
        Some(entry) => format!(
            "port {port} is open as raw TCP and UDP at {}: this HTTPS address carries the sandbox's token",
            super::ports::address(entry)
        ),
        None => format!("port {port} is not open: this address carries the sandbox's token"),
    };
    // A private port's URL carries the sandbox's token, so it opens in a browser as is.
    match sandbox["url_token"].as_str() {
        Some(token) => {
            eprintln!("{note}");
            println!("{}?isles_token={token}", port_url(&sandbox, port))
        }
        None => {
            bail!("port {port} is not open and this API key lacks the sandboxes:use permission")
        }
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
    let path = format!("{path}/ports/{port}");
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
    let entry = sandbox["ports"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry["port"].as_u64() == Some(port.into()));
    if let Some(entry) = entry {
        println!("{}", text(entry, if raw { "address" } else { "url" }));
    }
    Ok(())
}
