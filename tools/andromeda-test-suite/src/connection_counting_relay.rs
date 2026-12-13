//! A relay of one test before a broker of the stack that counts the connections a broker opens to it and notes which
//! connection carried each request, for a test whose subject is how the broker holds its connections to a context
//! source.
//!
//! A test registers the relay in place of the broker behind it, as with a recording relay, and the relay hands every
//! request on and the answer back the same way, leaving out the fields that describe one connection (IETF RFC 9110
//! section 7.6.1). It speaks HTTP/1.1 over its own sockets, so it alone decides when a connection to it ends: it keeps
//! the connection open for the next request (IETF RFC 9112 section 9.3), unless its [`ConnectionEnd`] ends it sooner.
//! A request body is read by its `Content-Length`, and an answer goes back with a `Content-Length` of its own. A
//! request it cannot hand on is answered 502 Bad Gateway (IETF RFC 9110 section 15.6.3).
//!
//! As with a context source, a dropped relay releases its port, so a relay lives as long as every registration that
//! names it.

use crate::{
    broker_role::BrokerRole,
    callback_server::{CallbackError, listen},
    config::SuiteConfig,
    end_to_end_fields::end_to_end,
    recording_relay::RelayError,
};
use bytes::Bytes;
use http::{
    HeaderMap,
    HeaderName,
    HeaderValue,
    Method,
    StatusCode,
    header::{CONNECTION, CONTENT_LENGTH},
};
use httparse::{EMPTY_HEADER, Status};
use reqwest::{Client, redirect::Policy};
use std::{
    mem,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Mutex,
    task::{JoinHandle, JoinSet},
    time::timeout,
};
use url::Url;

/// The most header fields one request may carry.
const MAX_FIELDS: usize = 64;

/// When the relay ends a connection the sending broker keeps open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionEnd {
    /// Never: the connection stays open until the sending broker closes it.
    Kept,
    /// Once the connection has carried no request for this long after an answer, as a source whose keep-alive timeout
    /// is that short does.
    Idle(Duration),
    /// When the connection's second request arrives: the relay reads it and closes the connection without handing it
    /// on or answering, as a source does whose keep-alive timer fires as the request arrives (IETF RFC 9112 section
    /// 9.3.1).
    OnReuse,
}

/// A request the relay read.
#[derive(Debug, Clone)]
pub struct Arrival {
    /// The connection that carried it, numbered from 1 in the order the relay accepted them.
    pub connection: usize,
    /// The method.
    pub method: Method,
    /// The request target, a path with its query.
    pub target: String,
    /// The header fields.
    pub headers: HeaderMap,
}

impl Arrival {
    /// The options of the request's `Connection` fields (IETF RFC 9110 section 7.6.1), in lowercase and in order: empty
    /// for a request that keeps its connection, `close` for one that asks the receiver to close it after the answer.
    #[must_use]
    pub fn connection_options(&self) -> Vec<String> {
        self.headers
            .get_all(CONNECTION)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(','))
            .map(|option| option.trim().to_ascii_lowercase())
            .filter(|option| !option.is_empty())
            .collect()
    }
}

/// What the start of a connection's buffered bytes holds.
#[derive(Debug)]
enum Head {
    /// The start of a request head, which what the connection delivers next completes.
    Incomplete,
    /// A whole request head.
    Complete {
        /// How many bytes the head takes, its empty line included.
        length: usize,
        /// The method.
        method: Method,
        /// The request target, a path with its query.
        target: String,
        /// The header fields.
        headers: HeaderMap,
    },
    /// Something that is not an HTTP/1.1 request head.
    Malformed,
}

/// A request read whole, before it is handed on.
#[derive(Debug)]
struct Received {
    /// The method.
    method: Method,
    /// The request target, a path with its query.
    target: String,
    /// The header fields.
    headers: HeaderMap,
    /// The body, as many bytes as its `Content-Length` says.
    body: Bytes,
}

/// What every connection of a relay shares.
#[derive(Debug)]
struct Relaying {
    /// The URL the brokers reach the relay by, ending in `/`.
    endpoint: Url,
    /// The root of the broker behind the relay, as the test process reaches it.
    behind: &'static Url,
    /// The client handing requests on; it follows no redirect, so the sender sees the answer of the broker behind.
    client: Client,
    /// When the relay ends a connection.
    end: ConnectionEnd,
    /// How many connections the relay accepted.
    accepted: AtomicUsize,
    /// Every request the relay read, in arrival order, those it never handed on included.
    journal: Mutex<Vec<Arrival>>,
}

impl Relaying {
    /// The answer of the broker behind the relay to `request`, written whole, or 502 Bad Gateway when the request
    /// cannot be handed on.
    async fn hand_on(&self, request: Received) -> Vec<u8> {
        let Ok(onward) = self.behind.join(&request.target) else {
            return written(StatusCode::BAD_GATEWAY, &HeaderMap::new(), &[]);
        };
        let handed_on = self
            .client
            .request(request.method, onward)
            .headers(end_to_end(request.headers))
            .body(request.body)
            .send()
            .await;
        let Ok(mut answered) = handed_on else {
            return written(StatusCode::BAD_GATEWAY, &HeaderMap::new(), &[]);
        };
        let status = answered.status();
        let headers = end_to_end(mem::take(answered.headers_mut()));
        match answered.bytes().await {
            Ok(content) => written(status, &headers, &content),
            Err(_) => written(StatusCode::BAD_GATEWAY, &HeaderMap::new(), &[]),
        }
    }
}

/// A relay of one test before a broker of the stack that counts the connections it accepts.
#[derive(Debug)]
pub struct ConnectionCountingRelay {
    /// What the relay's connections share.
    relaying: Arc<Relaying>,
    /// The task accepting connections, which owns the task serving each.
    accepting: JoinHandle<()>,
}

impl ConnectionCountingRelay {
    /// A relay that hands every request on to the broker of `role`, as the test process reaches it, and ends
    /// connections as `end` says.
    ///
    /// # Errors
    ///
    /// Returns [`RelayError`] when no port can be opened, the configuration names no host the brokers reach the test
    /// process by or no URL of the broker, or the client cannot be built.
    pub fn start(role: BrokerRole, end: ConnectionEnd) -> Result<ConnectionCountingRelay, RelayError> {
        let config = SuiteConfig::get().map_err(|error| RelayError::Config(error.clone()))?;
        let behind = config.broker(role)?;
        let (listener, endpoint) = listen()?;
        listener.set_nonblocking(true).map_err(CallbackError::Listen)?;
        let listener = TcpListener::from_std(listener).map_err(CallbackError::Listen)?;
        let client = Client::builder().redirect(Policy::none()).no_proxy().build().map_err(RelayError::Client)?;
        let relaying = Arc::new(Relaying {
            endpoint,
            behind,
            client,
            end,
            accepted: AtomicUsize::new(0),
            journal: Mutex::new(Vec::new()),
        });
        let accepting = tokio::spawn(accept(listener, Arc::clone(&relaying)));
        Ok(ConnectionCountingRelay { relaying, accepting })
    }

    /// The registration endpoint of the relay, `http://<callback host>:<port>/`, as the brokers reach it.
    #[must_use]
    pub fn endpoint(&self) -> &Url {
        &self.relaying.endpoint
    }

    /// How many connections the relay has accepted.
    #[must_use]
    pub fn connections(&self) -> usize {
        self.relaying.accepted.load(Ordering::SeqCst)
    }

    /// Every request the relay has read, in arrival order, those it never handed on included.
    pub async fn arrivals(&self) -> Vec<Arrival> {
        // clone: the journal stays with the relay, which goes on recording.
        self.relaying.journal.lock().await.clone()
    }
}

// Aborting the accepting task drops the set of connection tasks it owns, which aborts each of them.
impl Drop for ConnectionCountingRelay {
    fn drop(&mut self) {
        self.accepting.abort();
    }
}

/// Accepts connections until the relay is dropped, serving each in a task the accepting task owns.
async fn accept(listener: TcpListener, relaying: Arc<Relaying>) {
    let mut connections = JoinSet::new();
    while let Ok((stream, _)) = listener.accept().await {
        while connections.try_join_next().is_some() {}
        let connection = relaying.accepted.fetch_add(1, Ordering::SeqCst).saturating_add(1);
        connections.spawn(serve(stream, connection, Arc::clone(&relaying)));
    }
}

/// Relays the requests of the connection numbered `connection` until it ends.
async fn serve(mut stream: TcpStream, connection: usize, relaying: Arc<Relaying>) {
    let mut buffered = Vec::new();
    let mut carried = 0_usize;
    loop {
        let next = read_request(&mut stream, &mut buffered);
        let read = match relaying.end {
            ConnectionEnd::Idle(idle) if carried > 0 => timeout(idle, next).await.ok().flatten(),
            ConnectionEnd::Kept | ConnectionEnd::Idle(_) | ConnectionEnd::OnReuse => next.await,
        };
        let Some(received) = read else {
            return;
        };
        carried = carried.saturating_add(1);
        relaying.journal.lock().await.push(Arrival {
            connection,
            // clone: the journal keeps the request as received while it is handed on.
            method: received.method.clone(),
            target: received.target.clone(),
            headers: received.headers.clone(),
        });
        if relaying.end == ConnectionEnd::OnReuse && carried == 2 {
            return;
        }
        let answer = relaying.hand_on(received).await;
        if stream.write_all(&answer).await.is_err() {
            return;
        }
    }
}

/// The answer of `status` with `headers` and `content`, written as HTTP/1.1 with a `Content-Length` of its own where
/// the status admits content (IETF RFC 9110 section 8.6).
fn written(status: StatusCode, headers: &HeaderMap, content: &[u8]) -> Vec<u8> {
    let mut answer = format!("HTTP/1.1 {} {}\r\n", status.as_u16(), status.canonical_reason().unwrap_or_default()).into_bytes();
    for (name, value) in headers {
        answer.extend_from_slice(name.as_str().as_bytes());
        answer.extend_from_slice(b": ");
        answer.extend_from_slice(value.as_bytes());
        answer.extend_from_slice(b"\r\n");
    }
    let admits_content = !(status.is_informational() || status == StatusCode::NO_CONTENT || status == StatusCode::NOT_MODIFIED);
    if admits_content {
        answer.extend_from_slice(format!("Content-Length: {}\r\n\r\n", content.len()).as_bytes());
        answer.extend_from_slice(content);
    } else {
        answer.extend_from_slice(b"\r\n");
    }
    answer
}

/// The next request on `stream`, read whole, with whatever follows it kept in `buffered`; `None` once the connection
/// ends or carries something that is not an HTTP/1.1 request.
async fn read_request(stream: &mut TcpStream, buffered: &mut Vec<u8>) -> Option<Received> {
    let (head_length, method, target, headers) = loop {
        match parse_head(buffered) {
            Head::Complete {
                length,
                method,
                target,
                headers,
            } => break (length, method, target, headers),
            Head::Incomplete => read_more(stream, buffered).await?,
            Head::Malformed => return None,
        }
    };
    let body_length = headers
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .map_or(Some(0), |value| value.parse::<usize>().ok())?;
    let length = head_length.checked_add(body_length)?;
    while buffered.len() < length {
        read_more(stream, buffered).await?;
    }
    let body = Bytes::copy_from_slice(buffered.get(head_length..length)?);
    buffered.drain(..length);
    Some(Received { method, target, headers, body })
}

/// What the start of `buffered` holds.
fn parse_head(buffered: &[u8]) -> Head {
    let mut fields = [EMPTY_HEADER; MAX_FIELDS];
    let mut head = httparse::Request::new(&mut fields);
    match head.parse(buffered) {
        Ok(Status::Partial) => Head::Incomplete,
        Ok(Status::Complete(length)) => complete_head(length, &head).unwrap_or(Head::Malformed),
        Err(_) => Head::Malformed,
    }
}

/// The whole head `parsed`, `length` bytes long, or `None` when its method or one of its fields is none HTTP admits.
fn complete_head(length: usize, parsed: &httparse::Request<'_, '_>) -> Option<Head> {
    let method = Method::from_bytes(parsed.method?.as_bytes()).ok()?;
    let target = parsed.path?.to_owned();
    let mut headers = HeaderMap::new();
    for field in parsed.headers.iter() {
        headers.append(HeaderName::from_bytes(field.name.as_bytes()).ok()?, HeaderValue::from_bytes(field.value).ok()?);
    }
    Some(Head::Complete {
        length,
        method,
        target,
        headers,
    })
}

/// Appends what `stream` delivers next to `buffered`; `None` once the connection ends.
async fn read_more(stream: &mut TcpStream, buffered: &mut Vec<u8>) -> Option<()> {
    let mut chunk = [0_u8; 4096];
    let read = stream.read(&mut chunk).await.ok().filter(|read| *read > 0)?;
    buffered.extend_from_slice(chunk.get(..read)?);
    Some(())
}

#[cfg(test)]
mod tests {
    use crate::connection_counting_relay::{Arrival, Head, parse_head, written};
    use googletest::prelude::*;
    use http::{HeaderMap, HeaderValue, Method, StatusCode};

    fn arrival(connection_fields: &[&'static str]) -> Arrival {
        let mut headers = HeaderMap::new();
        for value in connection_fields {
            headers.append("connection", HeaderValue::from_static(value));
        }
        Arrival {
            connection: 1,
            method: Method::GET,
            target: "/".to_owned(),
            headers,
        }
    }

    #[gtest]
    fn the_options_of_every_connection_field_are_read_in_lowercase() -> Result<()> {
        verify_that!(arrival(&["Close"]).connection_options(), elements_are![eq("close")])?;
        verify_that!(
            arrival(&["keep-alive, X-Hop", "close"]).connection_options(),
            elements_are![eq("keep-alive"), eq("x-hop"), eq("close")]
        )?;
        verify_that!(arrival(&[]).connection_options(), is_empty())
    }

    #[gtest]
    fn a_head_is_read_once_complete_and_refused_when_malformed() -> Result<()> {
        verify_that!(matches!(parse_head(b"GET /a HTTP/1.1\r\nHost: s\r\n"), Head::Incomplete), eq(true))?;
        let Head::Complete { length, method, target, .. } = parse_head(b"POST /a/entities HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}") else {
            return fail!("a whole head reads as complete");
        };
        verify_that!(length, eq(48))?;
        verify_that!(method, eq(&Method::POST))?;
        verify_that!(target, eq("/a/entities"))?;
        verify_that!(matches!(parse_head(b"\x01\x02 nonsense\r\n\r\n"), Head::Malformed), eq(true))
    }

    /// IETF RFC 9110 section 8.6: a 204 answer carries no `Content-Length`; any other carries the length of its
    /// content.
    #[gtest]
    fn an_answer_is_framed_by_a_length_of_its_own_where_its_status_admits_content() -> Result<()> {
        let mut headers = HeaderMap::new();
        headers.insert("content-type", HeaderValue::from_static("application/json"));
        let ok = b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nContent-Length: 2\r\n\r\n[]".to_vec();
        verify_that!(written(StatusCode::OK, &headers, b"[]"), eq(&ok))?;
        let no_content = b"HTTP/1.1 204 No Content\r\n\r\n".to_vec();
        verify_that!(written(StatusCode::NO_CONTENT, &HeaderMap::new(), &[]), eq(&no_content))
    }
}
