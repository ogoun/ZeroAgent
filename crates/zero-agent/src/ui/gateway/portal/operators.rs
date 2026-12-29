//! An authenticated Operator request and an authenticated return socket meet
//! only on the current Agent connection. No hostname or port is forwarded.
use super::*;

struct Join(Arc<Link>, String);
impl Drop for Join {
    fn drop(&mut self) {
        self.0.joins.lock().unwrap().remove(&self.1);
    }
}
fn auth(headers: &HeaderMap) -> Result<(&str, &str), Code> {
    if headers.contains_key("origin") {
        return Err(Code::FORBIDDEN);
    }
    let alias = single(headers, "x-bfg-agent")
        .filter(|s| valid_name(s))
        .ok_or(Code::FORBIDDEN)?;
    let value = single(headers, "authorization")
        .and_then(|s| s.strip_prefix("Bearer "))
        .ok_or(Code::FORBIDDEN)?;
    Ok((alias, value))
}
fn link(hub: &Hub, alias: &str) -> Result<Arc<Link>, Code> {
    hub.agents
        .lock()
        .unwrap()
        .get(alias)
        .filter(|l| l.operators)
        .cloned()
        .ok_or(Code::SERVICE_UNAVAILABLE)
}
pub(super) async fn accept(
    State(hub): State<Hub>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, Code> {
    let (alias, key) = auth(&headers)?;
    if !same(key, &hub.cfg.key) {
        return Err(Code::FORBIDDEN);
    }
    let id = single(&headers, "x-bfg-return")
        .filter(|s| valid_key(s))
        .ok_or(Code::BAD_REQUEST)?;
    let tx = link(&hub, alias)?
        .joins
        .lock()
        .unwrap()
        .remove(id)
        .ok_or(Code::NOT_FOUND)?;
    Ok(ws
        .max_message_size(65536)
        .max_frame_size(65536)
        .on_upgrade(move |ws| async move {
            let _ = tx.send(ws);
        }))
}
pub(super) async fn node(
    State(hub): State<Hub>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, Code> {
    let (alias, raw) = auth(&headers)?;
    let (nonce, mac) = raw.split_once('.').ok_or(Code::FORBIDDEN)?;
    if !valid_key(nonce) || !same(mac, &pass(&hub.cfg.key, alias, nonce)) {
        return Err(Code::FORBIDDEN);
    }
    let link = link(&hub, alias)?;
    let id = token().map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let pending = Join(link.clone(), id.clone());
    {
        let mut joins = link.joins.lock().unwrap();
        if joins.len() >= MAX_IN_FLIGHT {
            return Err(Code::TOO_MANY_REQUESTS);
        }
        joins.insert(id.clone(), tx);
    }
    link.send
        .try_send(Frame::Operator(id).pack(&[]))
        .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
    let agent = tokio::time::timeout(Duration::from_secs(10), rx)
        .await
        .map_err(|_| Code::GATEWAY_TIMEOUT)?
        .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
    drop(pending);
    Ok(ws
        .max_message_size(65536)
        .max_frame_size(65536)
        .on_upgrade(move |ws| pipe(ws, agent)))
}
async fn pipe(node: WebSocket, agent: WebSocket) {
    let (mut nout, mut nin) = node.split();
    let (mut aout, mut ain) = agent.split();
    let upstream = async {
        while let Some(Ok(Message::Binary(data))) = nin.next().await {
            if aout.send(Message::Binary(data)).await.is_err() {
                break;
            }
        }
    };
    let downstream = async {
        while let Some(Ok(Message::Binary(data))) = ain.next().await {
            if nout.send(Message::Binary(data)).await.is_err() {
                break;
            }
        }
    };
    tokio::select! {_=upstream=>{},_=downstream=>{},_=tokio::time::sleep(Duration::from_secs(600))=>{}}
}
