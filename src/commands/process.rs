//! Acting on a process started with `exec` without following it: list,
//! signal, send input.

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::bail;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

use crate::api::Api;
use crate::commands::exec;

const ID: u32 = 1;

/// Sends one request over an exec connection and waits for its answer.
async fn ask(api: &Api, name: &str, request: Value) -> anyhow::Result<Value> {
    let mut socket = exec::connect(api, name, false).await?;
    socket.send(Message::text(request.to_string())).await?;
    while let Some(message) = socket.next().await {
        let Message::Text(text) = message? else {
            continue;
        };
        let event: Value = serde_json::from_str(&text)?;
        match event["ev"].as_str() {
            Some("error") if event["code"] == "stdin_closed" => {
                bail!("{}", exec::takes_no_input(&request["process"]))
            }
            Some("error") => bail!(
                "{}",
                event["message"].as_str().unwrap_or("the request failed")
            ),
            Some("done" | "processes") if event["id"] == ID => {
                let _ = socket.close(None).await;
                return Ok(event);
            }
            _ => {}
        }
    }
    bail!("the sandbox closed the connection without a reply")
}

fn ago(started_at: i64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64);
    match (now - started_at).max(0) {
        secs if secs < 60 => format!("{secs}s ago"),
        secs if secs < 3600 => format!("{}m ago", secs / 60),
        secs if secs < 86400 => format!("{}h ago", secs / 3600),
        secs => format!("{}d ago", secs / 86400),
    }
}

fn state(process: &Value) -> String {
    let exit = &process["exit"];
    if exit.is_null() {
        return "running".into();
    }
    match exit["signal"].as_i64().unwrap_or(0) {
        0 => format!("exited {}", exit["code"]),
        signal => format!("killed {signal}"),
    }
}

pub async fn list(api: &Api, name: &str, all: bool) -> anyhow::Result<()> {
    let reply = ask(api, name, json!({ "op": "list", "id": ID })).await?;
    let processes: Vec<&Value> = reply["processes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|process| all || process["exit"].is_null())
        .collect();
    let column = |field: &str| {
        let longest = processes
            .iter()
            .map(|p| p[field].as_str().map_or(0, str::len));
        longest.max().unwrap_or(0).max(4)
    };
    let user = column("user");
    println!(
        "{:<5}  {:<7}  {:<user$}  {:<10}  {:<8}  COMMAND",
        "ID", "PID", "USER", "STATE", "STARTED"
    );
    for process in processes {
        let argv: Vec<&str> = process["argv"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        println!(
            "{:<5}  {:<7}  {:<user$}  {:<10}  {:<8}  {}",
            process["process"].to_string(),
            process["pid"].to_string(),
            process["user"].as_str().unwrap_or_default(),
            state(process),
            ago(process["started_at"].as_i64().unwrap_or_default()),
            argv.join(" ")
        );
    }
    Ok(())
}

/// A signal by name, with or without `SIG`, or by number.
fn signal_number(signal: &str) -> anyhow::Result<i32> {
    if let Ok(number) = signal.parse::<i32>() {
        return Ok(number);
    }
    let name = signal.to_ascii_uppercase();
    Ok(match name.strip_prefix("SIG").unwrap_or(&name) {
        "HUP" => 1,
        "INT" => 2,
        "QUIT" => 3,
        "KILL" => 9,
        "USR1" => 10,
        "USR2" => 12,
        "TERM" => 15,
        "CONT" => 18,
        "STOP" => 19,
        _ => bail!(
            "{signal} is not a signal: use a number or one of HUP, INT, QUIT, KILL, USR1, USR2, TERM, CONT, STOP"
        ),
    })
}

pub async fn kill(api: &Api, name: &str, process: u64, signal: &str) -> anyhow::Result<()> {
    let signal = signal_number(signal)?;
    let request = json!({ "op": "signal", "id": ID, "process": process, "signal": signal });
    ask(api, name, request).await?;
    Ok(())
}

pub async fn send(
    api: &Api,
    name: &str,
    process: u64,
    text: Option<String>,
    newline: bool,
    eof: bool,
) -> anyhow::Result<()> {
    let mut data = text.unwrap_or_default();
    if newline && !data.is_empty() {
        data.push('\n');
    }
    let request = json!({ "op": "stdin", "id": ID, "process": process, "data": data, "eof": eof });
    ask(api, name, request).await?;
    Ok(())
}
