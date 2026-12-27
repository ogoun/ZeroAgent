//! One identifier per direct Relay. Automatic issuance is never triggered by
//! browser headers. Replacing the public certificate leaves the agent link up.
use super::*;
use crate::ui::profile::{RELAY_ACCOUNT, RELAY_CERT};
use hyper_util::client::legacy::{Builder, Client as HyperClient, connect::HttpConnector};
use instant_acme::{
    Account, AuthorizationStatus, BodyWrapper, BytesResponse, ChallengeType, Error, HttpClient,
    Identifier, LetsEncrypt, NewAccount, NewOrder, OrderStatus, RetryPolicy,
};
use rustls::client::{WebPkiServerVerifier, danger::ServerCertVerifier};
use rustls::pki_types::{PrivatePkcs8KeyDer, UnixTime};
use rustls::sign::{CertifiedKey, SingleCertAndKey};
use std::{path::PathBuf, pin::Pin};
use zeroize::Zeroizing;

pub(super) const ALPN: &[u8] = b"acme-tls/1";

#[derive(Default)]
pub(super) struct Live {
    pub public: Mutex<Option<Arc<ServerConfig>>>,
    pub challenge: Mutex<Option<Arc<ServerConfig>>>,
}

pub(super) struct Config {
    pub name: String,
    pub directory: String,
    pub roots: rustls::RootCertStore,
    pub dir: PathBuf,
}

// Use the same explicit TLS provider and CA bundle as the rest of Relay.
// Restrict both the directory and all returned order URLs to the issuer.
struct Transport {
    issuer: hyper::http::uri::Authority,
    client: HyperClient<hyper_rustls::HttpsConnector<HttpConnector>, BodyWrapper<Bytes>>,
}
impl HttpClient for Transport {
    fn request(
        &self,
        req: hyper::Request<BodyWrapper<Bytes>>,
    ) -> Pin<Box<dyn Future<Output = Result<BytesResponse, Error>> + Send>> {
        if req.uri().scheme_str() != Some("https") || req.uri().authority() != Some(&self.issuer) {
            return Box::pin(async { Err("unexpected ACME endpoint".into()) });
        }
        let response = self.client.request(req);
        Box::pin(async move {
            response
                .await
                .map(BytesResponse::from)
                .map_err(|e| Error::Other(Box::new(e)))
        })
    }
}

fn proof(name: &str, digest: &[u8]) -> io::Result<Arc<ServerConfig>> {
    let mut params = rcgen::CertificateParams::new(vec![name.to_owned()]).map_err(|_| err())?;
    params
        .custom_extensions
        .push(rcgen::CustomExtension::new_acme_identifier(digest));
    let key = rcgen::KeyPair::generate().map_err(|_| err())?;
    let cert = params.self_signed(&key).map_err(|_| err())?;
    // The mandatory critical acmeIdentifier extension is not a WebPKI
    // extension. Only this in-memory ALPN proof uses the key we just generated
    // directly. Public and stored certificates go through normal validation.
    let provider = rustls::crypto::ring::default_provider();
    let signing = provider
        .key_provider
        .load_private_key(PrivatePkcs8KeyDer::from(key.serialize_der()).into())
        .map_err(|_| err())?;
    let proof = CertifiedKey::new(vec![cert.der().clone()], signing);
    let mut tls = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(|_| err())?
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(SingleCertAndKey::from(proof)));
    tls.alpn_protocols = vec![ALPN.to_vec()];
    Ok(Arc::new(tls))
}

impl Config {
    pub(super) fn production(name: String, dir: PathBuf) -> Self {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        Self {
            name,
            directory: LetsEncrypt::Production.url().into(),
            roots,
            dir,
        }
    }

    async fn account(&self) -> Result<Account, Certificate> {
        let client = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|_| Certificate::Retrying)?
        .with_root_certificates(self.roots.clone())
        .with_no_client_auth();
        let connector = hyper_rustls::HttpsConnectorBuilder::new()
            .with_tls_config(client)
            .https_only()
            .enable_http1()
            .build();
        let issuer = self
            .directory
            .parse::<hyper::Uri>()
            .ok()
            .and_then(|u| u.into_parts().authority)
            .ok_or(Certificate::Retrying)?;
        let transport = Transport {
            issuer,
            client: Builder::new(hyper_util::rt::TokioExecutor::new()).build(connector),
        };
        let builder = Account::builder_with_http(Box::new(transport));
        if let Some(data) = RELAY_ACCOUNT
            .read(&self.dir)
            .map_err(|_| Certificate::CacheError)?
        {
            let credentials = serde_json::from_slice(&Zeroizing::new(data))
                .map_err(|_| Certificate::CacheError)?;
            return builder
                .from_credentials(credentials)
                .await
                .map_err(|_| Certificate::Retrying);
        }
        let (account, credentials) = builder
            .create(
                &NewAccount {
                    contact: &[],
                    terms_of_service_agreed: true,
                    only_return_existing: false,
                },
                self.directory.clone(),
                None,
            )
            .await
            .map_err(|_| Certificate::Retrying)?;
        let data =
            Zeroizing::new(serde_json::to_vec(&credentials).map_err(|_| Certificate::CacheError)?);
        RELAY_ACCOUNT
            .replace(&self.dir, None, Some(&data))
            .map_err(|_| Certificate::CacheError)?;
        Ok(account)
    }

    async fn issue(&self, account: &Account, live: &Live) -> Result<Zeroizing<Vec<u8>>, Error> {
        let ids = [self
            .name
            .parse()
            .map(Identifier::Ip)
            .unwrap_or_else(|_| Identifier::Dns(self.name.clone()))];
        let mut new = NewOrder::new(&ids);
        if matches!(ids[0], Identifier::Ip(_)) {
            new = new.profile("shortlived");
        }
        let mut order = account.new_order(&new).await?;
        let mut auths = order.authorizations();
        while let Some(auth) = auths.next().await {
            let mut auth = auth?;
            if auth.identifier().to_string() != self.name {
                return Err("unexpected identifier".into());
            }
            match auth.status {
                AuthorizationStatus::Valid => continue,
                AuthorizationStatus::Pending => (),
                _ => return Err("authorization failed".into()),
            }
            let mut challenge = auth
                .challenge(ChallengeType::TlsAlpn01)
                .ok_or("no TLS challenge")?;
            let tls = proof(&self.name, challenge.key_authorization().digest().as_ref())
                .map_err(|_| "TLS proof unavailable")?;
            *live.challenge.lock().unwrap() = Some(tls);
            challenge.set_ready().await?;
        }
        let retry = RetryPolicy::default().timeout(Duration::from_secs(90));
        if order.poll_ready(&retry).await? != OrderStatus::Ready {
            return Err("order rejected".into());
        }
        *live.challenge.lock().unwrap() = None;
        let mut pem = Zeroizing::new(order.finalize().await?.into_bytes());
        pem.push(b'\n');
        pem.extend_from_slice(order.poll_certificate(&retry).await?.as_bytes());
        Ok(pem)
    }

    // Validate the name, trust chain, dates and key pair before replacing a
    // working certificate. Renew after two thirds of its actual lifetime.
    fn prepare(&self, pem: &[u8]) -> io::Result<(Arc<ServerConfig>, Duration)> {
        let certs = CertificateDer::pem_slice_iter(pem)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| err())?;
        let (leaf, chain) = certs.split_first().ok_or_else(err)?;
        let verifier = WebPkiServerVerifier::builder_with_provider(
            Arc::new(self.roots.clone()),
            Arc::new(rustls::crypto::ring::default_provider()),
        )
        .build()
        .map_err(|_| err())?;
        let now = UnixTime::now();
        verifier
            .verify_server_cert(
                leaf,
                chain,
                &self.name.as_str().try_into().map_err(|_| err())?,
                &[],
                now,
            )
            .map_err(|_| err())?;
        let (_, cert) = x509_parser::parse_x509_certificate(leaf).map_err(|_| err())?;
        let start = cert.validity().not_before.timestamp();
        let end = cert.validity().not_after.timestamp();
        let due = end - (end - start) / 3;
        let delay = Duration::from_secs((due - now.as_secs() as i64).max(0) as u64);
        let tls = server(
            certs,
            PrivateKeyDer::from_pem_slice(pem).map_err(|_| err())?,
        )?;
        Ok((tls, delay))
    }

    async fn obtain(
        &self,
        live: &Live,
    ) -> Result<(Arc<ServerConfig>, Duration, Zeroizing<Vec<u8>>), Certificate> {
        let account = self.account().await?;
        let pem = self
            .issue(&account, live)
            .await
            .map_err(|_| Certificate::Retrying)?;
        let (tls, delay) = self.prepare(&pem).map_err(|_| Certificate::Retrying)?;
        Ok((tls, delay, pem))
    }

    pub(super) async fn renew(&self, live: &Live, status: &Status) -> io::Result<()> {
        if let Ok(Some(data)) = RELAY_CERT.read(&self.dir)
            && let Ok((tls, delay)) = self.prepare(&Zeroizing::new(data))
        {
            *live.public.lock().unwrap() = Some(tls);
            status.send_replace(Certificate::Loaded);
            tokio::time::sleep(delay).await;
        }
        let mut retry = 60;
        loop {
            let result = tokio::time::timeout(Duration::from_secs(240), self.obtain(live))
                .await
                .unwrap_or(Err(Certificate::Retrying));
            *live.challenge.lock().unwrap() = None;
            match result {
                Ok((tls, delay, pem)) => {
                    *live.public.lock().unwrap() = Some(tls);
                    let saved = RELAY_CERT
                        .read(&self.dir)
                        .and_then(|old| RELAY_CERT.replace(&self.dir, old.as_deref(), Some(&pem)));
                    status.send_replace(if saved.is_ok() {
                        Certificate::Loaded
                    } else {
                        Certificate::CacheError
                    });
                    retry = 60;
                    tokio::time::sleep(delay.max(Duration::from_secs(3600))).await;
                }
                Err(error) => {
                    status.send_replace(error);
                    tracing::warn!(
                        retry,
                        "Relay TLS renewal failed. See Relay status in bfg. Retrying."
                    );
                    tokio::time::sleep(Duration::from_secs(retry)).await;
                    retry = (retry * 4).min(3600);
                }
            }
        }
    }
}
