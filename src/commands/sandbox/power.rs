use super::{Api, Machine, Method, Result, Value, ensure, json, path};
use anyhow::bail;
use tokio::time::{Duration, sleep as pause, timeout};

pub async fn new(
    api: &Api,
    name: Option<String>,
    from: Option<String>,
    idle: Option<u32>,
    size: Option<u32>,
    environment: Option<String>,
    ensure_existing: bool,
) -> Result<()> {
    let body =
        json!({"from_snapshot":from,"idle_timeout":idle,"size":size,"environment":environment});
    let target = name
        .as_deref()
        .map(path)
        .transpose()?
        .unwrap_or_else(|| "/v1/sandboxes".into());
    let verb = if ensure_existing {
        Method::PUT
    } else {
        Method::POST
    };
    let vm: Machine = api.read(verb, &target, Some(body)).await?;
    let name = vm.name.clone();
    if !ensure_existing || vm.operation.is_some() {
        wait(api, vm).await?;
    }
    println!("{name}");
    Ok(())
}
pub async fn idle(api: &Api, name: &str, seconds: u32) -> Result<()> {
    api.call(
        Method::PATCH,
        &path(name)?,
        Some(json!({"idle_timeout":seconds})),
    )
    .await?;
    Ok(())
}
pub async fn resize(api: &Api, name: &str, size: u32, restart: bool) -> Result<()> {
    let vm: Machine = api
        .read(
            Method::PATCH,
            &path(name)?,
            Some(json!({ "size": size, "restart": restart })),
        )
        .await?;
    ensure!(
        vm.size == size,
        "Isles did not confirm the requested size. Check 'isles ls'"
    );
    if vm.operation.is_some() {
        return wait(api, vm).await;
    }
    vm.status()
}

pub async fn start(api: &Api, name: &str) -> Result<()> {
    let vm = api
        .read(Method::POST, &format!("{}/start", path(name)?), None)
        .await?;
    wait(api, vm).await
}
async fn wait(api: &Api, mut vm: Machine) -> Result<()> {
    let id = vm.id.clone();
    let target = path(&vm.name)?;
    timeout(Duration::from_secs(300), async {
        while matches!(
            vm.operation.as_deref(),
            Some("start" | "restore" | "create" | "archive" | "recover")
        ) {
            pause(Duration::from_secs(1)).await;
            vm = api.read(Method::GET, &target, None).await?;
            ensure!(vm.id == id, "sandbox was replaced while waiting");
        }
        vm.status()?;
        ensure!(vm.state == "running", "{} is {}", vm.name, vm.state);
        Ok(())
    })
    .await
    .map_err(|_| anyhow::anyhow!("still waiting for startup, check with 'isles ls'"))?
}
pub async fn stop(api: &Api, path: &str) -> Result<()> {
    api.call(Method::POST, &format!("{path}/stop"), None)
        .await?;
    Ok(())
}
pub async fn sleep(api: &Api) -> Result<()> {
    api.call(Method::POST, "/v1/self/sleep", None).await?;
    Ok(())
}
pub async fn sleep_named(api: &Api, name: &str) -> Result<()> {
    let s = api.sandbox(name).await?;
    if active(&s, false)? {
        crate::node::Node::from_sandbox(&s)?.sleep().await?
    }
    Ok(())
}
pub fn active(sandbox: &Value, no_wake: bool) -> Result<bool> {
    let vm: Machine = serde_json::from_value(sandbox.clone())?;
    vm.status()?;
    let name = &vm.name;
    match vm.state.as_str() {
        "running" => Ok(true),
        "sleeping" if !no_wake => Ok(false),
        "sleeping" => bail!("{name} is sleeping. Omit --no-wake to wake it"),
        "stopped" => bail!("{name} is stopped. Run 'isles start {name}'"),
        _ => bail!("unexpected sandbox state"),
    }
}
