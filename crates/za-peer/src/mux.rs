//! Потоки yamux под одним WSS. Relay заменяет адрес назначения именем отправителя.
use super::{Failure, LIMIT, valid_name};
use std::{future::poll_fn, task::Poll};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream},
    sync::{mpsc, oneshot},
    task::JoinSet,
    time::timeout,
};
use tokio_util::compat::{Compat, FuturesAsyncReadCompatExt, TokioAsyncReadCompatExt};

pub type Stream = Compat<yamux::Stream>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Channel {
    Control = 1,
    Events,
    Rpc,
    Terminal,
    Files,
    Tasks,
    Resources,
}

impl Channel {
    fn parse(value: u8) -> Result<Self, Failure> {
        use Channel::*;
        match value {
            1 => Ok(Control),
            2 => Ok(Events),
            3 => Ok(Rpc),
            4 => Ok(Terminal),
            5 => Ok(Files),
            6 => Ok(Tasks),
            7 => Ok(Resources),
            _ => Err(Failure::Protocol),
        }
    }
}

pub struct Incoming {
    pub peer: String,
    pub channel: Channel,
    pub stream: Stream,
}

impl Incoming {
    async fn read(mut stream: Stream) -> Result<Self, Failure> {
        let mut bytes = [0u8; 48];
        let channel = Channel::parse(stream.read_u8().await.map_err(|_| Failure::Connection)?)?;
        let n = stream.read_u8().await.map_err(|_| Failure::Connection)? as usize;
        let name = bytes.get_mut(..n).ok_or(Failure::Protocol)?;
        stream
            .read_exact(name)
            .await
            .map_err(|_| Failure::Connection)?;
        let peer = std::str::from_utf8(name).map_err(|_| Failure::Protocol)?;
        if !valid_name(peer) {
            return Err(Failure::Protocol);
        }
        Ok(Self {
            peer: peer.to_owned(),
            channel,
            stream,
        })
    }
}

pub trait PeerTransport {
    fn open(
        &self,
        target: &str,
        channel: Channel,
    ) -> impl Future<Output = Result<Stream, Failure>> + Send;
}

type Ticket = oneshot::Sender<Stream>;
#[derive(Clone)]
pub struct Sender {
    priority: mpsc::Sender<Ticket>,
    queue: mpsc::Sender<Ticket>,
    server: bool,
}

impl PeerTransport for Sender {
    async fn open(&self, target: &str, channel: Channel) -> Result<Stream, Failure> {
        if !valid_name(target) {
            return Err(Failure::Address);
        }
        timeout(LIMIT, async {
            let (tx, rx) = oneshot::channel();
            let sender = if channel == Channel::Control {
                &self.priority
            } else {
                &self.queue
            };
            sender.try_send(tx).map_err(|_| Failure::Busy)?;
            let mut stream = rx.await.map_err(|_| Failure::Connection)?;
            let mut header = Vec::with_capacity(target.len() + 2);
            header.extend_from_slice(&[channel as u8, target.len() as u8]);
            header.extend_from_slice(target.as_bytes());
            stream
                .write_all(&header)
                .await
                .map_err(|_| Failure::Connection)?;
            stream.flush().await.map_err(|_| Failure::Connection)?;
            if !self.server {
                match stream.read_u8().await.map_err(|_| Failure::Connection)? {
                    1 => {}
                    0 => return Err(Failure::Offline),
                    _ => return Err(Failure::Protocol),
                }
            }
            Ok(stream)
        })
        .await
        .map_err(|_| Failure::Connection)?
    }
}

pub struct Tunnel {
    sender: Sender,
    incoming: mpsc::Receiver<Incoming>,
    jobs: JoinSet<()>,
}

impl Tunnel {
    /// Возвращённая половина duplex переносит только байты yamux.
    pub fn pair(server: bool) -> (Self, DuplexStream) {
        let (socket, wire) = tokio::io::duplex(32 * 1024);
        let mode = if server {
            yamux::Mode::Server
        } else {
            yamux::Mode::Client
        };
        let mut cfg = yamux::Config::default();
        cfg.set_max_num_streams(32)
            .set_max_connection_receive_window(Some(8 * 1024 * 1024))
            .set_split_send_size(8192)
            .set_read_after_close(false);
        let mut conn = yamux::Connection::new(socket.compat(), cfg, mode);
        let (out, incoming) = mpsc::channel(32);
        let (priority, mut urgent) = mpsc::channel(4);
        let (queue, mut regular) = mpsc::channel(24);
        let sender = Sender {
            priority,
            queue,
            server,
        };
        let mut jobs = JoinSet::new();
        jobs.spawn(async move {
            let mut current: Option<Ticket> = None;
            let mut pending = JoinSet::new();
            while let Some(stream) = poll_fn(|cx| {
                while pending.poll_join_next(cx).is_ready() && !pending.is_empty() {}
                if current.is_none() {
                    match urgent.poll_recv(cx) {
                        Poll::Ready(value) => current = value,
                        Poll::Pending => {
                            if let Poll::Ready(value) = regular.poll_recv(cx) {
                                current = value
                            }
                        }
                    }
                }
                if current.is_some() {
                    match conn.poll_new_outbound(cx) {
                        Poll::Ready(Ok(stream)) => {
                            if let Some(reply) = current.take() {
                                let _ = reply.send(stream.compat());
                            }
                            cx.waker().wake_by_ref();
                        }
                        Poll::Ready(Err(_)) => return Poll::Ready(None),
                        Poll::Pending => {}
                    }
                }
                match conn.poll_next_inbound(cx) {
                    Poll::Ready(Some(Ok(stream))) => Poll::Ready(Some(stream.compat())),
                    Poll::Ready(_) => Poll::Ready(None),
                    Poll::Pending => Poll::Pending,
                }
            })
            .await
            {
                if pending.len() >= 32 {
                    break;
                }
                let out = out.clone();
                pending.spawn(async move {
                    if let Ok(Ok(incoming)) = timeout(LIMIT, Incoming::read(stream)).await {
                        let _ = out.try_send(incoming);
                    }
                });
            }
        });
        (
            Self {
                sender,
                incoming,
                jobs,
            },
            wire,
        )
    }

    pub fn sender(&self) -> Sender {
        self.sender.clone()
    }

    pub fn attach(&mut self, job: impl Future<Output = ()> + Send + 'static) {
        self.jobs.spawn(job);
    }

    pub async fn accept(&mut self) -> Result<Incoming, Failure> {
        tokio::select! {
            _=self.jobs.join_next()=>Err(Failure::Connection),
            item=self.incoming.recv()=>item.ok_or(Failure::Connection),
        }
    }
}
