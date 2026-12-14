use std::path::PathBuf;

use anyhow::bail;
use tokio::io::AsyncWriteExt;
use tokio_util::io::ReaderStream;

use crate::api::Api;
use crate::node::Node;

async fn node_error(response: reqwest::Response) -> anyhow::Error {
    let status = response.status();
    match response.text().await {
        Ok(message) if !message.is_empty() => anyhow::anyhow!("{message}"),
        _ => anyhow::anyhow!("the node returned {status}"),
    }
}

pub async fn write(
    api: &Api,
    name: &str,
    path: &str,
    file: Option<PathBuf>,
    mode: Option<String>,
) -> anyhow::Result<()> {
    let node = Node::from_sandbox(&api.sandbox(name).await?)?;
    let mut query = vec![("path", path.to_string())];
    if let Some(mode) = mode {
        if u32::from_str_radix(&mode, 8).is_err() {
            bail!("--mode takes octal permission bits, like 644");
        }
        query.push(("mode", mode));
    }
    let body = match file {
        Some(file) => reqwest::Body::from(tokio::fs::File::open(&file).await?),
        None => reqwest::Body::wrap_stream(ReaderStream::new(tokio::io::stdin())),
    };
    let response = node
        .http()?
        .put(node.files_url())
        .query(&query)
        .bearer_auth(node.token())
        .body(body)
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(node_error(response).await);
    }
    eprintln!("wrote {} bytes", response.text().await?);
    Ok(())
}

pub async fn read(api: &Api, name: &str, path: &str) -> anyhow::Result<()> {
    let node = Node::from_sandbox(&api.sandbox(name).await?)?;
    let mut response = node
        .http()?
        .get(node.files_url())
        .query(&[("path", path)])
        .bearer_auth(node.token())
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(node_error(response).await);
    }
    let mut stdout = tokio::io::stdout();
    while let Some(chunk) = response.chunk().await? {
        stdout.write_all(&chunk).await?;
    }
    stdout.flush().await?;
    Ok(())
}
