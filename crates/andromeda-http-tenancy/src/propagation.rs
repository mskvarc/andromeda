//! Propagation of a valid tenant request field onto the corresponding response.

use andromeda_http_headers::ngsild_tenant::NgsiLdTenant;
use andromeda_http_middleware::exchange_hook::ExchangeHook;
use axum::http::{Request, Response};
use headers::HeaderMapExt;

/// Echoes a valid `NGSILD-Tenant` request field on the response.
#[derive(Clone, Copy, Debug, Default)]
pub struct TenantEcho;

impl ExchangeHook for TenantEcho {
    type Carried = Option<NgsiLdTenant>;

    fn on_request<B>(&self, request: &mut Request<B>) -> Option<NgsiLdTenant> {
        request.headers().typed_try_get::<NgsiLdTenant>().ok().flatten()
    }

    fn on_response<B>(carried: Option<NgsiLdTenant>, response: &mut Response<B>) {
        if let Some(tenant) = carried {
            response.headers_mut().typed_insert(tenant);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::propagation::TenantEcho;
    use andromeda_http_middleware::exchange_hook::ExchangeHookLayer;
    use axum::{
        Router,
        body::Body,
        http::{Request, StatusCode},
        routing::get,
    };
    use std::error::Error;
    use tower::ServiceExt;

    /// The `NGSILD-Tenant` field of the answer to a request naming `tenant`.
    async fn echoed(tenant: &str) -> Result<Option<String>, Box<dyn Error>> {
        let router = Router::new()
            .route("/entities", get(|| async { StatusCode::NOT_FOUND }))
            .layer(ExchangeHookLayer::new(TenantEcho));
        let request = Request::get("/entities").header("ngsild-tenant", tenant).body(Body::empty())?;
        let response = router.oneshot(request).await?;
        Ok(response
            .headers()
            .get("ngsild-tenant")
            .map(|value| value.to_str().map(str::to_owned))
            .transpose()?)
    }

    #[tokio::test]
    async fn a_valid_tenant_is_echoed_on_an_error_answer() -> Result<(), Box<dyn Error>> {
        pretty_assertions::assert_eq!(echoed("acme").await?.as_deref(), Some("acme"));
        Ok(())
    }

    #[tokio::test]
    async fn an_invalid_tenant_is_not_echoed() -> Result<(), Box<dyn Error>> {
        pretty_assertions::assert_eq!(echoed("bad tenant").await?, None);
        Ok(())
    }
}
