//! Private, authenticated agent link independent of the public browser route.
//! SSH provisions one server identity. Only its public certificate and socket
//! travel with an invitation. No SSH login or service management rights follow it.
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};

pub(super) const NAME: &str = "relay.bfg.invalid";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Identity {
    cert: String,
    secret: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Channel {
    pub address: SocketAddr,
    cert: String,
}

pub(super) fn provision(ssh: SocketAddr, listen: SocketAddr) -> io::Result<(Identity, Channel)> {
    let address = if listen.ip().is_unspecified() {
        SocketAddr::new(ssh.ip(), listen.port())
    } else {
        listen
    };
    let pair = rcgen::generate_simple_self_signed(vec![NAME.to_owned()]).map_err(|_| err())?;
    let cert = B64.encode(pair.cert.der());
    Ok((
        Identity {
            cert: cert.clone(),
            secret: B64.encode(pair.signing_key.serialize_der()),
        },
        Channel { address, cert },
    ))
}

impl Identity {
    pub fn server(&self) -> io::Result<Arc<rustls::ServerConfig>> {
        let cert = B64.decode(&self.cert).map_err(|_| err())?;
        let key = B64.decode(&self.secret).map_err(|_| err())?;
        listener::server(vec![cert.into()], PrivatePkcs8KeyDer::from(key).into())
    }
}

impl Channel {
    pub fn roots(&self) -> io::Result<rustls::RootCertStore> {
        let mut roots = rustls::RootCertStore::empty();
        let der = B64.decode(&self.cert).map_err(|_| err())?;
        roots.add(CertificateDer::from(der)).map_err(|_| err())?;
        Ok(roots)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Invitation {
    pub url: String,
    pub key: String,
    pub channel: Channel,
}
impl Invitation {
    pub fn encode(self) -> Result<String, Code> {
        let data = serde_json::to_vec(&self).map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
        Ok(format!("bfg1.{}", B64.encode(data)))
    }
    pub fn decode(value: &str) -> Result<Self, Code> {
        let raw = value
            .strip_prefix("bfg1.")
            .filter(|s| s.len() <= 8192)
            .ok_or(Code::BAD_REQUEST)?;
        let data = B64.decode(raw).map_err(|_| Code::BAD_REQUEST)?;
        let invite: Self = serde_json::from_slice(&data).map_err(|_| Code::BAD_REQUEST)?;
        invite.channel.roots().map_err(|_| Code::BAD_REQUEST)?;
        Ok(invite)
    }
}
