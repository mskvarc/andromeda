//! A relay of one test before a broker of the stack: a server of the test process that records every request a broker
//! sends it, once it has read it whole, and hands each on to the broker behind it, answering with that broker's answer. A test registers the relay
//! in place of the broker and reads from its journal what a domain that is itself a broker received. The relay listens
//! on a port of its own, so the journal holds what the test's registrations sent and nothing else.
//!
//! The relay stands in for the broker behind it: it hands a request on as it arrived, adding no `Via` entry, and hands
//! the answer back the same way. It leaves out only the fields that describe one connection rather than the message
//! (IETF RFC 9110 section 7.6.1) and the `Host` and `Content-Length` each hop derives from its own target and body. A
//! request it cannot hand on is answered 502 Bad Gateway (IETF RFC 9110 section 15.6.3).
//!
//! As with a context source, a dropped relay releases its port, so a relay lives as long as every registration that
//! names it.

use crate::{
    broker_role::BrokerRole,
    callback_server::{CallbackError, listen},
    config::SuiteConfig,
    config_error::ConfigError,
    context_source::SourceError,
    source_request::SourceRequest,
};
use bytes::Bytes;
use http::{
    HeaderMap,
    HeaderName,
    Request as HttpRequest,
    Response,
    StatusCode,
    header::{CONNECTION, CONTENT_LENGTH, HOST, TE, TRANSFER_ENCODING, UPGRADE},
    uri::PathAndQuery,
};
use http_body_util::{BodyExt, Collected, Full};
use hyper::{body::Incoming, service::service_fn};
use hyper_util::{
    rt::{TokioExecutor, TokioIo},
    server::conn::auto::Builder,
};
use reqwest::{Client, redirect::Policy};
use std::{convert::Infallible, mem, sync::Arc};
use tokio::{
    net::TcpListener,
    sync::Mutex,
    task::{JoinHandle, JoinSet},
};
use url::Url;
use wiremock::Request;

/// Why the relay could not start.
#[derive(Debug, thiserror::Error)]
pub enum RelayError {
    /// No port could be opened, or no host is known that the brokers reach the test process by.
    #[error(transparent)]
    Server(#[from] CallbackError),
    /// The configuration names no URL of the broker behind the relay.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// The client handing requests on could not be built.
    #[error("the relay's client could not be built")]
    Client(#[source] reqwest::Error),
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
    /// Every request the relay received, in arrival order.
    journal: Mutex<Vec<Request>>,
}

impl Relaying {
    /// Records `request` and answers it with the answer of the broker behind the relay, or with 502 Bad Gateway when
    /// the request cannot be read or handed on.
    async fn relay(&self, request: HttpRequest<Incoming>) -> Response<Full<Bytes>> {
        let (parts, body) = request.into_parts();
        let target = parts.uri.path_and_query().map_or("/", PathAndQuery::as_str);
        let (Ok(received_at), Ok(onward), Ok(body)) = (
            self.endpoint.join(target),
            self.behind.join(target),
            body.collect().await.map(Collected::to_bytes),
        ) else {
            return answer(StatusCode::BAD_GATEWAY, HeaderMap::new(), Bytes::new());
        };
        self.journal.lock().await.push(Request {
            url: received_at,
            // clone: the journal keeps the request as received while it is handed on.
            method: parts.method.clone(),
            headers: parts.headers.clone(),
            body: body.to_vec(),
        });
        let handed_on = self
            .client
            .request(parts.method, onward)
            .headers(end_to_end(parts.headers))
            .body(body)
            .send()
            .await;
        let Ok(mut answered) = handed_on else {
            return answer(StatusCode::BAD_GATEWAY, HeaderMap::new(), Bytes::new());
        };
        let status = answered.status();
        let headers = end_to_end(mem::take(answered.headers_mut()));
        match answered.bytes().await {
            Ok(content) => answer(status, headers, content),
            Err(_) => answer(StatusCode::BAD_GATEWAY, HeaderMap::new(), Bytes::new()),
        }
    }
}

/// A relay of one test before a broker of the stack.
#[derive(Debug)]
pub struct RecordingRelay {
    /// What the relay's connections share.
    relaying: Arc<Relaying>,
    /// The task accepting connections, which owns the task serving each.
    accepting: JoinHandle<()>,
}

impl RecordingRelay {
    /// A relay that hands every request on to the broker of `role`, as the test process reaches it.
    ///
    /// # Errors
    ///
    /// Returns [`RelayError`] when no port can be opened, the configuration names no host the brokers reach the test
    /// process by or no URL of the broker, or the client cannot be built.
    pub fn start(role: BrokerRole) -> Result<RecordingRelay, RelayError> {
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
            journal: Mutex::new(Vec::new()),
        });
        let accepting = tokio::spawn(accept(listener, Arc::clone(&relaying)));
        Ok(RecordingRelay { relaying, accepting })
    }

    /// The registration endpoint of the relay, `http://<callback host>:<port>/`, as the brokers reach it.
    #[must_use]
    pub fn endpoint(&self) -> &Url {
        &self.relaying.endpoint
    }

    /// Every request the relay received, in arrival order.
    pub async fn journal(&self) -> Vec<Request> {
        // clone: the journal stays with the relay, which goes on recording.
        self.relaying.journal.lock().await.clone()
    }

    /// Every request `request` describes that the relay received, in arrival order.
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::Pattern`] for a path pattern that is not a regular expression.
    pub async fn received_matching(&self, request: &SourceRequest) -> Result<Vec<Request>, SourceError> {
        request.select(self.journal().await)
    }
}

// Aborting the accepting task drops the set of connection tasks it owns, which aborts each of them.
impl Drop for RecordingRelay {
    fn drop(&mut self) {
        self.accepting.abort();
    }
}

/// Accepts connections until the relay is dropped, serving each in a task the accepting task owns.
async fn accept(listener: TcpListener, relaying: Arc<Relaying>) {
    let mut connections = JoinSet::new();
    while let Ok((stream, _)) = listener.accept().await {
        while connections.try_join_next().is_some() {}
        let relaying = Arc::clone(&relaying);
        connections.spawn(async move {
            let service = service_fn(move |request| {
                let relaying = Arc::clone(&relaying);
                async move { Ok::<_, Infallible>(relaying.relay(request).await) }
            });
            // A connection that breaks needs no report: every request it carried is recorded before it is handed on,
            // and the sender learns of the break from the answer it never gets.
            let _broken = Builder::new(TokioExecutor::new()).serve_connection(TokioIo::new(stream), service).await;
        });
    }
}

/// The answer of `status` with `headers` and `content`.
fn answer(status: StatusCode, headers: HeaderMap, content: Bytes) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(content));
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    response
}

/// `headers` without the fields that describe one connection rather than the message (IETF RFC 9110 section 7.6.1),
/// those its `Connection` field names included, and without the `Host` and `Content-Length` the next hop derives from
/// its own target and body.
fn end_to_end(mut headers: HeaderMap) -> HeaderMap {
    let named: Vec<HeaderName> = headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|name| HeaderName::from_bytes(name.trim().as_bytes()).ok())
        .collect();
    let per_hop = [
        CONNECTION,
        CONTENT_LENGTH,
        HOST,
        TE,
        TRANSFER_ENCODING,
        UPGRADE,
        HeaderName::from_static("keep-alive"),
        HeaderName::from_static("proxy-connection"),
    ];
    for name in per_hop.into_iter().chain(named) {
        headers.remove(name);
    }
    headers
}

#[cfg(test)]
mod tests {
    use crate::recording_relay::end_to_end;
    use googletest::prelude::*;
    use http::{HeaderMap, HeaderValue};
    use std::result::Result as StdResult;

    #[gtest]
    fn the_fields_of_one_hop_and_those_connection_names_are_left_out() -> Result<()> {
        let mut headers = HeaderMap::new();
        for (name, value) in [
            ("connection", "keep-alive, x-hop"),
            ("keep-alive", "timeout=5"),
            ("x-hop", "1"),
            ("host", "relay:4000"),
            ("content-length", "12"),
            ("transfer-encoding", "chunked"),
            ("te", "trailers"),
            ("upgrade", "h2c"),
            ("proxy-connection", "close"),
            ("accept", "application/json"),
            ("link", "<https://example.org/context.jsonld>; rel=\"http://www.w3.org/ns/json-ld#context\""),
            ("ngsild-tenant", "tenant-1"),
            ("via", "1.1 broker-a"),
        ] {
            headers.append(name, HeaderValue::from_static(value));
        }
        let kept = end_to_end(headers);
        let names: Vec<&str> = kept.keys().map(http::HeaderName::as_str).collect();
        verify_that!(names, unordered_elements_are![eq(&"accept"), eq(&"link"), eq(&"ngsild-tenant"), eq(&"via")])
    }

    #[gtest]
    fn every_value_of_an_end_to_end_field_is_kept() -> Result<()> {
        let mut headers = HeaderMap::new();
        headers.append("accept", HeaderValue::from_static("application/json"));
        headers.append("accept", HeaderValue::from_static("application/ld+json"));
        let kept = end_to_end(headers);
        let values = kept.get_all("accept").iter().map(HeaderValue::to_str).collect::<StdResult<Vec<_>, _>>()?;
        verify_that!(values, elements_are![eq(&"application/json"), eq(&"application/ld+json")])
    }
}
