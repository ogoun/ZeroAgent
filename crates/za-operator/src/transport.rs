//! Both roles pin the enrolled leaf in addition to normal WebPKI validation.
//! Never change the process-wide provider used by HTTP and relay.
use crate::{Error, Result};
use rustls::{
    ClientConfig, CommonState, NamedGroup, RootCertStore, ServerConfig,
    crypto::{CryptoProvider, aws_lc_rs},
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName},
    server::WebPkiClientVerifier,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::{TlsAcceptor, TlsConnector, TlsStream};
use zeroize::{Zeroize, Zeroizing};

const DOMAIN: &str = "controller.operator.invalid";
const ALPN: &[u8] = b"bfg-operator/1";
const LIMIT: usize = 16384;
const WAIT: Duration = Duration::from_secs(8);

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Identity {
    pub cert: Vec<u8>,
    key: Vec<u8>,
}

impl Drop for Identity {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

impl Identity {
    pub fn new() -> Result<Self> {
        let pair = rcgen::generate_simple_self_signed(vec![DOMAIN.into()])
            .map_err(|_| Error::Untrusted)?;
        Ok(Self {
            cert: pair.cert.der().to_vec(),
            key: pair.signing_key.serialize_der(),
        })
    }

    fn credentials(&self) -> (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>) {
        (
            vec![self.cert.clone().into()],
            PrivatePkcs8KeyDer::from(self.key.clone()).into(),
        )
    }
}

fn provider() -> Arc<CryptoProvider> {
    let mut provider = aws_lc_rs::default_provider();
    provider.kx_groups = vec![aws_lc_rs::kx_group::X25519MLKEM768];
    Arc::new(provider)
}

pub(super) fn roots(peers: &[&[u8]]) -> Result<RootCertStore> {
    if peers.is_empty() {
        return Err(Error::Untrusted);
    }
    let mut store = RootCertStore::empty();
    for peer in peers {
        store
            .add(CertificateDer::from(*peer))
            .map_err(|_| Error::Untrusted)?;
    }
    Ok(store)
}

fn server(controller: &Identity, peers: &[&[u8]]) -> Result<TlsAcceptor> {
    let provider = provider();
    let verifier =
        WebPkiClientVerifier::builder_with_provider(Arc::new(roots(peers)?), provider.clone())
            .build()
            .map_err(|_| Error::Untrusted)?;
    let (chain, key) = controller.credentials();
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| Error::Untrusted)?
        .with_client_cert_verifier(verifier)
        .with_single_cert(chain, key)
        .map_err(|_| Error::Untrusted)?;
    config.send_tls13_tickets = 0;
    config.alpn_protocols = vec![ALPN.to_vec()];
    Ok(TlsAcceptor::from(Arc::new(config)))
}

fn client(
    node: &Identity,
    controller: &[u8],
    provider: Arc<CryptoProvider>,
) -> Result<TlsConnector> {
    let (chain, key) = node.credentials();
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| Error::Untrusted)?
        .with_root_certificates(roots(&[controller])?)
        .with_client_auth_cert(chain, key)
        .map_err(|_| Error::Untrusted)?;
    config.alpn_protocols = vec![ALPN.to_vec()];
    Ok(TlsConnector::from(Arc::new(config)))
}

fn verify(state: &CommonState, pinned: &[&[u8]]) -> Result<Vec<u8>> {
    let Some([cert]) = state.peer_certificates() else {
        return Err(Error::Untrusted);
    };
    if state.protocol_version() != Some(rustls::ProtocolVersion::TLSv1_3)
        || state.negotiated_key_exchange_group().map(|g| g.name())
            != Some(NamedGroup::X25519MLKEM768)
        || state.alpn_protocol() != Some(ALPN)
        || !pinned.contains(&cert.as_ref())
    {
        return Err(Error::Untrusted);
    }
    Ok(cert.to_vec())
}

pub(crate) struct Channel(TlsStream<TcpStream>);

impl Channel {
    pub async fn accept(
        socket: TcpStream,
        controller: &Identity,
        peers: &[&[u8]],
    ) -> Result<(Self, Vec<u8>)> {
        let stream = timeout(WAIT, server(controller, peers)?.accept(socket))
            .await
            .map_err(|_| Error::Timeout)?
            .map_err(|_| Error::Untrusted)?;
        let cert = verify(stream.get_ref().1, peers)?;
        Ok((Self(stream.into()), cert))
    }

    pub async fn connect(socket: TcpStream, node: &Identity, controller: &[u8]) -> Result<Self> {
        let stream = timeout(
            WAIT,
            client(node, controller, provider())?.connect(
                ServerName::try_from(DOMAIN).map_err(|_| Error::Untrusted)?,
                socket,
            ),
        )
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|_| Error::Untrusted)?;
        verify(stream.get_ref().1, &[controller])?;
        Ok(Self(stream.into()))
    }

    pub async fn send<T: Serialize>(&mut self, message: &T) -> Result<()> {
        let data = Zeroizing::new(serde_json::to_vec(message).map_err(|_| Error::Protocol)?);
        if data.len() > LIMIT {
            return Err(Error::Protocol);
        }
        timeout(WAIT, async {
            self.0.write_u32(data.len() as u32).await?;
            self.0.write_all(&data).await?;
            self.0.flush().await
        })
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|_| Error::Offline)
    }

    pub async fn recv<T: DeserializeOwned>(&mut self) -> Result<T> {
        timeout(WAIT, async {
            let size = self.0.read_u32().await.map_err(|_| Error::Offline)? as usize;
            if !(1..=LIMIT).contains(&size) {
                return Err(Error::Protocol);
            }
            let mut data = Zeroizing::new(vec![0; size]);
            self.0
                .read_exact(&mut data)
                .await
                .map_err(|_| Error::Offline)?;
            serde_json::from_slice(&data).map_err(|_| Error::Protocol)
        })
        .await
        .map_err(|_| Error::Timeout)?
    }
}

#[cfg(test)]
mod tests;
