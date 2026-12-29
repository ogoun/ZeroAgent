//! Trusted, self-hosted browser gateway. A UI initiates one outbound connection.
//! The service never receives an owner ticket or access to a local TCP port.
mod agent;
mod channel;
mod install;
mod listener;
mod portal;
mod registry;
use super::{
    App, Auth, Body, Code, Credential, HeaderMap, IntoResponse, Request, Response, Shared, State,
    TTL, same, single, token,
};
use axum::body::Bytes;
use futures_util::{SinkExt, StreamExt};
pub(crate) use portal::serve;
pub(super) use registry::diagnose;
pub(super) use registry::{Manager, manage, start};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io,
    net::SocketAddr,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

const LIMIT: usize = 16 * 1024 * 1024;
const MAX_IN_FLIGHT: usize = 64;
const HEARTBEAT: Duration = Duration::from_secs(15);
type Headers = Vec<(String, String)>;

#[derive(Serialize, Deserialize)]
enum Frame {
    Certificate(Certificate),
    Operator(String),
    Request {
        id: u64,
        path: String,
        post: bool,
        cookie: String,
        challenge: String,
        headers: Headers,
    },
    Response {
        id: u64,
        status: u16,
        headers: Headers,
    },
    Data(u64),
    End(u64),
    Cancel(u64),
}
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Certificate {
    Pending,
    Loaded,
    Retrying,
    CacheError,
}

impl Frame {
    fn pack(self, data: &[u8]) -> Bytes {
        let mut bytes = serde_json::to_vec(&self).expect("serializable frame");
        bytes.push(b'\n');
        bytes.extend_from_slice(data);
        bytes.into()
    }
    fn unpack(bytes: Bytes) -> Option<(Self, Bytes)> {
        let n = bytes.iter().take(16384).position(|b| *b == b'\n')?;
        Some((
            serde_json::from_slice(&bytes[..n]).ok()?,
            bytes.slice(n + 1..),
        ))
    }
}
// A per-installation pass admits only the specified relay alias, never a UI
// or a control socket. Revocation of the inner certificate blocks all RPCs.
fn pass(key: &str, alias: &str, nonce: &str) -> String {
    let key = blake3::derive_key("ZeroAgent Operator Relay admission v1", key.as_bytes());
    blake3::keyed_hash(&key, format!("{alias}/{nonce}").as_bytes())
        .to_hex()
        .to_string()
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(in crate::ui) struct Selection {
    id: String,
    origin: String,
}
pub(in crate::ui) use registry::{node_route, routes_for_nodes};

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 48
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
fn valid_key(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit())
}
fn origin(raw: &str) -> Option<url::Url> {
    let u = url::Url::parse(raw).ok()?;
    if u.origin().ascii_serialization() != raw || !u.has_host() {
        return None;
    }
    let local = matches!(u.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"));
    (u.scheme() == "https" || (u.scheme() == "http" && local)).then_some(u)
}
fn cookie_name(alias: &str, challenge: bool, secure: bool) -> String {
    format!(
        "{}za-{}-{alias}",
        if secure { "__Host-" } else { "" },
        if challenge { "code" } else { "access" }
    )
}
fn select_headers(map: &HeaderMap, keys: &[&str]) -> Headers {
    keys.iter()
        .filter_map(|&k| Some((k.into(), single(map, k)?.into())))
        .collect()
}
fn err() -> io::Error {
    io::Error::other("Invalid Relay configuration or connection")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accept_only_canonical_origins_and_keep_plain_http_local() {
        for url in [
            "https://agent.example",
            "https://relay.example:8443",
            "http://127.0.0.1:8080",
            "http://[::1]:8080",
        ] {
            assert!(origin(url).is_some(), "{url}");
        }
        for url in [
            "http://agent.example",
            "http://0.0.0.0",
            "http://localhost.example",
            "https://user@agent.example",
            "https://agent.example/a",
            "https://agent.example?agent=x",
            "https://agent.example#x",
            "file:///tmp",
        ] {
            assert!(origin(url).is_none(), "{url}");
        }
    }

    #[test]
    fn require_tls_or_explicit_proxy_for_published_service() {
        let mut cfg = portal::Config {
            listen: "0.0.0.0:8443".parse().unwrap(),
            origin: "https://relay.example".into(),
            key: token().unwrap(),
            cert: None,
            private_key: None,
            behind_proxy: false,
            auto_tls: false,
            channel: None,
        };
        assert!(cfg.validate().is_err());
        cfg.behind_proxy = true;
        cfg.validate().unwrap();
        cfg.cert = Some("chain.pem".into());
        assert!(cfg.validate().is_err());
        cfg.behind_proxy = false;
        assert!(cfg.validate().is_err());
        cfg.private_key = Some("key.pem".into());
        cfg.validate().unwrap();
        cfg.cert = None;
        cfg.private_key = None;
        cfg.origin = "http://localhost:8443".into();
        assert!(cfg.validate().is_err());
        cfg.listen = "127.0.0.1:8443".parse().unwrap();
        cfg.validate().unwrap();
        cfg.key.clear();
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn payload_is_binary_and_separate_from_bounded_metadata() {
        let payload = b"\n\0\xff\n{\"End\":3}";
        let (frame, bytes) = Frame::unpack(Frame::Data(7).pack(payload)).unwrap();
        assert!(matches!(frame, Frame::Data(7)));
        assert_eq!(&bytes[..], payload);
        assert!(Frame::unpack(Bytes::from_static(b"{}")).is_none());
        let mut invalid = vec![b' '; 16384];
        invalid.extend_from_slice(&Frame::End(7).pack(&[]));
        assert!(Frame::unpack(invalid.into()).is_none());
    }
}
