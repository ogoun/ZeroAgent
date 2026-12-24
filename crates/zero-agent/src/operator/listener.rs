//! The agent owns the listener. Short-lived commands and node processes never bind it.
use super::{Error, Result};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};
use tokio::{
    net::TcpListener,
    task::{AbortHandle, JoinHandle},
    time::Instant,
};

// Already deployed Operators may sleep 120 s after a failed connection.
// Share one grace period per live listener, never one per model request.
pub(super) const RECONNECT: Duration = Duration::from_secs(130);
static STARTS: Mutex<Vec<(PathBuf, Instant, AbortHandle)>> = Mutex::new(Vec::new());

// A past deadline distinguishes a live listener from a stopped one.
pub(super) fn startup_deadline(home: &Path) -> Option<Instant> {
    STARTS
        .lock()
        .ok()?
        .iter()
        .filter(|(dir, _, task)| dir == home && !task.is_finished())
        .map(|(_, until, _)| *until)
        .max()
}

pub(crate) struct Service {
    pub address: SocketAddr,
    pub worker: JoinHandle<()>,
}
impl Drop for Service {
    fn drop(&mut self) {
        self.worker.abort();
        if let Ok(mut starts) = STARTS.lock() {
            starts.retain(|(_, _, task)| task.id() != self.worker.id());
        }
    }
}

fn configured(value: Option<&str>) -> Result<Option<SocketAddr>> {
    match value {
        Some("off") => Ok(None),
        _ => value
            .unwrap_or("0.0.0.0:7744")
            .parse()
            .map(Some)
            .map_err(|_| Error::Offline),
    }
}

pub(crate) fn startup(home: &Path) -> (Option<Service>, Option<SocketAddr>) {
    let value = std::env::var_os("ZA_OPERATOR_LISTEN");
    let addr = match configured(value.as_ref().map(|s| s.to_str().unwrap_or(""))) {
        Ok(Some(addr)) => addr,
        Ok(None) => return (None, None),
        Err(_) => {
            crate::interactive::notice!(
                "Operator listener disabled. Set ZA_OPERATOR_LISTEN to IP:port or off.",
                "Приём Операторов отключён. Укажите в ZA_OPERATOR_LISTEN IP:порт или off."
            );
            return (None, None);
        }
    };
    match start(home, addr) {
        Ok(service) => (Some(service), None),
        Err(_) => {
            crate::interactive::notice!(
                "Operator listener unavailable on {addr}. Check the address and whether another bfg is listening.",
                "Приём Операторов на {addr} недоступен. Проверьте адрес и не занят ли порт другим bfg."
            );
            (None, Some(addr))
        }
    }
}

pub(crate) fn start(home: &Path, listen: SocketAddr) -> Result<Service> {
    if listen.ip().is_multicast() {
        return Err(Error::Offline);
    }
    let listener = std::net::TcpListener::bind(listen).map_err(|_| Error::Offline)?;
    listener.set_nonblocking(true).map_err(|_| Error::Offline)?;
    let address = listener.local_addr().map_err(|_| Error::Offline)?;
    let listener = TcpListener::from_std(listener).map_err(|_| Error::Offline)?;
    let dir = home.to_owned();
    let worker = tokio::spawn(async move {
        if super::serve(&dir, listener).await.is_err() {
            tracing::warn!(%address, "Operator listener stopped");
        }
    });
    if let Ok(mut starts) = STARTS.lock() {
        starts.push((
            home.to_owned(),
            Instant::now() + RECONNECT,
            worker.abort_handle(),
        ));
    }
    Ok(Service { address, worker })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn startup_never_falls_back_to_wildcard_for_an_explicit_setting() {
        assert_eq!(
            configured(None).unwrap(),
            Some("0.0.0.0:7744".parse().unwrap())
        );
        assert_eq!(configured(Some("off")).unwrap(), None);
        assert!(configured(Some("")).is_err());
        assert!(configured(Some("local")).is_err());
        assert_eq!(
            configured(Some("127.0.0.1:8000")).unwrap(),
            Some("127.0.0.1:8000".parse().unwrap())
        );
    }

    #[tokio::test]
    async fn port_conflict_does_not_replace_an_existing_listener() {
        let home = Path::new(".");
        let service = start(home, "127.0.0.1:0".parse().unwrap()).unwrap();
        let address = service.address;
        assert!(start(home, address).is_err());
        drop(service);
        tokio::task::yield_now().await;
        assert!(start(home, address).is_ok());
    }
}
