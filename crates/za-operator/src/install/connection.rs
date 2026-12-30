//! Never send login data during the host-key preview. Recheck both the key
//! and the return address on the authenticated connection.
use super::{Failure, Result};
use russh::{
    client,
    keys::{Algorithm, HashAlg, PublicKeyOrCertificate},
};
use std::{
    net::SocketAddr,
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::net::TcpStream;

pub(super) enum Host {
    Preview(Arc<OnceLock<String>>),
    Approved(String),
}
impl client::Handler for Host {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> std::result::Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            return Ok(false);
        };
        if key.algorithm() != Algorithm::Ed25519 {
            return Ok(false);
        }
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        Ok(match self {
            Self::Preview(slot) => {
                let _ = slot.set(fingerprint);
                false
            }
            Self::Approved(expected) => *expected == fingerprint,
        })
    }
}

fn config() -> Arc<client::Config> {
    Arc::new(client::Config {
        preferred: russh::Preferred {
            key: vec![Algorithm::Ed25519].into(),
            ..Default::default()
        },
        // A replacement may silently wait 30s for the first check-in, then
        // roll back. Keep the channel open for the final boot diagnostic.
        // The overall upload/join deadline still applies to responsive peers.
        keepalive_interval: Some(Duration::from_secs(10)),
        inactivity_timeout: Some(Duration::from_secs(30)),
        ..Default::default()
    })
}

fn callback(listen: SocketAddr, peer: SocketAddr, local: SocketAddr) -> Result<SocketAddr> {
    let mut agent = listen;
    if agent.ip().is_unspecified() {
        if agent.is_ipv4() != local.is_ipv4() {
            return Err(Failure::Address);
        }
        agent.set_ip(local.ip());
    }
    if agent.port() == 0
        || agent.ip().is_unspecified()
        || agent.ip().is_multicast()
        || agent.ip().is_loopback() && !peer.ip().is_loopback()
    {
        return Err(Failure::Address);
    }
    Ok(agent)
}

async fn socket(address: SocketAddr, listen: SocketAddr) -> Result<(TcpStream, SocketAddr)> {
    if address.port() == 0 || address.ip().is_unspecified() || address.ip().is_multicast() {
        return Err(Failure::Input);
    }
    if listen.ip().is_loopback() && !address.ip().is_loopback() {
        return Err(Failure::Address);
    }
    let stream = TcpStream::connect(address)
        .await
        .map_err(|_| Failure::Connect)?;
    let local = stream.local_addr().map_err(|_| Failure::Address)?;
    Ok((stream, callback(listen, address, local)?))
}

pub async fn preview(address: SocketAddr, listen: SocketAddr) -> Result<(SocketAddr, String)> {
    tokio::time::timeout(Duration::from_secs(12), async {
        let (stream, agent) = socket(address, listen).await?;
        let key = Arc::new(OnceLock::new());
        // Deliberately reject the key. Even a fresh host cannot reach authentication.
        let _ = client::connect_stream(config(), stream, Host::Preview(key.clone())).await;
        Ok((agent, key.get().ok_or(Failure::Connect)?.clone()))
    })
    .await
    .map_err(|_| Failure::Timeout)?
}

pub(super) async fn verified(
    address: SocketAddr,
    listen: SocketAddr,
    expected: SocketAddr,
    pin: String,
) -> Result<client::Handle<Host>> {
    let (stream, agent) = socket(address, listen).await?;
    if agent != expected {
        return Err(Failure::Address);
    }
    client::connect_stream(config(), stream, Host::Approved(pin))
        .await
        .map_err(|_| Failure::Connect)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn addr(s: &str) -> SocketAddr {
        s.parse().unwrap()
    }
    #[test]
    fn wildcard_uses_actual_egress_ip_but_listener_port() {
        let peer = addr("192.0.2.10:22");
        let local = addr("192.0.2.8:53000");
        assert_eq!(
            callback(addr("0.0.0.0:7744"), peer, local).unwrap(),
            addr("192.0.2.8:7744")
        );
        assert_eq!(
            callback(addr("192.0.2.7:7788"), peer, local).unwrap(),
            addr("192.0.2.7:7788")
        );
        assert!(callback(addr("127.0.0.1:7744"), peer, local).is_err());
        assert!(callback(addr("0.0.0.0:7744"), peer, addr("127.0.0.1:1300")).is_err());
        assert!(callback(addr("0.0.0.0:0"), peer, local).is_err());
        assert!(callback(addr("[::]:7744"), peer, local).is_err());
        assert_eq!(
            callback(
                addr("[::]:7744"),
                addr("[2001:db8::1]:22"),
                addr("[2001:db8::2]:65535")
            )
            .unwrap(),
            addr("[2001:db8::2]:7744")
        );
    }
}
