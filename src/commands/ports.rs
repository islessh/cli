use reqwest::Method;
use serde_json::Value;

use crate::api::Api;

/// A sandbox's open ports, under `ports`, or `exposed` from an older API.
pub fn open(sandbox: &Value) -> Vec<&Value> {
    let list = match &sandbox["ports"] {
        Value::Array(_) => &sandbox["ports"],
        _ => &sandbox["exposed"],
    };
    list.as_array().into_iter().flatten().collect()
}

pub fn address(entry: &Value) -> &str {
    let field = if entry["kind"] == "raw" {
        "address"
    } else {
        "url"
    };
    entry[field].as_str().unwrap_or_default()
}

pub async fn list(api: &Api, path: &str) -> anyhow::Result<()> {
    let sandbox = api.call(Method::GET, path, None).await?;
    println!("{:<5}  {:<5}  ADDRESS", "PORT", "KIND");
    for entry in open(&sandbox) {
        println!(
            "{:<5}  {:<5}  {}",
            entry["port"].to_string(),
            entry["kind"].as_str().unwrap_or_default(),
            address(entry)
        );
    }
    Ok(())
}
