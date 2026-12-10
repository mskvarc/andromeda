//! The span every request runs in, and the lines logged when it starts and
//! when it is answered.

use andromeda_http_headers::{ngsild_tenant::NgsiLdTenant, x_request_id::XRequestId};
use axum::{
    extract::MatchedPath,
    http::{Request, Response},
};
use headers::{Header, HeaderMapExt};
use std::time::Duration;
use tower_http::{
    request_id::RequestId,
    trace::{MakeSpan, OnRequest, OnResponse},
};
use tracing::Span;

/// Names the span of a request after its method, the route it matched (its
/// raw path when it matched none), its request id and its tenant.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RequestSpan;

impl<B> MakeSpan<B> for RequestSpan {
    fn make_span(&mut self, request: &Request<B>) -> Span {
        let path = request
            .extensions()
            .get::<MatchedPath>()
            .map_or_else(|| request.uri().path(), MatchedPath::as_str);
        let request_id = request_id(request);
        let tenant = request
            .headers()
            .get(NgsiLdTenant::name())
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        tracing::info_span!(
            "http-request",
            method = %request.method(),
            path = %path,
            request_id = %request_id,
            tenant = %tenant,
        )
    }
}

/// Logs that a request started, with its request id, method and URI.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RequestStarted;

impl<B> OnRequest<B> for RequestStarted {
    fn on_request(&mut self, request: &Request<B>, _span: &Span) {
        let request_id = request_id(request);
        tracing::info!(request_id = %request_id, method = %request.method(), uri = %request.uri(), "started request");
    }
}

/// Logs that a request was answered, with the request id its response
/// carries, its status and the latency.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RequestFinished;

impl<B> OnResponse<B> for RequestFinished {
    fn on_response(self, response: &Response<B>, latency: Duration, _span: &Span) {
        let request_id = response
            .headers()
            .typed_get::<XRequestId>()
            .map_or_else(String::new, |id| id.as_str().to_owned());
        tracing::info!(request_id = %request_id, status = %response.status(), latency_us = latency.as_micros(), "finished request");
    }
}

/// The request id of `request`: the one the request-id layer assigned, else
/// the `x-request-id` the client sent, else empty.
fn request_id<B>(request: &Request<B>) -> String {
    request
        .extensions()
        .get::<RequestId>()
        .and_then(|id| id.header_value().to_str().ok())
        .map(str::to_owned)
        .or_else(|| request.headers().typed_get::<XRequestId>().map(|id| id.as_str().to_owned()))
        .unwrap_or_default()
}
