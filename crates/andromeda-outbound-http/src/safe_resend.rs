//! Sending a request of a safe method once more when the connection it went
//! out on closed before any answer began.
//!
//! A peer may close a persistent connection at any time, and a request written
//! onto a connection it has just closed gets no answer (IETF RFC 9112 section
//! 9.3.1). A request of a safe method asks for no change at the peer, so it is
//! sent once more, on another connection (IETF RFC 9110 section 9.2.2). Any
//! other request is sent once: the peer may have carried it out before the
//! connection closed, so its failure is the caller's to report.

use reqwest::{Client, Request, Response};
use std::{
    error::Error,
    io::{self, ErrorKind},
    iter::successors,
};

/// Send `request` on `client`, and a request of a safe method once more when
/// the connection it went out on closed before the answer began.
///
/// # Errors
///
/// Returns the error of the last attempt.
pub async fn execute(client: &Client, request: Request) -> Result<Response, reqwest::Error> {
    let again = if request.method().is_safe() { request.try_clone() } else { None };
    match (client.execute(request).await, again) {
        (Err(error), Some(again)) if closed_before_answer(&error) => client.execute(again).await,
        (outcome, _) => outcome,
    }
}

/// Whether `error` is a connection the peer closed, cleanly or with a reset,
/// after the request was written and before the answer began.
///
/// A connection that could not be made and a request that ran out of time are
/// failures of the peer itself, not of a connection it closed.
fn closed_before_answer(error: &reqwest::Error) -> bool {
    !error.is_connect()
        && !error.is_timeout()
        && successors(error.source(), |&cause| cause.source()).any(|cause| {
            cause.downcast_ref::<hyper::Error>().is_some_and(hyper::Error::is_incomplete_message)
                || cause
                    .downcast_ref::<io::Error>()
                    .is_some_and(|io| matches!(io.kind(), ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::BrokenPipe))
        })
}

#[cfg(test)]
mod tests {
    use crate::safe_resend::execute;
    use reqwest::{Client, Method};
    use std::{
        net::SocketAddr,
        sync::{
            Arc,
            Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
    };

    /// What the origin does with one request of a connection.
    #[derive(Debug, Clone, Copy)]
    enum Step {
        /// Answers `200 OK` and keeps the connection open.
        Answer,
        /// Closes the connection unanswered once the request is read.
        Close,
        /// Resets the connection unanswered once the request is read.
        Reset,
        /// Keeps the connection open and never answers.
        Hold,
    }

    /// What the origin saw: the connections it accepted and the method of each
    /// request it read, with the ordinal of the connection that carried it.
    #[derive(Debug, Default)]
    struct Seen {
        /// Connections accepted.
        connections: AtomicUsize,
        /// Every request read, as its connection's ordinal and its method.
        requests: Mutex<Vec<(usize, String)>>,
    }

    impl Seen {
        fn requests(&self) -> Vec<(usize, String)> {
            self.requests.lock().expect("an unpoisoned log").clone()
        }
    }

    /// An origin that takes each connection through the next script of
    /// `scripts`, one step per request, and stops accepting after the last.
    async fn origin(scripts: Vec<Vec<Step>>) -> (SocketAddr, Arc<Seen>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a free port");
        let address = listener.local_addr().expect("a bound address");
        let seen = Arc::new(Seen::default());
        let recording = Arc::clone(&seen);
        tokio::spawn(async move {
            for script in scripts {
                let Ok((stream, _peer)) = listener.accept().await else {
                    return;
                };
                let ordinal = recording.connections.fetch_add(1, Ordering::SeqCst) + 1;
                tokio::spawn(serve(stream, ordinal, script, Arc::clone(&recording)));
            }
        });
        (address, seen)
    }

    /// Takes one connection through `script`.
    async fn serve(mut stream: TcpStream, ordinal: usize, script: Vec<Step>, seen: Arc<Seen>) {
        for step in script {
            let Some(method) = read_head(&mut stream).await else {
                return;
            };
            seen.requests.lock().expect("an unpoisoned log").push((ordinal, method));
            match step {
                Step::Answer => {
                    let _written = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await;
                }
                Step::Close => return,
                Step::Reset => {
                    let _lingering = stream.set_zero_linger();
                    return;
                }
                Step::Hold => {
                    let mut rest = [0_u8; 1];
                    let _closed = stream.read(&mut rest).await;
                    return;
                }
            }
        }
    }

    /// The method of the next request on `stream`, read to the end of its
    /// header section; `None` once the client closes the connection.
    async fn read_head(stream: &mut TcpStream) -> Option<String> {
        let mut received = Vec::new();
        let mut buffer = [0_u8; 1024];
        while !received.windows(4).any(|window| window == b"\r\n\r\n") {
            let read = stream.read(&mut buffer).await.ok().filter(|read| *read > 0)?;
            received.extend_from_slice(&buffer[..read]);
        }
        let head = String::from_utf8(received).expect("a UTF-8 header section");
        head.split(' ').next().map(str::to_owned)
    }

    fn client() -> Client {
        Client::builder().timeout(Duration::from_secs(5)).build().expect("a buildable client")
    }

    async fn send(client: &Client, method: Method, address: SocketAddr) -> Result<u16, reqwest::Error> {
        let request = client.request(method, format!("http://{address}/")).build()?;
        execute(client, request).await.map(|response| response.status().as_u16())
    }

    fn sent(method: &str, connection: usize) -> (usize, String) {
        (connection, method.to_owned())
    }

    /// A read that meets a reused connection the peer closed, whether cleanly
    /// or with a reset, is answered on a second connection.
    #[tokio::test]
    async fn a_safe_request_whose_reused_connection_closes_unanswered_is_sent_once_more() {
        for (method, closing) in [(Method::GET, Step::Close), (Method::HEAD, Step::Close), (Method::GET, Step::Reset)] {
            let (address, seen) = origin(vec![vec![Step::Answer, closing], vec![Step::Answer]]).await;
            let client = client();

            let first = send(&client, Method::GET, address).await.expect("an answer");
            let second = send(&client, method.clone(), address).await.expect("an answer on the second connection");

            pretty_assertions::assert_eq!((first, second), (200, 200), "{method} {closing:?}");
            pretty_assertions::assert_eq!(
                seen.requests(),
                [sent("GET", 1), sent(method.as_str(), 1), sent(method.as_str(), 2)],
                "{method} {closing:?}"
            );
        }
    }

    /// A write that meets a reused connection the peer closed fails, and the
    /// peer never reads it a second time.
    #[tokio::test]
    async fn a_write_whose_reused_connection_closes_unanswered_is_sent_once() {
        for method in [Method::POST, Method::PATCH, Method::PUT, Method::DELETE] {
            let (address, seen) = origin(vec![vec![Step::Answer, Step::Close], vec![Step::Answer]]).await;
            let client = client();

            send(&client, Method::GET, address).await.expect("an answer");
            let written = send(&client, method.clone(), address).await;

            assert!(written.is_err(), "{method}: {written:?}");
            pretty_assertions::assert_eq!(seen.requests(), [sent("GET", 1), sent(method.as_str(), 1)], "{method}");
            pretty_assertions::assert_eq!(seen.connections.load(Ordering::SeqCst), 1, "{method}");
        }
    }

    /// The second connection closing unanswered as well ends the read: it is
    /// sent at most twice.
    #[tokio::test]
    async fn a_safe_request_is_sent_at_most_twice() {
        let (address, seen) = origin(vec![vec![Step::Answer, Step::Close], vec![Step::Close], vec![Step::Answer]]).await;
        let client = client();

        send(&client, Method::GET, address).await.expect("an answer");
        let read = send(&client, Method::GET, address).await;

        assert!(read.is_err(), "{read:?}");
        pretty_assertions::assert_eq!(seen.requests(), [sent("GET", 1), sent("GET", 1), sent("GET", 2)]);
        pretty_assertions::assert_eq!(seen.connections.load(Ordering::SeqCst), 2);
    }

    /// A peer that holds a read past its deadline is not asked again.
    #[tokio::test]
    async fn a_safe_request_that_runs_out_of_time_is_not_sent_again() {
        let (address, seen) = origin(vec![vec![Step::Hold], vec![Step::Answer]]).await;
        let client = client();
        let request = client
            .get(format!("http://{address}/"))
            .timeout(Duration::from_millis(200))
            .build()
            .expect("a buildable request");

        let read = execute(&client, request).await;

        assert!(read.as_ref().is_err_and(reqwest::Error::is_timeout), "{read:?}");
        pretty_assertions::assert_eq!(seen.requests(), [sent("GET", 1)]);
        pretty_assertions::assert_eq!(seen.connections.load(Ordering::SeqCst), 1);
    }
}
