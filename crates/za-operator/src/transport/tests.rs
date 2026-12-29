use super::*;
use tokio::net::{TcpListener, TcpStream};

async fn accept(
    socket: TcpStream,
    controller: &Identity,
    pins: &[&[u8]],
) -> Result<(Channel, Vec<u8>)> {
    let pins: Vec<_> = pins.iter().map(|p| p.to_vec()).collect();
    let registered: Arc<Registered> = Arc::new(move |peer| pins.iter().any(|p| p == peer));
    let acceptor = server(controller, registered.clone())?;
    Channel::accept(socket, &acceptor, &registered).await
}

async fn sockets() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let (a, b) = tokio::join!(
        listener.accept(),
        TcpStream::connect(listener.local_addr().unwrap())
    );
    (a.unwrap().0, b.unwrap())
}

#[tokio::test]
async fn mutual_tls_framing_and_pins() {
    let host = Identity::new().unwrap();
    let worker = Identity::new().unwrap();
    let (a, b) = sockets().await;
    let peers = [worker.cert.as_slice()];
    let (server, client) = tokio::join!(
        accept(a, &host, &peers),
        Channel::connect(b, &worker, &host.cert)
    );
    let (mut server, peer) = server.unwrap();
    let mut client = client.unwrap();
    assert_eq!(peer, worker.cert);
    let unrelated = Identity::new().unwrap();
    assert_eq!(
        verify(server.0.get_ref().1, |peer| peer == unrelated.cert),
        Err(Error::Untrusted)
    );
    client.send(&"ready").await.unwrap();
    assert_eq!(server.recv::<String>().await.unwrap(), "ready");
    server.send(&42).await.unwrap();
    assert_eq!(client.recv::<u8>().await.unwrap(), 42);
    assert_eq!(client.send(&"x".repeat(LIMIT)).await, Err(Error::Protocol));
    client.0.write_u32(u32::MAX).await.unwrap();
    client.0.flush().await.unwrap();
    assert_eq!(server.recv::<u32>().await, Err(Error::Protocol));
}

#[tokio::test]
async fn foreign_peer_on_either_side_fails() {
    let host = Identity::new().unwrap();
    let worker = Identity::new().unwrap();
    let other = Identity::new().unwrap();
    let (a, b) = sockets().await;
    let peers = [worker.cert.as_slice()];
    let (server, _) = tokio::join!(
        accept(a, &host, &peers),
        Channel::connect(b, &other, &host.cert)
    );
    assert!(matches!(server, Err(Error::Untrusted)));
    let (a, b) = sockets().await;
    let (server, client) = tokio::join!(
        accept(a, &other, &peers),
        Channel::connect(b, &worker, &host.cert)
    );
    assert!(server.is_err());
    assert!(matches!(client, Err(Error::Untrusted)));
    let (a, b) = sockets().await;
    let (server, _) = tokio::join!(
        accept(a, &host, &[]),
        Channel::connect(b, &worker, &host.cert)
    );
    assert!(matches!(server, Err(Error::Untrusted)));
}

#[tokio::test]
async fn no_classical_fallback() {
    let host = Identity::new().unwrap();
    let worker = Identity::new().unwrap();
    let (a, b) = sockets().await;
    let peers = [worker.cert.as_slice()];
    let mut classic = rustls::crypto::ring::default_provider();
    classic.kx_groups = vec![rustls::crypto::ring::kx_group::X25519];
    let dial = client(&worker, &host.cert, Arc::new(classic)).unwrap();
    let (server, client) = tokio::join!(
        accept(a, &host, &peers),
        dial.connect(ServerName::try_from(DOMAIN).unwrap(), b)
    );
    assert!(matches!(server, Err(Error::Untrusted)));
    assert!(client.is_err());
}
