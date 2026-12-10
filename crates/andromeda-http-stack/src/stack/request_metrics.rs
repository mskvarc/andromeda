//! Request metrics for the API listener: each answered request, its latency
//! and the requests in progress, labelled by the route the request matched.

use andromeda_http_middleware::exchange_hook::ExchangeHook;
use andromeda_telemetry::http::{HttpEndpoint, HttpMethod, HttpRequestObservation, SCRAPE_PATH};
use axum::{
    extract::MatchedPath,
    http::{Method, Request, Response},
};
use std::sync::Arc;

/// Observes every request: pending while it runs, then counted and timed
/// under the status it was answered with. A scrape of the metrics is not
/// observed, and a request whose answer is dropped unfinished leaves the
/// pending count without being counted.
///
/// Installed with `Router::layer`, so routing has already put the matched
/// route template in the request's extensions; a request no route matched
/// carries none and is labelled `unmatched`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RequestMetrics;

impl ExchangeHook for RequestMetrics {
    type Carried = Option<HttpRequestObservation>;

    fn on_request<B>(&self, request: &mut Request<B>) -> Option<HttpRequestObservation> {
        let endpoint = match request.extensions().get::<MatchedPath>() {
            Some(route) if route.as_str() == SCRAPE_PATH => return None,
            Some(route) => HttpEndpoint::Route(Arc::from(route.as_str())),
            None => HttpEndpoint::Unmatched,
        };
        Some(HttpRequestObservation::start(http_method(request.method()), endpoint))
    }

    fn on_response<B>(carried: Option<HttpRequestObservation>, response: &mut Response<B>) {
        if let Some(observation) = carried {
            observation.finish(response.status().as_u16());
        }
    }
}

/// The `method` label of `method`: one of the methods RFC 9110 section 9.3 and
/// RFC 5789 define, or [`HttpMethod::Other`] for an extension method.
fn http_method(method: &Method) -> HttpMethod {
    match method.as_str() {
        "GET" => HttpMethod::Get,
        "HEAD" => HttpMethod::Head,
        "POST" => HttpMethod::Post,
        "PUT" => HttpMethod::Put,
        "PATCH" => HttpMethod::Patch,
        "DELETE" => HttpMethod::Delete,
        "OPTIONS" => HttpMethod::Options,
        "CONNECT" => HttpMethod::Connect,
        "TRACE" => HttpMethod::Trace,
        _extension => HttpMethod::Other,
    }
}

#[cfg(test)]
mod tests {
    use crate::stack::request_metrics::{RequestMetrics, http_method};
    use andromeda_http_middleware::exchange_hook::ExchangeHookLayer;
    use andromeda_telemetry::{
        http::{HttpMethod, SCRAPE_PATH},
        names::{HTTP_REQUESTS_PENDING, HTTP_REQUESTS_TOTAL},
        recorder::TelemetryRecorder,
    };
    use axum::{
        Router,
        body::Body,
        http::{Method, Request, StatusCode},
        routing::get,
    };
    use std::error::Error;
    use tokio::runtime::Builder;
    use tower::ServiceExt;

    fn router() -> Router {
        Router::new()
            .route("/entities/{entity_id}", get(|| async { StatusCode::OK }))
            .route(SCRAPE_PATH, get(|| async { "scrape" }))
            .layer(ExchangeHookLayer::new(RequestMetrics))
    }

    /// Send each of `requests` through [`router`] inside the recorder's local scope.
    fn exchange(recorder: &TelemetryRecorder, requests: Vec<Request<Body>>) -> Result<Vec<StatusCode>, Box<dyn Error>> {
        let runtime = Builder::new_current_thread().build()?;
        recorder.record_locally(|| {
            runtime.block_on(async {
                let mut statuses = Vec::new();
                for request in requests {
                    statuses.push(router().oneshot(request).await?.status());
                }
                Ok::<_, Box<dyn Error>>(statuses)
            })
        })
    }

    #[test]
    fn a_routed_request_is_labelled_with_its_route_template() -> Result<(), Box<dyn Error>> {
        let recorder = TelemetryRecorder::detached()?;
        exchange(&recorder, vec![Request::get("/entities/urn:ngsi-ld:Car:1").body(Body::empty())?])?;
        let rendered = recorder.render();
        assert!(
            rendered.contains(&format!(
                "{HTTP_REQUESTS_TOTAL}{{method=\"GET\",endpoint=\"/entities/{{entity_id}}\",status=\"200\"}} 1"
            )),
            "{rendered}"
        );
        assert!(!rendered.contains("urn:ngsi-ld:Car:1"), "{rendered}");
        Ok(())
    }

    #[test]
    fn requests_no_route_matched_share_one_unmatched_series() -> Result<(), Box<dyn Error>> {
        let recorder = TelemetryRecorder::detached()?;
        exchange(
            &recorder,
            vec![Request::get("/wp-admin").body(Body::empty())?, Request::get("/.env").body(Body::empty())?],
        )?;
        let rendered = recorder.render();
        assert!(
            rendered.contains(&format!("{HTTP_REQUESTS_TOTAL}{{method=\"GET\",endpoint=\"unmatched\",status=\"404\"}} 2")),
            "{rendered}"
        );
        assert!(!rendered.contains("wp-admin"), "{rendered}");
        Ok(())
    }

    #[test]
    fn a_scrape_is_neither_counted_nor_pending() -> Result<(), Box<dyn Error>> {
        let recorder = TelemetryRecorder::detached()?;
        let statuses = exchange(&recorder, vec![Request::get(SCRAPE_PATH).body(Body::empty())?])?;
        pretty_assertions::assert_eq!(statuses, [StatusCode::OK]);
        let rendered = recorder.render();
        assert!(!rendered.contains(&format!("{HTTP_REQUESTS_TOTAL}{{")), "{rendered}");
        assert!(!rendered.contains(&format!("{HTTP_REQUESTS_PENDING}{{")), "{rendered}");
        Ok(())
    }

    #[test]
    fn an_extension_method_is_labelled_other() -> Result<(), Box<dyn Error>> {
        pretty_assertions::assert_eq!(http_method(&Method::from_bytes(b"PROPFIND")?), HttpMethod::Other);
        pretty_assertions::assert_eq!(http_method(&Method::PATCH), HttpMethod::Patch);
        Ok(())
    }
}
