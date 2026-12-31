use super::{Api, Method, Page, Result, ensure, path};
use crate::commands::ports::{Endpoints, show};
use serde::Deserialize;

pub async fn list(api: &Api) -> Result<()> {
    let mut uri = String::from("/v1/sandboxes?limit=200");
    let mut items = Vec::new();
    let mut seen = std::collections::HashSet::new();
    loop {
        let page: Page = api.read(Method::GET, &uri, None).await?;
        items.extend(page.sandboxes);
        let Some(cursor) = page.next else { break };
        path(&cursor)?;
        ensure!(seen.insert(cursor.clone()), "repeated cursor");
        uri = format!("/v1/sandboxes?limit=200&after={cursor}");
    }
    let width = items
        .iter()
        .map(|vm| vm.name.len())
        .max()
        .unwrap_or(0)
        .max(4);
    println!(
        "{:<width$}  {:<8}  {:<4}  {:<11}  {:<10}  HOST",
        "NAME", "STATE", "SIZE", "HEALTH", "OPERATION"
    );
    for vm in items {
        let mut host = vm.host;
        if vm.archived {
            host.push_str("  [archived]")
        }
        if let Some(reason) = vm.stopped_for {
            host.push_str(&format!("  [stopped for {reason}]"))
        }
        if let Some(hold) = vm.abuse_hold {
            host.push_str(&format!("  [network {}]", hold.status()))
        }
        if let Some(at) = vm.delete_at {
            host.push_str(&format!("  [expires {at}]"))
        }
        println!(
            "{:<width$}  {:<8}  {:<4}  {:<11}  {:<10}  {host}",
            vm.name,
            vm.state,
            vm.size,
            vm.health,
            vm.operation.as_deref().unwrap_or("-")
        );
    }
    Ok(())
}
pub async fn signed_in(api: &Api) -> Result<()> {
    #[derive(Deserialize)]
    struct Key {
        name: String,
        prefix: String,
    }
    #[derive(Deserialize)]
    struct Identity {
        org: String,
        org_name: String,
        key: Option<Key>,
    }
    let me: Identity = api.read(Method::GET, "/v1/whoami", None).await?;
    println!("organization  {} ({})", me.org, me.org_name);
    if let Some(key) = me.key {
        println!("api key       {} ({})", key.name, key.prefix)
    }
    Ok(())
}

#[derive(Deserialize)]
struct Egress {
    mode: String,
    #[serde(default)]
    domains: Vec<String>,
    #[serde(default)]
    cidrs: Vec<String>,
}
#[derive(Deserialize)]
struct Guest {
    name: String,
    org: String,
    state: String,
    size: u32,
    vcpus: u32,
    memory_mib: u32,
    idle_timeout: u32,
    egress: Egress,
    abuse_hold: Option<super::AbuseHold>,
    environment: String,
    environment_outdated: bool,
    #[serde(flatten)]
    endpoints: Endpoints,
}
pub async fn whoami(api: &Api) -> Result<()> {
    let vm: Guest = api.read(Method::GET, "/v1/self", None).await?;
    println!(
        "name          {}\norganization  {}\nhost          {}\nstate         {}",
        vm.name, vm.org, vm.endpoints.host, vm.state
    );
    println!(
        "size          {} ({} vCPU{}, {} GiB)",
        vm.size,
        vm.vcpus,
        if vm.vcpus == 1 { "" } else { "s" },
        vm.memory_mib / 1024
    );
    let idle = match vm.idle_timeout {
        0 => "never".into(),
        n => format!("{n}s"),
    };
    println!("idle timeout  {idle}");
    let rules = [vm.egress.domains, vm.egress.cidrs].concat().join(", ");
    if let Some(hold) = vm.abuse_hold {
        println!("networking    {}", hold.status());
    }
    println!("egress        {} {rules}", vm.egress.mode);
    let next = if vm.environment_outdated {
        " (restart to apply)"
    } else {
        ""
    };
    println!("environment   {}{next}", vm.environment);
    if !vm.endpoints.ports.is_empty() {
        show(vm.endpoints);
    }
    Ok(())
}
