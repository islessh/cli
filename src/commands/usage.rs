use reqwest::Method;
use serde_json::Value;

use crate::api::Api;

const GIB: f64 = (1u64 << 30) as f64;

pub async fn show(api: &Api) -> anyhow::Result<()> {
    let usage = api.call(Method::GET, "/v1/usage", None).await?;
    let number = |of: &str, name: &str| usage[of][name].as_u64().unwrap_or_default();
    // A key limited to some sandboxes or environments is not told the limits.
    let limit = |of: &str| {
        usage[of]["limit"]
            .as_u64()
            .map_or("-".into(), |limit| limit.to_string())
    };
    let gib = |bytes: u64| format!("{:.1} GiB", bytes as f64 / GIB);
    println!("{:<16}  {:>10}  {:>10}", "", "USED", "LIMIT");
    println!(
        "{:<16}  {:>10}  {:>10}",
        "sandboxes",
        number("sandboxes", "count"),
        limit("sandboxes")
    );
    // Present only for orgs on a tier with a unit limit.
    if let Some(limit) = usage["sandboxes"]["units_limit"].as_u64() {
        println!(
            "{:<16}  {:>10}  {:>10}",
            "units at once",
            number("sandboxes", "units"),
            limit
        );
    }
    println!(
        "{:<16}  {:>10}  {:>10}",
        "snapshots",
        number("snapshots", "count"),
        limit("snapshots")
    );
    println!(
        "{:<16}  {:>10}  {:>10}",
        "snapshot storage",
        gib(number("snapshots", "stored_bytes")),
        usage["snapshots"]["stored_bytes_limit"]
            .as_u64()
            .map_or("-".into(), gib)
    );
    Ok(())
}

/// Running time per day and per sandbox, in unit-hours: hours run times size.
pub async fn by_day(api: &Api, days: u32) -> anyhow::Result<()> {
    let usage = api
        .call(
            Method::GET,
            &format!("/v1/usage/days?top=0&days={}", days.clamp(1, 366)),
            None,
        )
        .await?;
    let hours = |seconds: &Value| seconds.as_f64().unwrap_or_default() / 3600.0;
    // Priced at today's rates; `isles billing --ledger` has what was charged.
    let cost = |micros: &Value| {
        let dollars = micros.as_f64().unwrap_or_default() / 1e6;
        if dollars > 0.0 && dollars < 0.01 {
            format!("${dollars:.6}")
        } else {
            format!("${dollars:.2}")
        }
    };
    println!(
        "{:<12}  {:>10}  {:>15}  {:>9}",
        "DAY", "UNIT-HOURS", "AVG HOURLY PEAK", "COST"
    );
    for day in usage["days"].as_array().into_iter().flatten() {
        let stored = day["snapshot_bytes"].as_f64().unwrap_or_default() / GIB;
        println!(
            "{:<12}  {:>10.1}  {:>11.1} GiB  {:>9}",
            day["date"].as_str().unwrap_or_default(),
            hours(&day["unit_seconds"]),
            stored,
            cost(&day["cost_micros"])
        );
    }
    println!(
        "{:<12}  {:>10.1}  {:>15}  {:>9}",
        "total",
        hours(&usage["compute"]["unit_seconds"]),
        "",
        cost(&usage["cost_micros"])
    );
    println!();
    println!(
        "{:<24}  {:>4}  {:>8}  {:>10}",
        "SANDBOX", "SIZE", "HOURS", "UNIT-HOURS"
    );
    for sandbox in usage["sandboxes"].as_array().into_iter().flatten() {
        let name = sandbox["name"].as_str().unwrap_or_default();
        let name = if sandbox["removed"].as_bool().unwrap_or_default() {
            format!("{name} (removed)")
        } else {
            name.to_string()
        };
        println!(
            "{:<24}  {:>4}  {:>8.1}  {:>10.1}",
            name,
            sandbox["size"],
            hours(&sandbox["seconds"]),
            hours(&sandbox["unit_seconds"])
        );
    }
    Ok(())
}
