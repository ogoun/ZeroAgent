use super::super::settings::response;
use super::*;
use serde_json::json;
use za_operator::install::{Failure, Login, relay};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Setup {
    #[serde(default)]
    url: String,
    alias: String,
    listen: SocketAddr,
    behind_proxy: bool,
}
fn fail(e: Failure) -> Response {
    let code = match e {
        Failure::Platform => "platform",
        Failure::Auth | Failure::Key => "auth",
        Failure::Directory => "directory",
        Failure::Autostart => "boot",
        Failure::Timeout => "timeout",
        Failure::Transfer | Failure::Sftp => "transfer",
        _ => "ssh",
    };
    response(json!({"error":code}))
}
pub(super) async fn preview(app: &App, address: SocketAddr) -> Result<Response, Code> {
    let fingerprint = match relay::inspect(address).await {
        Ok(f) => f,
        Err(e) => return Ok(fail(e)),
    };
    let known = crate::operator::ssh_key(&app.relay.home, address, &fingerprint, false)
        .map_err(|_| Code::CONFLICT)?;
    Ok(response(json!({"fingerprint":fingerprint,"known":known})))
}
fn pin(app: &App, login: &Login) -> Result<(), Code> {
    crate::operator::ssh_key(&app.relay.home, login.address(), login.fingerprint(), true)
        .map_err(|_| Code::CONFLICT)?;
    Ok(())
}
pub(super) async fn deploy(app: &Shared, setup: Setup, login: Login) -> Result<Response, Code> {
    let _guard = app
        .relay
        .installing
        .try_lock()
        .map_err(|_| Code::CONFLICT)?;
    let address = login.address();
    let (identity, channel) =
        channel::provision(address, setup.listen).map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
    let cfg = portal::Config {
        key: token().map_err(|_| Code::INTERNAL_SERVER_ERROR)?,
        origin: if setup.behind_proxy {
            String::new()
        } else {
            setup.url
        },
        listen: setup.listen,
        cert: None,
        private_key: None,
        auto_tls: !setup.behind_proxy,
        channel: Some(identity),
        behind_proxy: setup.behind_proxy,
    };
    if cfg.validate().is_err() {
        return Ok(response(
            json!({"error":if setup.behind_proxy {"listen"} else {"public"}}),
        ));
    }
    if !valid_name(&setup.alias) {
        return Err(Code::BAD_REQUEST);
    }
    pin(app, &login)?;
    // Save before transfer. A lost SSH acknowledgement must not orphan the service.
    let id = registry::add(
        app,
        cfg.origin.clone(),
        setup.alias,
        cfg.key.clone(),
        Some(address),
        Some(channel),
    )?;
    let data = zeroize::Zeroizing::new(serde_json::to_vec(&cfg).map_err(|_| Code::BAD_REQUEST)?);
    if let Err(e) = relay::deploy(login, &data).await {
        if !matches!(e, Failure::Autostart | Failure::Timeout) {
            registry::revoke(app, &id, None, true)?;
        }
        return Ok(fail(e));
    }
    Ok(response(json!({"installed":true})))
}
pub(super) async fn upgrade(app: &Shared, id: &str, login: Login) -> Result<Response, Code> {
    let guard = app
        .relay
        .installing
        .clone()
        .try_lock_owned()
        .map_err(|_| Code::CONFLICT)?;
    let target = registry::target(app, id)?;
    if target.ssh != Some(login.address()) {
        return Err(Code::CONFLICT);
    }
    pin(app, &login)?;
    // The local UI may disconnect while the SSH job replaces the daemon.
    let result = tokio::spawn(async move {
        let _guard = guard;
        relay::upgrade(login, &target.key).await
    })
    .await
    .map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
    if let Err(e) = result {
        return Ok(fail(e));
    }
    Ok(response(json!({"upgraded":true})))
}
pub(super) async fn uninstall(app: &Shared, id: &str, login: Login) -> Result<Response, Code> {
    let _guard = app
        .relay
        .installing
        .try_lock()
        .map_err(|_| Code::CONFLICT)?;
    let target = registry::target(app, id)?;
    if target.ssh != Some(login.address()) {
        return Err(Code::CONFLICT);
    }
    pin(app, &login)?;
    if let Err(e) = relay::uninstall(login, &target.key).await {
        return Ok(fail(e));
    }
    registry::revoke(app, id, None, true)?;
    Ok(response(json!({"uninstalled":true})))
}
