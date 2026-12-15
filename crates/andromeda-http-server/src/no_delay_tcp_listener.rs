//! A TCP listener whose accepted connections send each segment as soon as it
//! is written.
//!
//! Nagle's algorithm (IETF RFC 896, IETF RFC 1122 section 4.2.3.4) holds back
//! a segment smaller than a full one while an earlier small segment of the
//! connection is unacknowledged. A response body leaves in several writes,
//! and the last can end in such a segment; a peer that delays its
//! acknowledgements (IETF RFC 1122 section 4.2.3.2, commonly by 40 ms or more)
//! then holds the end of the response back by its delay. Every connection the
//! listener accepts has the algorithm turned off (`TCP_NODELAY`) as it is
//! accepted, before anything is read or written on it, so on a TLS listener
//! the handshake is sent unheld too.

use crate::accept_backoff::back_off_after;
use axum::serve::Listener;
use std::{
    io,
    net::SocketAddr,
    pin::Pin,
    task::{Context, Poll},
};
use tls_listener::{AsyncAccept, AsyncListener};
use tokio::net::{TcpListener, TcpStream};

/// A bound TCP socket whose accepted connections have Nagle's algorithm off.
#[derive(Debug)]
pub(crate) struct NoDelayTcpListener(TcpListener);

impl NoDelayTcpListener {
    /// Accept the connections of `listener` with Nagle's algorithm off.
    pub(crate) const fn new(listener: TcpListener) -> NoDelayTcpListener {
        NoDelayTcpListener(listener)
    }
}

/// `stream`, with Nagle's algorithm turned off. A socket that refuses the
/// option is served as it is: the option changes when segments leave, never
/// what they carry.
fn sent_unheld((stream, peer): (TcpStream, SocketAddr)) -> (TcpStream, SocketAddr) {
    if let Err(error) = stream.set_nodelay(true) {
        tracing::debug!(event = "tcp_nodelay_refused", peer = %peer, error = %error);
    }
    (stream, peer)
}

impl Listener for NoDelayTcpListener {
    type Io = TcpStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (TcpStream, SocketAddr) {
        loop {
            match self.0.accept().await {
                Ok(connection) => return sent_unheld(connection),
                Err(error) => back_off_after(error).await,
            }
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.local_addr()
    }
}

impl AsyncAccept for NoDelayTcpListener {
    type Connection = TcpStream;
    type Error = io::Error;
    type Address = SocketAddr;

    fn poll_accept(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<(TcpStream, SocketAddr)>> {
        self.0.poll_accept(cx).map_ok(sent_unheld)
    }
}

impl AsyncListener for NoDelayTcpListener {
    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.local_addr()
    }
}

#[cfg(test)]
mod tests {
    use crate::no_delay_tcp_listener::NoDelayTcpListener;
    use axum::serve::Listener;
    use tokio::net::{TcpListener, TcpStream};

    #[tokio::test]
    async fn an_accepted_connection_has_nagles_algorithm_off() {
        let mut listener = NoDelayTcpListener::new(TcpListener::bind("127.0.0.1:0").await.expect("a loopback port"));
        let address = Listener::local_addr(&listener).expect("the bound address");
        let client = TcpStream::connect(address).await.expect("the client connects");
        let (accepted, peer) = listener.accept().await;
        assert!(accepted.nodelay().expect("the option reads"));
        pretty_assertions::assert_eq!(peer, client.local_addr().expect("the client address"));
    }
}
