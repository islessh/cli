//! Connections to the node a sandbox runs on. For testing against a node without
//! public DNS or certificates: `ISLES_NODE_ADDRESS` is an IP to connect to instead
//! of resolving the hostname, `ISLES_CA_CERT` a PEM file of extra roots to trust.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use anyhow::{Context, anyhow, bail};
use futures_util::SinkExt;
use rustls::{ClientConfig, RootCertStore};
use serde_json::Value;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error, Message, http::Request, protocol::WebSocketConfig};
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};

pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

pub struct Node {
    url: String,
    token: String,
    viewer: String,
}

fn extra_ca() -> anyhow::Result<Option<Vec<u8>>> {
    match std::env::var("ISLES_CA_CERT") {
        Ok(path) if !path.is_empty() => Ok(Some(
            std::fs::read(&path).with_context(|| format!("could not read {path}"))?,
        )),
        _ => Ok(None),
    }
}

fn address_override() -> anyhow::Result<Option<IpAddr>> {
    match std::env::var("ISLES_NODE_ADDRESS") {
        Ok(address) if !address.is_empty() => Ok(Some(
            address
                .parse()
                .context("ISLES_NODE_ADDRESS is not an IP address")?,
        )),
        _ => Ok(None),
    }
}

fn tls_config() -> anyhow::Result<ClientConfig> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if let Some(pem) = extra_ca()? {
        for cert in rustls_pemfile::certs(&mut pem.as_slice()) {
            roots.add(cert?)?;
        }
    }
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    Ok(ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth())
}

impl Node {
    pub fn from_sandbox(sandbox: &Value) -> anyhow::Result<Self> {
        // The API leaves `node` out for keys that can read sandboxes but not use them.
        if sandbox["node"].is_null() {
            bail!("this API key lacks the sandboxes:use permission");
        }
        let field = |name: &str| {
            let value = sandbox["node"][name].as_str().map(String::from);
            value.ok_or_else(|| anyhow!("the API returned no node {name}"))
        };
        let viewer = sandbox["desktop_url"]
            .as_str()
            .ok_or_else(|| anyhow!("the API returned no desktop_url"))?
            .to_string();
        Ok(Node {
            url: field("url")?,
            token: field("token")?,
            viewer,
        })
    }

    fn host(&self) -> &str {
        self.url
            .trim_start_matches("https://")
            .trim_end_matches('/')
    }

    pub fn files_url(&self) -> String {
        format!("{}/v1/files", self.url)
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn http(&self) -> anyhow::Result<reqwest::Client> {
        // Let large downloads keep enough data in flight on high-latency links.
        let mut builder = reqwest::Client::builder()
            .http2_adaptive_window(true)
            .redirect(reqwest::redirect::Policy::none());
        if let Some(pem) = extra_ca()? {
            builder = builder.add_root_certificate(reqwest::Certificate::from_pem(&pem)?);
        }
        if let Some(ip) = address_override()? {
            builder = builder.resolve(self.host(), SocketAddr::new(ip, 443));
        }
        Ok(builder.build()?)
    }

    pub async fn sleep(&self) -> anyhow::Result<()> {
        let response = self
            .http()?
            .post(format!("{}/v1/sleep", self.url))
            .bearer_auth(&self.token)
            .send()
            .await
            .with_context(|| format!("could not reach {}", self.host()))?;
        if !response.status().is_success() {
            let status = response.status();
            let reason = response.text().await.unwrap_or_default();
            bail!(
                "{}",
                if reason.is_empty() {
                    status.to_string()
                } else {
                    reason
                }
            );
        }
        Ok(())
    }

    pub fn viewer_url(&self) -> &str {
        &self.viewer
    }

    pub fn desktop_url(&self, endpoint: &str) -> String {
        format!("{}/v1/desktop/{endpoint}", self.url)
    }

    pub async fn desktop_socket(&self) -> anyhow::Result<Socket> {
        let request = format!("wss://{}/v1/desktop", self.host()).into_client_request()?;
        let limit = (4 << 20) + 1;
        let config = WebSocketConfig::default()
            .max_frame_size(Some(limit))
            .max_message_size(Some(limit));
        let mut socket = Self::connect(request, Some(config)).await?;
        socket.send(Message::text(self.token.clone())).await?;
        Ok(socket)
    }

    pub async fn exec_socket(&self) -> anyhow::Result<Socket> {
        let mut request = format!("wss://{}/v1/exec", self.host()).into_client_request()?;
        request
            .headers_mut()
            .insert("authorization", format!("Bearer {}", self.token).parse()?);
        Self::connect(request, None).await
    }

    async fn connect(
        request: Request<()>,
        config: Option<WebSocketConfig>,
    ) -> anyhow::Result<Socket> {
        let tls = tls_config()?;

        let host = request
            .uri()
            .host()
            .context("missing node host")?
            .to_owned();
        let port = request.uri().port_u16().unwrap_or(443);
        let stream = match address_override()? {
            Some(ip) => TcpStream::connect(SocketAddr::new(ip, port)).await,
            None => TcpStream::connect((host.as_str(), port)).await,
        }
        .with_context(|| format!("could not connect to {host}"))?;
        stream.set_nodelay(true)?;

        let connector = Some(Connector::Rustls(Arc::new(tls)));
        match tokio_tungstenite::client_async_tls_with_config(request, stream, config, connector)
            .await
        {
            Ok((socket, _)) => Ok(socket),
            // A refused upgrade carries the reason in its body.
            Err(Error::Http(response)) => {
                let reason = response
                    .body()
                    .as_deref()
                    .map(String::from_utf8_lossy)
                    .filter(|reason| !reason.is_empty());
                Err(match reason {
                    Some(reason) => anyhow!("{reason}"),
                    None => anyhow!("the node returned {}", response.status()),
                })
            }
            Err(e) => Err(anyhow!(e).context(format!("could not open a connection to {host}"))),
        }
    }
}
