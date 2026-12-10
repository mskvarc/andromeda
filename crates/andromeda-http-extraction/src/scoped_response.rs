//! Echo of a valid Snapshot scope header on every response of a scoped route.
//!
//! Clause 6.3.22 puts `NGSILD-Snapshot` on the response to every request that
//! carries it, errors included. Only the route families that run on a
//! Snapshot take this hook; the valid `NGSILD-Tenant` every response carries is
//! echoed process-wide, outside every route family.

use andromeda_http_headers::ngsild_snapshot::NgsiLdSnapshot;
use andromeda_http_middleware::exchange_hook::ExchangeHook;
use axum::http::{Request, Response};
use headers::HeaderMapExt;

/// Echoes a valid `NGSILD-Snapshot` request value on success and error
/// responses.
#[derive(Clone, Copy, Debug, Default)]
pub struct SnapshotEcho;

impl ExchangeHook for SnapshotEcho {
    type Carried = Option<NgsiLdSnapshot>;

    fn on_request<B>(&self, request: &mut Request<B>) -> Option<NgsiLdSnapshot> {
        request.headers().typed_try_get::<NgsiLdSnapshot>().ok().flatten()
    }

    fn on_response<B>(carried: Option<NgsiLdSnapshot>, response: &mut Response<B>) {
        if let Some(snapshot) = carried {
            response.headers_mut().typed_insert(snapshot);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::scoped_response::SnapshotEcho;
    use andromeda_http_middleware::exchange_hook::ExchangeHookLayer;
    use axum::{
        Router,
        body::Body,
        http::{Request, StatusCode},
        response::Response,
        routing::get,
    };
    use std::error::Error;
    use tower::ServiceExt;

    async fn answer(headers: &[(&str, &str)]) -> Result<Response, Box<dyn Error>> {
        let router = Router::new()
            .route("/entities", get(|| async { StatusCode::NOT_FOUND }))
            .layer(ExchangeHookLayer::new(SnapshotEcho));
        let request = headers
            .iter()
            .fold(Request::builder().uri("/entities"), |builder, (name, value)| builder.header(*name, *value))
            .body(Body::empty())?;
        Ok(router.oneshot(request).await?)
    }

    /// The tenant is echoed process-wide, so the family hook echoes the
    /// Snapshot alone.
    #[tokio::test]
    async fn a_valid_snapshot_is_echoed_and_the_tenant_is_left_to_the_process_stack() -> Result<(), Box<dyn Error>> {
        let response = answer(&[("ngsild-tenant", "acme"), ("ngsild-snapshot", "urn:ngsi-ld:Snapshot:1")]).await?;
        pretty_assertions::assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let echoed = response.headers().get("ngsild-snapshot").map(|value| value.to_str()).transpose()?;
        pretty_assertions::assert_eq!(echoed, Some("urn:ngsi-ld:Snapshot:1"));
        assert!(!response.headers().contains_key("ngsild-tenant"), "{:?}", response.headers());
        Ok(())
    }

    #[tokio::test]
    async fn a_snapshot_header_that_is_no_uri_is_not_echoed() -> Result<(), Box<dyn Error>> {
        let response = answer(&[("ngsild-snapshot", "not a URI")]).await?;
        assert!(!response.headers().contains_key("ngsild-snapshot"), "{:?}", response.headers());
        Ok(())
    }
}
