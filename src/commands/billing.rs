use anyhow::Context as _;
use reqwest::Method;
use serde_json::{Value, json};

use crate::api::Api;

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("-")
}

/// Dollars as micro-dollars, or `off` as null.
fn micros(dollars: &str) -> anyhow::Result<Value> {
    if dollars == "off" {
        return Ok(Value::Null);
    }
    let dollars: f64 = dollars
        .trim_start_matches('$')
        .parse()
        .with_context(|| format!("expected a number of dollars or off, got {dollars}"))?;
    Ok(json!((dollars * 1e6).round() as i64))
}

pub async fn cap(api: &Api, dollars: &str, sandbox: Option<&str>) -> anyhow::Result<()> {
    let body = json!({ "spend_cap_micros": micros(dollars)? });
    let path = match sandbox {
        Some(name) => format!("/v1/sandboxes/{name}"),
        None => "/v1/billing".into(),
    };
    api.call(Method::PATCH, &path, Some(body)).await?;
    Ok(())
}

pub async fn auto_top_up(api: &Api, setting: &str) -> anyhow::Result<()> {
    let setting = match setting.split_once(':') {
        Some((below, add)) => {
            json!({ "below_micros": micros(below)?, "amount_micros": micros(add)? })
        }
        None if setting == "off" => Value::Null,
        None => anyhow::bail!("--auto-top-up takes BELOW:ADD in dollars, such as 5:20, or off"),
    };
    api.call(
        Method::PATCH,
        "/v1/billing",
        Some(json!({ "auto_top_up": setting })),
    )
    .await?;
    Ok(())
}

pub async fn show(api: &Api) -> anyhow::Result<()> {
    let billing = api.call(Method::GET, "/v1/billing", None).await?;
    let row = |name: &str, value: String| println!("{name:<16}  {value}");
    if !billing["billed"].as_bool().unwrap_or_default() {
        println!("this org is not billed: nothing is charged and nothing below limits it");
    } else if !billing["enforced"].as_bool().unwrap_or_default() {
        println!("usage is charged, and nothing is refused or stopped for it yet");
    }
    row("balance", format!("${}", text(&billing["balance"])));
    row(
        "paid in",
        format!(
            "${:.2}",
            billing["paid_in_micros"].as_f64().unwrap_or_default() / 1e6
        ),
    );
    row(
        "card on file",
        if billing["card_on_file"].as_bool().unwrap_or_default() {
            "yes".into()
        } else {
            "no".into()
        },
    );
    row("tier", text(&billing["tier"]["name"]).to_string());
    let units = &billing["limits"]["units"];
    row(
        "units at once",
        match units["limit"].as_i64() {
            Some(limit) => format!("{} of {limit}", units["count"]),
            None => format!("{}, no limit", units["count"]),
        },
    );
    if !billing["runs_out_at"].is_null() {
        row(
            "runs out",
            format!("{} at what is running now", text(&billing["runs_out_at"])),
        );
    }
    let dollars = |micros: &Value| format!("${:.2}", micros.as_f64().unwrap_or_default() / 1e6);
    let spend = &billing["spend"];
    row(
        "spent this month",
        if spend["cap_micros"].is_null() {
            format!("${}, no cap", text(&spend["spent"]))
        } else {
            format!(
                "${} of a cap of {}",
                text(&spend["spent"]),
                dollars(&spend["cap_micros"])
            )
        },
    );
    for sandbox in spend["sandboxes"].as_array().into_iter().flatten() {
        row(
            "",
            format!(
                "{}: {} of a cap of {}",
                text(&sandbox["name"]),
                dollars(&sandbox["spent_micros"]),
                dollars(&sandbox["cap_micros"])
            ),
        );
    }
    let top_up = &billing["auto_top_up"];
    if top_up["enabled"].as_bool().unwrap_or_default() {
        row(
            "auto top-up",
            format!(
                "{} when the balance falls below {}",
                dollars(&top_up["amount_micros"]),
                dollars(&top_up["below_micros"])
            ),
        );
    }
    if !billing["depleted_at"].is_null() {
        row(
            "out of money",
            format!("since {}", text(&billing["depleted_at"])),
        );
    }
    if !billing["stop_at"].is_null() {
        row(
            "sandboxes stop",
            format!("{} unless funds are added", text(&billing["stop_at"])),
        );
    }
    if !billing["delete_at"].is_null() {
        row(
            "deleted at",
            format!(
                "{}: snapshots and stopped sandboxes, unless funds are added",
                text(&billing["delete_at"])
            ),
        );
    }
    row("charged up to", text(&billing["metered_to"]).to_string());
    println!();
    let prices = &billing["prices"];
    let free = prices["snapshot_free_bytes"].as_f64().unwrap_or_default() / f64::from(1u32 << 30);
    row(
        "unit-hour",
        format!(
            "${}  (a unit is 2 vCPUs and 4 GiB)",
            text(&prices["unit_hour"])
        ),
    );
    row(
        "snapshots",
        format!(
            "${} a GiB a month, the first {free:.0} GiB free",
            text(&prices["snapshot_gib_month"])
        ),
    );
    Ok(())
}

pub async fn ledger(api: &Api, limit: u32) -> anyhow::Result<()> {
    let ledger = api
        .call(
            Method::GET,
            &format!("/v1/billing/ledger?limit={}", limit.clamp(1, 500)),
            None,
        )
        .await?;
    println!("{:<20}  {:<10}  {:>14}  FOR", "AT", "KIND", "AMOUNT");
    for entry in ledger["entries"].as_array().into_iter().flatten() {
        let detail = &entry["detail"];
        // Usage entries carry the metered period; the others a free-text note.
        let description = match (
            detail["unit_seconds"].as_f64(),
            detail["from"].as_str(),
            detail["to"].as_str(),
        ) {
            (Some(unit_seconds), Some(from), Some(to)) => {
                let gib_hours = detail["billable_byte_seconds"].as_f64().unwrap_or_default()
                    / f64::from(1u32 << 30)
                    / 3600.0;
                format!(
                    "{:.2} unit-hours, {gib_hours:.2} GiB-hours of snapshots past the free ones, {} to {}",
                    unit_seconds / 3600.0,
                    &from[..from.len().min(16)],
                    &to[..to.len().min(16)]
                )
            }
            _ => [&detail["note"], &detail["reference"], &detail["reason"]]
                .iter()
                .filter_map(|part| part.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        };
        let at = text(&entry["at"]);
        println!(
            "{:<20}  {:<10}  {:>14}  {description}",
            &at[..at.len().min(19)],
            text(&entry["kind"]),
            text(&entry["amount"])
        );
    }
    Ok(())
}
