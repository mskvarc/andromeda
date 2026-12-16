//! The one line a request writes when it is answered, under the log target
//! `access`.
//!
//! Which requests write one is the operator's choice
//! ([`LogRequests`]): by default those answered with a 4xx or 5xx status, so
//! a broker serving requests that succeed writes nothing per request. The
//! line names the method, the path without its query, the status as its
//! number alone and the duration in milliseconds; the request id comes from
//! the span the line is written in. A status below 500 is written at `info`, a
//! `500` at `error` and any other 5xx at `warn`, a request that missed its
//! deadline among them.

use andromeda_configuration::schema::observability::LogRequests;
use andromeda_http_middleware::exchange_hook::ExchangeHook;
use axum::http::{Method, Request, Response, StatusCode, Uri};
use std::time::Instant;

/// Writes the line of every request [`LogRequests`] asks for.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RequestLine {
    /// Which requests write a line.
    requests: LogRequests,
}

impl RequestLine {
    /// The line of every request `requests` asks for.
    pub(crate) const fn new(requests: LogRequests) -> RequestLine {
        RequestLine { requests }
    }
}

/// What a request's line names, read when the request arrived.
pub(crate) struct ArrivedRequest {
    /// Which requests write a line.
    requests: LogRequests,
    /// The request's method.
    method: Method,
    /// The request's target, whose path the line names.
    uri: Uri,
    /// When the request arrived.
    arrived: Instant,
}

/// The level a request's line is written at, by its status.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LineLevel {
    /// `info`.
    Info,
    /// `warn`.
    Warn,
    /// `error`.
    Error,
}

impl LineLevel {
    /// The level of the line of a request answered with `status`, for the
    /// requests `requests` asks for; `None` when it writes none.
    const fn of(requests: LogRequests, status: StatusCode) -> Option<LineLevel> {
        match (status.as_u16(), requests) {
            (500, LogRequests::Errors | LogRequests::ServerErrors | LogRequests::All) => Some(LineLevel::Error),
            (501.., LogRequests::Errors | LogRequests::ServerErrors | LogRequests::All) => Some(LineLevel::Warn),
            (400..=499, LogRequests::Errors | LogRequests::All) | (..400, LogRequests::All) => Some(LineLevel::Info),
            (400..=499, LogRequests::ServerErrors) | (..400, LogRequests::Errors | LogRequests::ServerErrors) => None,
        }
    }
}

impl ExchangeHook for RequestLine {
    type Carried = ArrivedRequest;

    fn on_request<B>(&self, request: &mut Request<B>) -> ArrivedRequest {
        ArrivedRequest {
            requests: self.requests,
            method: request.method().clone(),
            uri: request.uri().clone(),
            arrived: Instant::now(),
        }
    }

    fn on_response<B>(arrived: ArrivedRequest, response: &mut Response<B>) {
        let ArrivedRequest {
            requests,
            method,
            uri,
            arrived,
        } = arrived;
        let Some(level) = LineLevel::of(requests, response.status()) else {
            return;
        };
        let status = response.status().as_u16();
        let path = uri.path();
        let milliseconds = arrived.elapsed().as_secs_f64() * 1_000.0;
        match level {
            LineLevel::Info => {
                tracing::info!(target: "access", %method, %path, status, duration_ms = format_args!("{milliseconds:.3}"), "request answered");
            }
            LineLevel::Warn => {
                tracing::warn!(target: "access", %method, %path, status, duration_ms = format_args!("{milliseconds:.3}"), "request answered");
            }
            LineLevel::Error => {
                tracing::error!(target: "access", %method, %path, status, duration_ms = format_args!("{milliseconds:.3}"), "request answered");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::stack::{captured_log::logged_lines, request_line::RequestLine};
    use andromeda_configuration::schema::observability::LogRequests;
    use andromeda_http_middleware::exchange_hook::ExchangeHook;
    use axum::http::{Method, Request, Response, StatusCode};
    use pretty_assertions::assert_eq;
    use tracing::Level;

    /// The lines a PATCH of `/ngsi-ld/v1/entities/urn:ngsi-ld:A/attrs?options=keyValues`
    /// answered with `status` writes when `requests` asks for lines.
    fn lines(requests: LogRequests, status: u16) -> Vec<String> {
        logged_lines(Level::TRACE, || {
            let hook = RequestLine::new(requests);
            let mut request = Request::builder()
                .method(Method::PATCH)
                .uri("/ngsi-ld/v1/entities/urn:ngsi-ld:A/attrs?options=keyValues")
                .body(())
                .expect("a request");
            let arrived = hook.on_request(&mut request);
            let mut response = Response::builder()
                .status(StatusCode::from_u16(status).expect("a status"))
                .body(())
                .expect("a response");
            RequestLine::on_response(arrived, &mut response);
        })
    }

    /// The level a line was written at, as the text layout leads it.
    fn level(line: &str) -> &str {
        line.split_whitespace().next().expect("a level")
    }

    #[test]
    fn the_default_writes_no_line_for_a_request_answered_below_400() {
        for status in [101, 200, 201, 204, 304] {
            assert_eq!(lines(LogRequests::default(), status), Vec::<String>::new(), "{status}");
        }
    }

    #[test]
    fn the_default_writes_a_client_error_at_info() {
        for status in [400, 404, 412, 422] {
            let written = lines(LogRequests::Errors, status);
            assert_eq!(written.len(), 1, "{status}: {written:?}");
            assert_eq!(level(&written[0]), "INFO", "{status}");
        }
    }

    /// A request that missed its deadline is answered 503 by the deadline
    /// layer inside the line's, and is written as any other 5xx.
    #[test]
    fn a_500_is_written_at_error_and_any_other_server_error_at_warn_whichever_requests_are_logged() {
        for requests in [LogRequests::Errors, LogRequests::ServerErrors, LogRequests::All] {
            for (status, expected) in [(500, "ERROR"), (501, "WARN"), (502, "WARN"), (503, "WARN"), (504, "WARN")] {
                let written = lines(requests, status);
                assert_eq!(written.len(), 1, "{requests} {status}: {written:?}");
                assert_eq!(level(&written[0]), expected, "{requests} {status}");
            }
        }
    }

    #[test]
    fn server_errors_writes_no_line_below_500() {
        for status in [200, 304, 400, 404] {
            assert_eq!(lines(LogRequests::ServerErrors, status), Vec::<String>::new(), "{status}");
        }
    }

    #[test]
    fn all_writes_every_request_below_500_at_info() {
        for status in [101, 200, 204, 304, 404] {
            let written = lines(LogRequests::All, status);
            assert_eq!(written.len(), 1, "{status}: {written:?}");
            assert_eq!(level(&written[0]), "INFO", "{status}");
        }
    }

    /// The line names the method, the path without its query, the status as
    /// its number alone and the duration in milliseconds, under the target
    /// `access`.
    #[test]
    fn a_line_names_the_method_the_path_without_its_query_the_status_and_the_duration() {
        let written = lines(LogRequests::Errors, 404);
        let line = written.first().expect("one line");
        assert!(line.contains(" access: request answered "), "{line}");
        assert!(line.contains(" method=PATCH "), "{line}");
        assert!(line.contains(" path=/ngsi-ld/v1/entities/urn:ngsi-ld:A/attrs "), "{line}");
        assert!(!line.contains("keyValues"), "{line}");
        assert!(line.contains(" status=404 "), "{line}");
        let duration = line.split(" duration_ms=").nth(1).expect("a duration");
        let (whole, fraction) = duration.split_once('.').expect("a fractional duration");
        assert!(whole.parse::<u64>().is_ok() && fraction.len() == 3 && fraction.parse::<u16>().is_ok(), "{line}");
    }
}
