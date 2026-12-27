//! One port for the private agent connection, browser requests and TLS-ALPN-01.
use super::*;
use axum::Router;
use rustls::{
    ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};
use tokio::net::{TcpListener, TcpStream};

mod acme;
#[cfg(test)]
mod tests;

pub(super) fn identifier(raw: &str) -> io::Result<String> {
    let url = origin(raw).ok_or_else(err)?;
    if url.scheme() != "https" || url.port().is_some() {
        return Err(err());
    }
    let id = url.host_str().ok_or_else(err)?.trim_matches(['[', ']']);
    if let Ok(ip) = id.parse() {
        za_web::check_ip(ip).map_err(|_| err())?;
    } else if !id.contains('.')
        || id.len() > 253
        || id.split('.').any(|s| {
            s.is_empty()
                || s.len() > 63
                || s.starts_with('-')
                || s.ends_with('-')
                || !s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
        || [
            ".local",
            ".localhost",
            ".internal",
            ".lan",
            ".invalid",
            ".test",
            ".home.arpa",
        ]
        .iter()
        .any(|suffix| id.ends_with(suffix))
    {
        return Err(err());
    }
    Ok(id.into())
}

pub(super) fn server(
    certs: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> io::Result<Arc<ServerConfig>> {
    ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|_| err())?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map(Arc::new)
        .map_err(|_| err())
}

type Status = tokio::sync::watch::Sender<Certificate>;
pub(super) async fn run(
    tcp: TcpListener,
    cfg: &portal::Config,
    path: &Path,
    browser: Router,
    agents: Router,
    status: &Status,
) -> io::Result<()> {
    let private = cfg
        .channel
        .as_ref()
        .map(channel::Identity::server)
        .transpose()?;
    let mut site = Site {
        private,
        public: None,
        managed: None,
        browser,
        agents,
    };
    if cfg.auto_tls {
        let id = identifier(&cfg.origin)?;
        let home = path.canonicalize()?;
        let dir = za_core::paths::private_home_dir(home.parent().ok_or_else(err)?, "relay-tls")?;
        let config = acme::Config::production(id, dir);
        return site.automatic(tcp, config, status).await;
    }
    if let (Some(cert), Some(key)) = (&cfg.cert, &cfg.private_key) {
        let certs = CertificateDer::pem_file_iter(cert)
            .map_err(|_| err())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| err())?;
        site.public = Some(server(
            certs,
            PrivateKeyDer::from_pem_file(key).map_err(|_| err())?,
        )?);
    }
    if site.public.is_none() && site.private.is_none() {
        return axum::serve(tcp, site.browser).await;
    }
    site.listen(tcp).await
}

struct Site {
    private: Option<Arc<ServerConfig>>,
    public: Option<Arc<ServerConfig>>,
    managed: Option<Arc<acme::Live>>,
    browser: Router,
    agents: Router,
}
impl Site {
    async fn automatic(
        mut self,
        tcp: TcpListener,
        config: acme::Config,
        status: &Status,
    ) -> io::Result<()> {
        let live = Arc::new(acme::Live::default());
        self.managed = Some(live.clone());
        tokio::select! {
            result=self.listen(tcp)=>result,
            result=config.renew(&live,status)=>result,
        }
    }
    async fn listen(self, tcp: TcpListener) -> io::Result<()> {
        let site = Arc::new(self);
        let slots = Arc::new(tokio::sync::Semaphore::new(256));
        loop {
            let stream = match tcp.accept().await {
                Ok((stream, _)) => stream,
                // A peer may disconnect before accept completes, especially on
                // Windows. Keep the existing browser and agent links alive.
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionAborted
                            | io::ErrorKind::ConnectionReset
                            | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(e) => {
                    tracing::warn!(kind=?e.kind(), "Relay could not accept a connection. Retrying.");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    continue;
                }
            };
            let Ok(slot) = slots.clone().try_acquire_owned() else {
                continue;
            };
            let site = site.clone();
            tokio::spawn(async move {
                let _slot = slot;
                let _ = site.accept(stream).await;
            });
        }
    }
    async fn accept(&self, stream: TcpStream) -> io::Result<()> {
        let deadline = tokio::time::Instant::now() + HEARTBEAT;
        // Only a proxy installation speaks HTTP. An invalid TLS handshake
        // never falls back to HTTP, and a private link never serves web pages.
        if self.public.is_none() && self.managed.is_none() {
            let mut first = [0];
            if tokio::time::timeout_at(deadline, stream.peek(&mut first)).await?? == 0 {
                return Ok(());
            }
            if first[0] != 0x16 {
                http(stream, self.browser.clone()).await;
                return Ok(());
            }
        }
        let hello = tokio::time::timeout_at(
            deadline,
            tokio_rustls::LazyConfigAcceptor::new(rustls::server::Acceptor::default(), stream),
        )
        .await??;
        let (cfg, app) = if hello
            .client_hello()
            .alpn()
            .is_some_and(|p| p.eq([acme::ALPN]))
        {
            (
                self.managed
                    .as_ref()
                    .and_then(|live| live.challenge.lock().unwrap().clone()),
                None,
            )
        } else if self.private.is_some()
            && hello.client_hello().server_name() == Some(channel::NAME)
        {
            (self.private.clone(), Some(&self.agents))
        } else if let Some(live) = &self.managed {
            (live.public.lock().unwrap().clone(), Some(&self.browser))
        } else {
            (self.public.clone(), Some(&self.browser))
        };
        let tls =
            tokio::time::timeout_at(deadline, hello.into_stream(cfg.ok_or_else(err)?)).await??;
        if let Some(app) = app {
            http(tls, app.clone()).await
        }
        Ok(())
    }
}
async fn http<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static>(
    stream: S,
    router: Router,
) {
    let _ = hyper::server::conn::http1::Builder::new()
        .timer(hyper_util::rt::TokioTimer::new())
        .header_read_timeout(HEARTBEAT)
        .serve_connection(
            hyper_util::rt::TokioIo::new(stream),
            hyper_util::service::TowerToHyperService::new(router),
        )
        .with_upgrades()
        .await;
}
