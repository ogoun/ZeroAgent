//! Both roles pin the enrolled leaf in addition to normal WebPKI validation.
//! Never change the process-wide provider used by HTTP and relay.
use crate::{Error, Result};
use rustls::{
    ClientConfig, CommonState, DigitallySignedStruct, DistinguishedName, NamedGroup, RootCertStore,
    ServerConfig, SignatureScheme,
    client::danger::HandshakeSignatureValid,
    crypto::{CryptoProvider, aws_lc_rs},
    pki_types::UnixTime,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName},
    server::{
        WebPkiClientVerifier,
        danger::{ClientCertVerified, ClientCertVerifier},
    },
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};
use tokio_rustls::{TlsAcceptor, TlsConnector, TlsStream};
use zeroize::{Zeroize, Zeroizing};

const DOMAIN: &str = "controller.operator.invalid";
const ALPN: &[u8] = b"bfg-operator/1";
const LIMIT: usize = 16384;
const WAIT: Duration = Duration::from_secs(8);

#[derive(Clone, Deserialize, Serialize)]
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

type Registered = dyn Fn(&[u8]) -> bool + Send + Sync;

// Operators have independent self-signed leaves with the same issuer name.
// Select the enrolled leaf first. WebPKI validates it against exactly one
// anchor, without sending the entire registry as CA hints on every handshake.
struct PinnedClients {
    registered: Arc<Registered>,
    provider: Arc<CryptoProvider>,
}

impl std::fmt::Debug for PinnedClients {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PinnedClients")
    }
}

impl ClientCertVerifier for PinnedClients {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        leaf: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        now: UnixTime,
    ) -> std::result::Result<ClientCertVerified, rustls::Error> {
        let rejected =
            || rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer);
        if !chain.is_empty() || leaf.len() > 2048 || !(self.registered)(leaf.as_ref()) {
            return Err(rejected());
        }
        let anchor = roots(&[leaf.as_ref()]).map_err(|_| rejected())?;
        WebPkiClientVerifier::builder_with_provider(Arc::new(anchor), self.provider.clone())
            .build()
            .map_err(|_| rejected())?
            .verify_client_cert(leaf, chain, now)
    }

    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            msg,
            cert,
            sig,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            msg,
            cert,
            sig,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub(crate) fn server(controller: &Identity, registered: Arc<Registered>) -> Result<TlsAcceptor> {
    let provider = provider();
    let verifier = Arc::new(PinnedClients {
        registered,
        provider: provider.clone(),
    });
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

fn verify(state: &CommonState, pinned: impl FnOnce(&[u8]) -> bool) -> Result<Vec<u8>> {
    let Some([cert]) = state.peer_certificates() else {
        return Err(Error::Untrusted);
    };
    if state.protocol_version() != Some(rustls::ProtocolVersion::TLSv1_3)
        || state.negotiated_key_exchange_group().map(|g| g.name())
            != Some(NamedGroup::X25519MLKEM768)
        || state.alpn_protocol() != Some(ALPN)
        || !pinned(cert.as_ref())
    {
        return Err(Error::Untrusted);
    }
    Ok(cert.to_vec())
}

pub(crate) trait Stream:
    tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Sync + Unpin + 'static
{
}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Sync + Unpin + 'static> Stream for T {}
type Pipe = Box<dyn Stream>;
pub(crate) struct Channel(TlsStream<Pipe>);

impl Channel {
    pub async fn accept(
        socket: impl Stream,
        acceptor: &TlsAcceptor,
        registered: &Arc<Registered>,
    ) -> Result<(Self, Vec<u8>)> {
        let stream = timeout(WAIT, acceptor.accept(Box::new(socket) as Pipe))
            .await
            .map_err(|_| Error::Timeout)?
            .map_err(|_| Error::Untrusted)?;
        let cert = verify(stream.get_ref().1, |peer| registered(peer))?;
        Ok((Self(stream.into()), cert))
    }

    pub async fn connect(socket: impl Stream, node: &Identity, controller: &[u8]) -> Result<Self> {
        let stream = timeout(
            WAIT,
            client(node, controller, provider())?.connect(
                ServerName::try_from(DOMAIN).map_err(|_| Error::Untrusted)?,
                Box::new(socket) as Pipe,
            ),
        )
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|_| Error::Untrusted)?;
        verify(stream.get_ref().1, |peer| peer == controller)?;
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

    // Only after a verified release header. Regular JSON frames retain their 16 KiB limit.
    pub(crate) async fn send_program(&mut self, data: &[u8]) -> Result<()> {
        self.0.write_all(data).await.map_err(|_| Error::Offline)?;
        self.0.flush().await.map_err(|_| Error::Offline)
    }
    pub(crate) async fn receive_program(&mut self, len: usize) -> Result<Vec<u8>> {
        let mut bytes = vec![0; len];
        self.0
            .read_exact(&mut bytes)
            .await
            .map_err(|_| Error::Offline)?;
        Ok(bytes)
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
