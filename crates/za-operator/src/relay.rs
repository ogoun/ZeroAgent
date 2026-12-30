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

/// Only fixed codes leave the node. Never forward a server response, URL,
/// credential, resolver error or certificate to the SSH installer.
#[derive(Debug, Copy, Clone, thiserror::Error, Serialize, Deserialize, PartialEq, Eq)]
pub enum RelayIssue {
    #[error("Узел не смог получить адрес Relay по DNS. Проверьте домен и DNS на узле.")]
    Dns,
    #[error("Узел не установил TCP-соединение с Relay. Проверьте исходящий порт HTTPS.")]
    Connect,
    #[error("Узел не завершил TLS с Relay. Проверьте имя в сертификате, цепочку и время узла.")]
    Tls,
    #[error(
        "WebSocket Оператора отклонён с HTTP 403. Проверьте маршрут /_bfg/operator, версию Relay и передачу заголовков авторизации."
    )]
    Forbidden,
    #[error("HTTP 404 на /_bfg/operator. Проверьте адрес Relay и правило маршрутизации.")]
    NotFound,
    #[error(
        "Relay ответил HTTP 503. Проверьте связь агента с Relay и доступность приёма Операторов."
    )]
    Unavailable,
    #[error(
        "HTTP 504 при открытии канала. Проверьте обратное подключение агента к Relay и приём Операторов."
    )]
    GatewayTimeout,
    #[error(
        "Не удалось открыть WebSocket на /_bfg/operator. Проверьте перенаправления и поддержку WebSocket на прокси."
    )]
    Upgrade,
    #[error("За 15 секунд узел не открыл защищённое соединение с Relay.")]
    Timeout,
}

impl RelayIssue {
    pub fn english(self) -> &'static str {
        match self {
            Self::Dns => {
                "The node could not resolve the Relay host. Check the domain and DNS on the node."
            }
            Self::Connect => {
                "TCP connection to Relay failed. Check outbound access to the HTTPS port."
            }
            Self::Tls => "TLS to Relay failed. Check certificate hostname, chain and node clock.",
            Self::Forbidden => {
                "Operator WebSocket rejected with HTTP 403. Check the /_bfg/operator route, Relay version and authentication headers."
            }
            Self::NotFound => {
                "HTTP 404 on /_bfg/operator. Check the Relay address and proxy route."
            }
            Self::Unavailable => {
                "HTTP 503 from the Relay route. Check the agent connection and Operator listener."
            }
            Self::GatewayTimeout => {
                "HTTP 504 opening the channel. Check the agent return connection to Relay and the Operator listener."
            }
            Self::Upgrade => {
                "WebSocket upgrade failed on /_bfg/operator. Check redirects and proxy WebSocket support."
            }
            Self::Timeout => {
                "The node could not open a secure connection to Relay within 15 seconds."
            }
        }
    }
}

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
        use crate::install::BootIssue;
        let url = url::Url::parse(&self.origin).map_err(|_| BootIssue::RelayAddress)?;
        if url.origin().ascii_serialization() != self.origin || url.scheme() != "https" {
            return Err(BootIssue::RelayAddress.into());
        }
        let host = url
            .host_str()
            .ok_or(BootIssue::RelayAddress)?
            .trim_matches(['[', ']']);
        let addresses = tokio::net::lookup_host((host, url.port().unwrap_or(443)))
            .await
            .map_err(|_| RelayIssue::Dns)?
            .collect::<Vec<_>>();
        if addresses.is_empty() {
            return Err(RelayIssue::Dns.into());
        }
        let socket = tokio::net::TcpStream::connect(addresses.as_slice())
            .await
            .map_err(|_| RelayIssue::Connect)?;
        socket.set_nodelay(true).map_err(|_| RelayIssue::Connect)?;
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
            .map_err(|_| RelayIssue::Tls)?;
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
            .map_err(|err| match err {
                tokio_tungstenite::tungstenite::Error::Http(reply) => match reply.status().as_u16()
                {
                    403 => RelayIssue::Forbidden,
                    404 => RelayIssue::NotFound,
                    503 => RelayIssue::Unavailable,
                    504 => RelayIssue::GatewayTimeout,
                    _ => RelayIssue::Upgrade,
                },
                _ => RelayIssue::Upgrade,
            })?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn relay_upgrade_errors_keep_only_the_status_category() {
        let route = RelayRoute {
            origin: "https://relay.example.org".into(),
            alias: "test".into(),
            pass: ["test", "only"].join("."),
        };
        for (code, expected) in [
            (301, RelayIssue::Upgrade),
            (403, RelayIssue::Forbidden),
            (404, RelayIssue::NotFound),
            (503, RelayIssue::Unavailable),
            (504, RelayIssue::GatewayTimeout),
        ] {
            let (client, mut proxy) = tokio::io::duplex(8192);
            let serve = async {
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(proxy.read_u8().await.unwrap());
                }
                assert!(request.starts_with(b"GET /_bfg/operator HTTP/1.1\r\n"));
                let reply = format!(
                    "HTTP/1.1 {code} refused\r\nX-Test: untrusted\r\nConnection: close\r\n\r\nuntrusted"
                );
                proxy.write_all(reply.as_bytes()).await.unwrap();
                proxy.shutdown().await.unwrap();
            };
            let (result, _) = tokio::join!(route.upgrade(client), serve);
            assert_eq!(result.unwrap_err(), Error::Relay(expected));
            let issue = crate::install::BootIssue::Relay(expected);
            assert!(!issue.marker().contains("untrusted"));
            assert!(!issue.english().contains("untrusted"));
        }
    }
}
