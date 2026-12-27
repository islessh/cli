use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use clap::Subcommand;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::api::Api;
use crate::node::Node;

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
        Command::Record { name, file, seconds } => record(api, &name, &file, Duration::from_secs(seconds)).await,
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

// Desktop stream messages: a type byte, a little-endian u32 length, then the body.
const CONFIG: u8 = 1;
const FRAME: u8 = 2;
const ACK: u8 = 16;
const HEADER: usize = 5;

async fn read_message(
    from: &mut wtransport::RecvStream,
    limit: usize,
) -> anyhow::Result<Option<(u8, Vec<u8>)>> {
    let mut head = [0u8; HEADER];
    if from.read_exact(&mut head).await.is_err() {
        return Ok(None);
    }
    let length = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if length > limit {
        bail!("a {length}-byte stream message exceeds the {limit}-byte limit");
    }
    let mut body = vec![0; length];
    from.read_exact(&mut body)
        .await
        .context("the stream ended in the middle of a message")?;
    Ok(Some((head[0], body)))
}

async fn record(api: &Api, name: &str, file: &PathBuf, length: Duration) -> anyhow::Result<()> {
    let node = Node::from_sandbox(&api.sandbox(name).await?)?;
    let started = Instant::now();
    let (session, mut send, mut recv) = node.desktop_stream().await?;

    let (width, height) = loop {
        match tokio::time::timeout(Duration::from_secs(30), read_message(&mut recv, 1 << 20)).await
        {
            Ok(Ok(Some((CONFIG, body)))) if body.len() == 8 => {
                break (
                    u16::from_le_bytes([body[0], body[1]]),
                    u16::from_le_bytes([body[2], body[3]]),
                );
            }
            Ok(Ok(Some(_))) => {}
            Ok(Ok(None)) => bail!(
                "the stream closed before it started: {}",
                session.closed().await
            ),
            Ok(Err(e)) => return Err(e),
            Err(_) => bail!("the desktop did not start streaming in time"),
        }
    };
    let connected = started.elapsed();

    // sequence -> (timestamp in microseconds, keyframe, data). Each frame arrives
    // on its own stream, so not necessarily in order.
    let mut frames = std::collections::BTreeMap::new();
    let mut first = None;
    let (mut last, mut longest) = (None::<Instant>, Duration::ZERO);
    let deadline = tokio::time::sleep(length);
    tokio::pin!(deadline);
    loop {
        let mut stream = tokio::select! {
            _ = &mut deadline => break,
            stream = session.accept_uni() => stream.context("the stream ended")?,
        };
        let Some((FRAME, body)) = read_message(&mut stream, 32 << 20).await? else {
            continue;
        };
        if body.len() < 13 {
            continue;
        }
        let sequence = u32::from_le_bytes([body[0], body[1], body[2], body[3]]);
        let at = u64::from_le_bytes(body[5..13].try_into().unwrap());
        first.get_or_insert(started.elapsed());
        if let Some(last) = last.replace(Instant::now()) {
            longest = longest.max(last.elapsed());
        }
        frames.insert(sequence, (at, body[4] & 1 != 0, body[13..].to_vec()));
        let mut ack = vec![ACK, 4, 0, 0, 0];
        ack.extend_from_slice(&sequence.to_le_bytes());
        send.write_all(&ack).await?;
    }

    // Close explicitly so the node does not have to wait for an idle timeout.
    session.close(0u32.into(), b"done");
    session.closed().await;

    // IVF: a 32-byte header, then each frame prefixed by its size and timestamp.
    let mut out = Vec::new();
    out.extend_from_slice(b"DKIF");
    out.extend_from_slice(&[0, 0, 32, 0]);
    out.extend_from_slice(b"AV01");
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&1_000_000u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&(frames.len() as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    let (mut bytes, mut keys) = (0, 0);
    for (at, key, data) in frames.values() {
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&at.to_le_bytes());
        out.extend_from_slice(data);
        bytes += data.len();
        keys += usize::from(*key);
    }
    tokio::fs::write(file, &out)
        .await
        .with_context(|| format!("could not write {}", file.display()))?;
    let complete = frames
        .keys()
        .next_back()
        .is_none_or(|last| *last as usize == frames.len());
    println!(
        "{width}x{height}, {} frames ({keys} key) in {} s, {} kB, streaming after {} ms, first frame after {} ms, longest wait for a frame {} ms{}",
        frames.len(),
        length.as_secs(),
        bytes / 1000,
        connected.as_millis(),
        first.map_or(0, |first| first.as_millis()),
        longest.as_millis(),
        if complete {
            ""
        } else {
            ", some frames are missing"
        },
    );
    Ok(())
}
