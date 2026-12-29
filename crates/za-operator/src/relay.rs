//! A WebSocket carries the ordinary mutually authenticated Operator stream.
//! A route can never grant access to the browser or replace the pinned controller.
use crate::{Error, Result};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, client::IntoClientRequest, protocol::WebSocketConfig},
};
use zeroize::Zeroize;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelayRoute {
    pub origin: String,
    pub alias: String,
    pub pass: String,
}
impl Drop for RelayRoute {
    fn drop(&mut self) {
        self.pass.zeroize();
    }
}

impl RelayRoute {
    pub(crate) async fn connect(&self) -> Result<DuplexStream> {
        let url = url::Url::parse(&self.origin).map_err(|_| Error::Invitation)?;
        if url.origin().ascii_serialization() != self.origin || url.scheme() != "https" {
            return Err(Error::Invitation);
        }
        let host = url
            .host_str()
            .ok_or(Error::Invitation)?
            .trim_matches(['[', ']']);
        let socket = tokio::net::TcpStream::connect((host, url.port().unwrap_or(443)))
            .await
            .map_err(|_| Error::Offline)?;
        socket.set_nodelay(true).map_err(|_| Error::Offline)?;
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|_| Error::Untrusted)?
        .with_root_certificates(roots)
        .with_no_client_auth();
        let name = rustls::pki_types::ServerName::try_from(host.to_string())
            .map_err(|_| Error::Untrusted)?;
        let stream = tokio_rustls::TlsConnector::from(Arc::new(config))
            .connect(name, socket)
            .await
            .map_err(|_| Error::Untrusted)?;
        self.upgrade(stream).await
    }

    async fn upgrade<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
        &self,
        stream: S,
    ) -> Result<DuplexStream> {
        let mut req = format!("{}/_bfg/operator", self.origin.replacen("https", "wss", 1))
            .into_client_request()
            .map_err(|_| Error::Protocol)?;
        req.headers_mut().insert(
            "x-bfg-agent",
            self.alias.parse().map_err(|_| Error::Protocol)?,
        );
        let mut auth = tokio_tungstenite::tungstenite::http::HeaderValue::try_from(format!(
            "Bearer {}",
            self.pass
        ))
        .map_err(|_| Error::Protocol)?;
        auth.set_sensitive(true);
        req.headers_mut().insert("authorization", auth);
        let limits = WebSocketConfig::default()
            .max_message_size(Some(65536))
            .max_frame_size(Some(65536));
        let (ws, _) = tokio_tungstenite::client_async_with_config(req, stream, Some(limits))
            .await
            .map_err(|_| Error::Offline)?;
        let (inside, outside) = tokio::io::duplex(128 * 1024);
        tokio::spawn(bridge(ws, outside));
        Ok(inside)
    }
}

/// One socket per RPC, with bounded buffers. Local EOF flushes all preceding
/// frames. No automatic replay, including when a receipt has been lost.
pub async fn bridge<S: AsyncRead + AsyncWrite + Unpin>(
    mut ws: WebSocketStream<S>,
    mut local: DuplexStream,
) {
    let mut buffer = vec![0; 65536];
    let limit = std::time::Duration::from_secs(30);
    loop {
        let step = async {
            let frame = tokio::select! {
                read=local.read(&mut buffer)=>match read.ok()?{
                    0=>{let _=ws.close(None).await;return None},
                    n=>Message::binary(buffer[..n].to_vec()),
                },
                msg=ws.next()=>match msg?.ok()?{
                    Message::Binary(b) if b.len()<=65536=>return local.write_all(&b).await.ok(),
                    Message::Ping(b)=>Message::Pong(b),
                    Message::Pong(_)=>return Some(()),
                    _=>return None,
                }
            };
            ws.send(frame).await.ok()
        };
        if !matches!(tokio::time::timeout(limit, step).await, Ok(Some(()))) {
            break;
        }
    }
}
