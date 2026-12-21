//! Relay configuration and authentication. Never echo file contents or untrusted values.
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use subtle::ConstantTimeEq;
use tokio::io::AsyncReadExt;
use tokio_rustls::TlsAcceptor;

pub type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    #[serde(default = "default_address")]
    listen: SocketAddr,
    certificate: PathBuf,
    private_key: PathBuf,
    #[serde(default = "default_limit")]
    max_connections: usize,
    current_sha256: String,
    next_sha256: Option<String>,
}

fn default_address() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 443))
}
fn default_limit() -> usize {
    128
}

pub struct Settings {
    pub listen: SocketAddr,
    pub max_connections: usize,
    pub tls: TlsAcceptor,
    pub file: PathBuf,
}

pub fn generate() -> Result<(String, String)> {
    let mut random = [0u8; 32];
    getrandom::fill(&mut random).map_err(|_| "нет источника случайных чисел")?;
    let token: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let hash = format!("{:x}", Sha256::digest(token.as_bytes()));
    Ok((token, hash))
}

fn decode(text: &str) -> Result<[u8; 32]> {
    if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("нужен SHA-256 из 64 шестнадцатеричных цифр");
    }
    let mut bytes = [0u8; 32];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).map_err(|_| "неверный SHA-256")?;
    }
    Ok(bytes)
}

impl FileConfig {
    async fn read(path: &Path) -> Result<Self> {
        let file = tokio::fs::File::open(path)
            .await
            .map_err(|_| "конфигурация недоступна")?;
        let mut text = String::new();
        file.take(16385)
            .read_to_string(&mut text)
            .await
            .map_err(|_| "ошибка чтения конфигурации")?;
        if text.len() > 16384 {
            return Err("слишком большой файл конфигурации");
        }
        let cfg: Self = toml::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|_| "неверная конфигурация relay")?;
        if !(1..=4096).contains(&cfg.max_connections) {
            return Err("max_connections должен быть от 1 до 4096");
        }
        Ok(cfg)
    }

    fn hashes(&self) -> Result<[[u8; 32]; 2]> {
        let current = decode(&self.current_sha256)?;
        let next = self
            .next_sha256
            .as_deref()
            .map(decode)
            .transpose()?
            .unwrap_or(current);
        Ok([current, next])
    }
}

/// Read the rotation pair together on each new handshake. Invalid updates fail closed.
pub async fn authorized(file: &Path, token: &[u8]) -> bool {
    if token.len() != 64 || !token.iter().all(u8::is_ascii_hexdigit) {
        return false;
    }
    let Ok([current, next]) = FileConfig::read(file).await.and_then(|c| c.hashes()) else {
        return false;
    };
    let hash: [u8; 32] = Sha256::digest(token).into();
    bool::from(hash.ct_eq(&current) | hash.ct_eq(&next))
}

impl Settings {
    pub async fn load(path: &Path) -> Result<Self> {
        let file = tokio::fs::canonicalize(path)
            .await
            .map_err(|_| "конфигурация недоступна")?;
        let dir = file.parent().ok_or("нет каталога конфигурации")?;
        let cfg = FileConfig::read(&file).await?;
        cfg.hashes()?;
        let chain = CertificateDer::pem_file_iter(dir.join(cfg.certificate))
            .map_err(|_| "сертификат недоступен")?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|_| "ошибка PEM сертификата")?;
        let key = PrivateKeyDer::from_pem_file(dir.join(cfg.private_key))
            .map_err(|_| "закрытый ключ недоступен или имеет неверный формат")?;
        let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| "TLS 1.3 недоступен")?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(|_| "сертификат и ключ не подходят")?;
        tls.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Self {
            listen: cfg.listen,
            max_connections: cfg.max_connections,
            tls: TlsAcceptor::from(Arc::new(tls)),
            file,
        })
    }
}
