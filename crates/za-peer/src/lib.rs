//! Исходящие подключения агентов. Сначала TLS, затем раскрытие токена вызывающей стороной.
use futures_util::{SinkExt, StreamExt};
use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{CertificateDer, ServerName, pem::PemObject},
};
use std::{sync::Arc, time::Duration};
use tokio::{net::TcpStream, time::timeout};
use tokio_rustls::{TlsConnector, client::TlsStream};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message, client::IntoClientRequest, http::HeaderValue, protocol::WebSocketConfig,
    },
};
use url::Url;
mod mux;
pub use mux::{Channel, Incoming, PeerTransport, Sender, Stream, Tunnel};

const LIMIT: Duration = Duration::from_secs(8);
type Socket = WebSocketStream<TlsStream<TcpStream>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Address,
    Certificate,
    Connection,
    Authentication,
    Duplicate,
    Protocol,
    Busy,
    Offline,
    Refused,
}

pub fn valid_name(s: &str) -> bool {
    (1..=48).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

pub struct Endpoint {
    address: Url,
    tls: TlsConnector,
    pin: Option<CertificateDer<'static>>,
}

impl Endpoint {
    /// Один сертификат PEM закрепляет именно конечный сертификат, не произвольную цепочку.
    pub fn new(address: &str, pem: Option<&[u8]>) -> Result<Self, Failure> {
        let authority = address.strip_prefix("wss://").ok_or(Failure::Address)?;
        if authority
            .strip_suffix('/')
            .unwrap_or(authority)
            .contains(['/', '\\', '@', '?', '#'])
            || !authority.is_ascii()
            || authority
                .bytes()
                .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
        {
            return Err(Failure::Address);
        }
        let address = Url::parse(address).map_err(|_| Failure::Address)?;
        if address.host().is_none() || address.port() == Some(0) {
            return Err(Failure::Address);
        }
        let mut roots = RootCertStore::empty();
        let pin = if let Some(pem) = pem {
            let mut certs = CertificateDer::pem_slice_iter(pem);
            let Some(Ok(cert)) = certs.next() else {
                return Err(Failure::Certificate);
            };
            if certs.next().is_some() {
                return Err(Failure::Certificate);
            }
            roots.add(cert.clone()).map_err(|_| Failure::Certificate)?;
            Some(cert)
        } else {
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            None
        };
        let config =
            ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_protocol_versions(&[&rustls::version::TLS13])
                .map_err(|_| Failure::Certificate)?
                .with_root_certificates(roots)
                .with_no_client_auth();
        Ok(Self {
            address,
            tls: TlsConnector::from(Arc::new(config)),
            pin,
        })
    }

    pub async fn verify(&self, name: &str) -> Result<Verified, Failure> {
        if !valid_name(name) {
            return Err(Failure::Address);
        }
        let host = self
            .address
            .host_str()
            .ok_or(Failure::Address)?
            .trim_matches(['[', ']']);
        let server_name = ServerName::try_from(host.to_owned()).map_err(|_| Failure::Address)?;
        let port = self.address.port().unwrap_or(443);
        let stream = timeout(LIMIT, async {
            let tcp = TcpStream::connect((host, port))
                .await
                .map_err(|_| Failure::Connection)?;
            self.tls.connect(server_name, tcp).await.map_err(|e| {
                if e.kind() == std::io::ErrorKind::InvalidData {
                    Failure::Certificate
                } else {
                    Failure::Connection
                }
            })
        })
        .await
        .map_err(|_| Failure::Connection)??;
        if let Some(pin) = &self.pin
            && stream
                .get_ref()
                .1
                .peer_certificates()
                .and_then(|certs| certs.first())
                != Some(pin)
        {
            return Err(Failure::Certificate);
        }
        Ok(Verified {
            stream,
            url: format!("{}v1/connect/{name}", self.address),
            name: name.to_string(),
        })
    }
}

/// Конструктор закрыт. В публичном API нельзя отправить ключ в обход TLS.
pub struct Verified {
    stream: TlsStream<TcpStream>,
    url: String,
    name: String,
}

impl Verified {
    pub async fn authenticate(self, token: &str) -> Result<Peer, Failure> {
        if token.len() != 64
            || !token
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            return Err(Failure::Authentication);
        }
        timeout(LIMIT, async {
            let mut request = self
                .url
                .into_client_request()
                .map_err(|_| Failure::Address)?;
            let mut auth = HeaderValue::try_from(format!("Bearer {token}"))
                .map_err(|_| Failure::Authentication)?;
            auth.set_sensitive(true);
            request.headers_mut().insert("authorization", auth);
            let cfg = WebSocketConfig::default()
                .max_frame_size(Some(256 * 1024))
                .max_message_size(Some(256 * 1024));
            let (ws, _) =
                tokio_tungstenite::client_async_with_config(request, self.stream, Some(cfg))
                    .await
                    .map_err(|e| match e {
                        tokio_tungstenite::tungstenite::Error::Http(r) => match r.status().as_u16()
                        {
                            401 | 403 => Failure::Authentication,
                            409 => Failure::Duplicate,
                            429 | 503 => Failure::Busy,
                            _ => Failure::Protocol,
                        },
                        tokio_tungstenite::tungstenite::Error::Io(_) => Failure::Connection,
                        _ => Failure::Protocol,
                    })?;
            let mut peer = Peer {
                ws,
                name: self.name,
            };
            match peer.read().await? {
                Response::Ready { name } if name == peer.name => Ok(peer),
                _ => Err(Failure::Protocol),
            }
        })
        .await
        .map_err(|_| Failure::Connection)?
    }
}

#[derive(serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Response {
    Mux,
    Ready { name: String },
    Peers { names: Vec<String> },
}

pub struct Peer {
    ws: Socket,
    name: String,
}

impl Peer {
    async fn read(&mut self) -> Result<Response, Failure> {
        loop {
            let data = timeout(Duration::from_secs(40), self.ws.next())
                .await
                .map_err(|_| Failure::Connection)?;
            match data {
                Some(Ok(Message::Ping(_))) => timeout(LIMIT, self.ws.flush())
                    .await
                    .map_err(|_| Failure::Connection)?
                    .map_err(|_| Failure::Connection)?,
                Some(Ok(Message::Pong(_))) => continue,
                Some(Ok(Message::Text(msg))) => {
                    return serde_json::from_str(&msg).map_err(|_| Failure::Protocol);
                }
                None | Some(Err(_) | Ok(Message::Close(_))) => return Err(Failure::Connection),
                _ => return Err(Failure::Protocol),
            }
        }
    }
    /// Ответ валидируется до показа в терминале.
    pub async fn peers(&mut self) -> Result<Vec<String>, Failure> {
        timeout(LIMIT, async {
            self.ws
                .send(Message::text("peers"))
                .await
                .map_err(|_| Failure::Connection)?;
            match self.read().await? {
                Response::Peers { names }
                    if names.len() <= 4096
                        && names.iter().all(|n| valid_name(n))
                        && names.windows(2).all(|p| p[0] < p[1])
                        && names.contains(&self.name) =>
                {
                    Ok(names)
                }
                _ => Err(Failure::Protocol),
            }
        })
        .await
        .map_err(|_| Failure::Connection)?
    }

    pub async fn multiplex(mut self) -> Result<Tunnel, Failure> {
        timeout(LIMIT, async {
            self.ws
                .send(Message::text("mux"))
                .await
                .map_err(|_| Failure::Connection)?;
            if !matches!(self.read().await?, Response::Mux) {
                return Err(Failure::Protocol);
            }
            let (mut tunnel, wire) = Tunnel::pair(false);
            tunnel.attach(client_wire(self.ws, wire));
            Ok(tunnel)
        })
        .await
        .map_err(|_| Failure::Connection)?
    }
}

async fn client_wire(mut ws: Socket, mut wire: tokio::io::DuplexStream) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut buffer = [0; 8192];
    let silence = tokio::time::sleep(Duration::from_secs(40));
    tokio::pin!(silence);
    loop {
        tokio::select! {
            _=&mut silence=>return,
            n=wire.read(&mut buffer)=>{
                let Ok(n @ 1..)=n else{return};
                if !matches!(timeout(LIMIT,ws.send(Message::binary(buffer[..n].to_vec()))).await,Ok(Ok(()))){return;}
            },
            frame=ws.next()=>{
                silence.as_mut().reset(tokio::time::Instant::now()+Duration::from_secs(40));
                match frame{
                    Some(Ok(Message::Ping(_)))=>{
                        if !matches!(timeout(LIMIT,ws.flush()).await,Ok(Ok(()))){return;}
                    }
                    Some(Ok(Message::Binary(data))) if data.len()<=16384=>{
                        if !matches!(timeout(LIMIT,wire.write_all(&data)).await,Ok(Ok(()))){return;}
                    }
                    _=>return,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_wss_authority_and_a_single_public_certificate() {
        for value in [
            "ws://example.org",
            "https://example.org",
            "wss://user@example.org",
            "wss://example.org:0",
            "wss://example.org/a/..",
            "wss://example.org/?value",
            "wss://example.org#end",
            "wss://host\n",
        ] {
            assert!(matches!(Endpoint::new(value, None), Err(Failure::Address)));
        }
        assert!(Endpoint::new("wss://[::1]:443/", None).is_ok());
        assert!(matches!(
            Endpoint::new("wss://example.org", Some(b"bad")),
            Err(Failure::Certificate)
        ));
        for name in ["", "../a", "a\n", "a b", &"a".repeat(49)] {
            assert!(!valid_name(name));
        }
    }
}
