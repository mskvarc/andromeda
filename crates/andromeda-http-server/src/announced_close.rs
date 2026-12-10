//! Whether a response announced that its connection closes after it.
//!
//! A server that answers before it has read a request's content "SHOULD
//! indicate whether it intends to close the connection" (RFC 9110 clause
//! 10.1.1), and over HTTP/1.1 closing is the only way to stop an upload the
//! server refused. A response carrying `Connection: close` is that
//! announcement. Recording it against the connection lets the connection's I/O
//! close in stages instead of resetting a client that is still sending
//! before it has read the response. The
//! connection's service records every response it answers with.

use axum::http::Response;
use headers::{Connection, HeaderMapExt};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Whether a response on one connection announced that the connection closes
/// after it.
///
/// Every clone shares one record: the connection's I/O holds one, and the
/// connection's service another.
#[derive(Clone, Debug, Default)]
pub(crate) struct AnnouncedClose(Arc<AtomicBool>);

impl AnnouncedClose {
    /// Record that a response announced the close.
    pub(crate) fn announce(&self) {
        // The record guards no other data, so the flag needs no ordering
        // beyond its own.
        self.0.store(true, Ordering::Relaxed);
    }

    /// Record `response`'s `Connection: close` against the connection
    /// carrying it.
    pub(crate) fn record<B>(&self, response: &Response<B>) {
        if response
            .headers()
            .typed_get::<Connection>()
            .is_some_and(|connection| connection.contains("close"))
        {
            self.announce();
        }
    }

    /// Whether a response on the connection announced the close.
    pub(crate) fn is_announced(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use crate::announced_close::AnnouncedClose;
    use axum::{
        http::{HeaderValue, header::CONNECTION},
        response::IntoResponse,
    };

    /// Record a response that sends `connection` as its `Connection` header,
    /// and report whether the connection recorded the announcement.
    fn recorded(connection: Option<&'static str>) -> bool {
        let response = match connection {
            Some(value) => ([(CONNECTION, HeaderValue::from_static(value))], "answered").into_response(),
            None => "answered".into_response(),
        };
        let announcement = AnnouncedClose::default();
        announcement.record(&response);
        announcement.is_announced()
    }

    #[test]
    fn a_new_connection_has_announced_nothing() {
        assert!(!AnnouncedClose::default().is_announced());
    }

    #[test]
    fn an_announcement_is_seen_through_every_clone() {
        let announcement = AnnouncedClose::default();
        let carried = announcement.clone();
        carried.announce();
        assert!(announcement.is_announced());
    }

    #[test]
    fn a_response_announcing_the_close_is_recorded() {
        assert!(recorded(Some("close")));
    }

    #[test]
    fn a_close_among_other_connection_options_is_recorded() {
        assert!(recorded(Some("upgrade, Close")));
    }

    #[test]
    fn a_keep_alive_response_is_not_recorded() {
        assert!(!recorded(Some("keep-alive")));
    }

    #[test]
    fn a_response_without_a_connection_header_is_not_recorded() {
        assert!(!recorded(None));
    }
}
