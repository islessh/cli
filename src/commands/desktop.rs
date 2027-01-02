use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use clap::Subcommand;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::api::Api;
use crate::node::Node;

mod record;

#[derive(Subcommand)]
pub enum Command {
    /// Save the screen as a PNG
    ///
    /// Starts the desktop if it is not running.
    Screenshot {
        name: String,
        /// Where to write it, or `-` for stdout. Defaults to `<name>.png`.
        file: Option<PathBuf>,
    },
    /// Print a link to use the desktop in a browser
    ///
    /// Your mouse, keyboard and clipboard work on the page. The link expires after
    /// an hour. Until then, anyone who has it can control the sandbox.
    Open {
        name: String,
        /// Show streaming statistics on the page.
        #[arg(long)]
        debug: bool,
    },
    /// Click at a position
    ///
    /// X and Y are in pixels from the top left corner of the desktop.
    Click {
        name: String,
        x: u16,
        y: u16,
        /// `left`, `middle` or `right`.
        #[arg(long, default_value = "left")]
        button: String,
        /// Click twice.
        #[arg(long)]
        double: bool,
    },
    /// Type text into the focused window
    Type { name: String, text: String },
    /// Press a key or a combination
    ///
    /// Such as `enter` or `ctrl+shift+t`.
    Key { name: String, keys: String },
    /// Print the text on the sandbox's clipboard
    ///
    /// With TEXT, puts that on the clipboard instead.
    Clipboard { name: String, text: Option<String> },
    /// Scroll the mouse wheel
    ///
    /// NOTCHES is how far to scroll down. Negative numbers scroll up.
    Scroll { name: String, notches: i16 },
    /// Record a video of the desktop
    ///
    /// Saves AV1 video to FILE in the IVF format.
    Record {
        name: String,
        file: PathBuf,
        /// How many seconds to record.
        #[arg(long, default_value_t = 5)]
        seconds: u64,
    },
}

pub async fn run(api: &Api, command: Command) -> anyhow::Result<()> {
    match command {
        Command::Screenshot { name, file } => screenshot(api, &name, file).await,
        Command::Open { name, debug } => {
            let node = Node::from_sandbox(&api.sandbox(&name).await?)?;
            println!("{}#token={}{}", node.viewer_url(), node.token(), if debug { "&debug" } else { "" });
            Ok(())
        }
        Command::Click { name, x, y, button, double } => {
            input(api, &name, json!({ "type": "click", "x": x, "y": y, "button": button, "count": if double { 2 } else { 1 } })).await
        }
        Command::Type { name, text } => input(api, &name, json!({ "type": "text", "text": text })).await,
        Command::Key { name, keys } => input(api, &name, json!({ "type": "key", "key": keys })).await,
        Command::Clipboard { name, text: Some(text) } => input(api, &name, json!({ "type": "clipboard", "text": text })).await,
        Command::Clipboard { name, text: None } => {
            let node = Node::from_sandbox(&api.sandbox(&name).await?)?;
            let response = node.http()?.get(node.desktop_url("clipboard")).bearer_auth(node.token()).send().await?;
            if !response.status().is_success() {
                return Err(node_error(response).await);
            }
            // tokio's stdout buffers; main exits without flushing it.
            let mut out = tokio::io::stdout();
            out.write_all(response.text().await?.as_bytes()).await?;
            out.flush().await?;
            Ok(())
        }
        Command::Scroll { name, notches } => input(api, &name, json!({ "type": "scroll", "dy": notches })).await,
        Command::Record { name, file, seconds } => {
            let node = Node::from_sandbox(&api.sandbox(&name).await?)?;
            record::save(&node, &file, Duration::from_secs(seconds)).await
        }
    }
}

async fn node_error(response: reqwest::Response) -> anyhow::Error {
    let status = response.status();
    match response.text().await {
        Ok(message) if !message.trim().is_empty() => anyhow::anyhow!("{}", message.trim()),
        _ => anyhow::anyhow!("the node returned {status}"),
    }
}

async fn screenshot(api: &Api, name: &str, file: Option<PathBuf>) -> anyhow::Result<()> {
    let node = Node::from_sandbox(&api.sandbox(name).await?)?;
    let response = node
        .http()?
        .get(node.desktop_url("screenshot"))
        .bearer_auth(node.token())
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(node_error(response).await);
    }
    let png = response.bytes().await?;
    let file = file.unwrap_or_else(|| PathBuf::from(format!("{name}.png")));
    if file.as_os_str() == "-" {
        let mut out = tokio::io::stdout();
        out.write_all(&png).await?;
        out.flush().await?;
    } else {
        tokio::fs::write(&file, &png)
            .await
            .with_context(|| format!("could not write {}", file.display()))?;
        eprintln!("{} ({} bytes)", file.display(), png.len());
    }
    Ok(())
}

async fn input(api: &Api, name: &str, action: Value) -> anyhow::Result<()> {
    let node = Node::from_sandbox(&api.sandbox(name).await?)?;
    let response = node
        .http()?
        .post(node.desktop_url("input"))
        .bearer_auth(node.token())
        .json(&json!({ "actions": [action] }))
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(node_error(response).await);
    }
    Ok(())
}
