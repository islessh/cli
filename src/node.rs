//! Connections to the node a sandbox runs on. For testing against a node without
//! public DNS or certificates: `ISLES_NODE_ADDRESS` is an IP to connect to instead
//! of resolving the hostname, `ISLES_CA_CERT` a PEM file of extra roots to trust.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use anyhow::{Context, anyhow, bail};
use rustls::{ClientConfig, RootCertStore};
use serde_json::Value;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Error;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};

pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

// Message type on the desktop stream that carries the token.
const AUTH: u8 = 48;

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

#[derive(Debug)]
struct FixedResolver(SocketAddr);

impl wtransport::config::DnsResolver for FixedResolver {
    fn resolve(&self, _host: &str) -> std::pin::Pin<Box<dyn wtransport::config::DnsLookupFuture>> {
        let address = self.0;
        Box::pin(async move { Ok(Some(address)) })
    }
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
        self.url.trim_start_matches("https://")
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

    /// Opens a WebTransport session and authenticates on its bidirectional stream.
    pub async fn desktop_stream(
        &self,
    ) -> anyhow::Result<(
        wtransport::Connection,
        wtransport::SendStream,
        wtransport::RecvStream,
    )> {
        let mut tls = tls_config()?;
        tls.alpn_protocols = vec![b"h3".to_vec()];
        let mut config = wtransport::ClientConfig::builder()
            .with_bind_default()
            .with_custom_tls(tls);
        if let Some(ip) = address_override()? {
            config = config.dns_resolver(FixedResolver(SocketAddr::new(ip, 443)));
        }
        let endpoint = wtransport::Endpoint::client(config.build())?;
        let host = self.host();
        let session = endpoint
            .connect(format!("https://{host}/v1/desktop"))
            .await
            .with_context(|| format!("could not open a desktop stream to {host}"))?;
        let (mut send, recv) = session.open_bi().await?.await?;
        let mut hello = vec![AUTH];
        hello.extend_from_slice(&(self.token.len() as u32).to_le_bytes());
        hello.extend_from_slice(self.token.as_bytes());
        send.write_all(&hello).await?;
        Ok((session, send, recv))
    }

    pub async fn exec_socket(&self) -> anyhow::Result<Socket> {
        let tls = tls_config()?;

        let host = self.host();
        let stream = match address_override()? {
            Some(ip) => TcpStream::connect(SocketAddr::new(ip, 443)).await,
            None => TcpStream::connect((host, 443)).await,
        }
        .with_context(|| format!("could not connect to {host}"))?;
        stream.set_nodelay(true)?;

        let mut request = format!("wss://{host}/v1/exec").into_client_request()?;
        request
            .headers_mut()
            .insert("authorization", format!("Bearer {}", self.token).parse()?);
        let connector = Some(Connector::Rustls(Arc::new(tls)));
        match tokio_tungstenite::client_async_tls_with_config(request, stream, None, connector)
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
