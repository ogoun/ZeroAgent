use super::super::settings::response;
use super::*;
use serde_json::json;
use za_operator::install::{Failure, Login, relay};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Setup {
    url: String,
    alias: String,
    listen: SocketAddr,
    behind_proxy: bool,
    cert: Option<String>,
    private_key: Option<String>,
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
    let cfg = portal::Config {
        key: token().map_err(|_| Code::INTERNAL_SERVER_ERROR)?,
        origin: setup.url.clone(),
        listen: setup.listen,
        cert: setup.cert,
        private_key: setup.private_key,
        behind_proxy: setup.behind_proxy,
    };
    cfg.validate().map_err(|_| Code::BAD_REQUEST)?;
    if !valid_name(&setup.alias) {
        return Err(Code::BAD_REQUEST);
    }
    pin(app, &login)?;
    // Save before transfer. A lost SSH acknowledgement must not orphan the service.
    let id = registry::add(app, setup.url, setup.alias, cfg.key.clone(), Some(address))?;
    let data = zeroize::Zeroizing::new(serde_json::to_vec(&cfg).map_err(|_| Code::BAD_REQUEST)?);
    if let Err(e) = relay::deploy(login, &data).await {
        if !matches!(e, Failure::Autostart | Failure::Timeout) {
            registry::revoke(app, &id, None, true)?;
        }
        return Ok(fail(e));
    }
    Ok(response(json!({"installed":true})))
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
