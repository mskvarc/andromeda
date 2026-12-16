//! The span every request runs in.
//!
//! Every line written while a request is served carries the span's fields
//! once: the request id, and the tenant where the request names one in
//! `NGSILD-Tenant`. The span holds nothing else, so serving a request formats
//! no more than those for each line it writes. The span is at `error`, so
//! whatever level a log target is lowered or raised to, a line it lets
//! through inside a request still names the request: the `access` line of a
//! request kept at `info` while every other target is at `warn` among them.

use andromeda_http_headers::{ngsild_tenant::NgsiLdTenant, x_request_id::XRequestId};
use axum::http::Request;
use headers::{Header, HeaderMapExt};
use tower_http::{request_id::RequestId, trace::MakeSpan};
use tracing::{Span, field};

/// Names the span of a request after its request id, and its tenant where it
/// names one.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RequestSpan;

impl<B> MakeSpan<B> for RequestSpan {
    fn make_span(&mut self, request: &Request<B>) -> Span {
        let span = match request_id(request) {
            Some(RequestIdSource::Assigned(id)) => tracing::error_span!("http-request", request_id = %id, tenant = field::Empty),
            Some(RequestIdSource::Sent(id)) => tracing::error_span!("http-request", request_id = %id.as_str(), tenant = field::Empty),
            None => tracing::error_span!("http-request", request_id = field::Empty, tenant = field::Empty),
        };
        if let Some(tenant) = request.headers().get(NgsiLdTenant::name()).and_then(|value| value.to_str().ok()) {
            span.record("tenant", field::display(tenant));
        }
        span
    }
}

/// Where a request's id comes from.
enum RequestIdSource<'a> {
    /// The id the request-id layer assigned, as its header value reads.
    Assigned(&'a str),
    /// The `x-request-id` the client sent.
    Sent(XRequestId),
}

/// The request id of `request`: the one the request-id layer assigned, else
/// the `x-request-id` the client sent.
fn request_id<B>(request: &Request<B>) -> Option<RequestIdSource<'_>> {
    request
        .extensions()
        .get::<RequestId>()
        .and_then(|id| id.header_value().to_str().ok())
        .map(RequestIdSource::Assigned)
        .or_else(|| request.headers().typed_get::<XRequestId>().map(RequestIdSource::Sent))
}

#[cfg(test)]
mod tests {
    use crate::stack::{captured_log::logged_lines, request_trace::RequestSpan};
    use axum::http::{Request, request::Builder};
    use pretty_assertions::assert_eq;
    use tower_http::{request_id::RequestId, trace::MakeSpan};
    use tracing::Level;

    /// The line an event written inside the span of `request` carries.
    fn line_inside(request: &Request<()>) -> String {
        let written = logged_lines(Level::TRACE, || {
            let span = RequestSpan.make_span(request);
            span.in_scope(|| tracing::warn!("inside"));
        });
        assert_eq!(written.len(), 1, "{written:?}");
        written.into_iter().next().expect("one line")
    }

    /// A request with the id the request-id layer assigned.
    fn identified(builder: Builder) -> Request<()> {
        let mut request = builder.body(()).expect("a request");
        request
            .extensions_mut()
            .insert(RequestId::new("0b8f3c1e-6b5e-4a43-9bb0-2d5c1f7e9a10".parse().expect("a header value")));
        request
    }

    #[test]
    fn a_line_inside_a_request_carries_its_request_id_once_and_no_tenant_it_does_not_name() {
        let line = line_inside(&identified(Request::builder().uri("/ngsi-ld/v1/entities")));
        assert_eq!(line.matches("request_id=0b8f3c1e-6b5e-4a43-9bb0-2d5c1f7e9a10").count(), 1, "{line}");
        assert!(!line.contains("tenant"), "{line}");
        assert!(!line.contains("method"), "{line}");
        assert!(!line.contains("path"), "{line}");
    }

    #[test]
    fn a_line_inside_a_request_naming_a_tenant_carries_it() {
        let line = line_inside(&identified(Request::builder().uri("/ngsi-ld/v1/entities").header("NGSILD-Tenant", "city")));
        assert!(line.contains("tenant=city"), "{line}");
    }

    #[test]
    fn a_request_the_layer_assigned_no_id_carries_the_id_its_client_sent() {
        let line = line_inside(&Request::builder().header("x-request-id", "client-chosen").body(()).expect("a request"));
        assert!(line.contains("request_id=client-chosen"), "{line}");
    }

    /// A log lowered to `warn` still names the request a line inside it was
    /// written in.
    #[test]
    fn a_line_inside_a_request_names_it_when_the_log_is_lowered_to_warnings() {
        let request = Request::builder().header("x-request-id", "lowered").body(()).expect("a request");
        let written = logged_lines(Level::WARN, || {
            RequestSpan.make_span(&request).in_scope(|| tracing::warn!("inside"));
        });
        assert_eq!(written.len(), 1, "{written:?}");
        assert!(written[0].contains("request_id=lowered"), "{written:?}");
    }
}
