//! Typed, state-complete inventory of snapshot routes.

use crate::{handler, state::SnapshotRouteServices};
use andromeda_http_extraction::{ngsi_ld_path, snapshot_scope_guard::SnapshotScopeGuard, tenant_state::TenantServicesResolver};
use andromeda_http_middleware::request_guard::RequestGuardLayer;
use axum::{
    Router,
    routing::{get, post},
};
use std::sync::Arc;

/// The complete snapshot route fragment.
pub struct SnapshotRoutes {
    /// The `/snapshots` routes with the tenant resolver bound as state.
    router: Router,
}

impl SnapshotRoutes {
    /// Construct every snapshot route with only its focused resolver. The
    /// Snapshot API itself takes no Snapshot (clause 5.5.15), so each route
    /// refuses one.
    pub fn new(resolver: Arc<dyn TenantServicesResolver<SnapshotRouteServices>>) -> SnapshotRoutes {
        let router = Router::new()
            .route(ngsi_ld_path!("/snapshots"), post(handler::create).delete(handler::purge))
            .route(
                ngsi_ld_path!("/snapshots/{snapshot_id}"),
                get(handler::get).patch(handler::update).delete(handler::delete),
            )
            .route(ngsi_ld_path!("/snapshots/{snapshot_id}/clone"), post(handler::clone))
            .with_state(resolver)
            .layer(RequestGuardLayer::new(SnapshotScopeGuard));
        SnapshotRoutes { router }
    }

    /// Consume the state-complete fragment.
    pub fn into_router(self) -> Router {
        self.router
    }
}

#[cfg(test)]
mod tests {
    use crate::{routes::SnapshotRoutes, state::SnapshotRouteServices};
    use andromeda_http_extraction::tenant_state::TenantServicesResolver;
    use andromeda_tenancy::{creation_policy::TenantCreationPolicy, error::TenancyError, tenant_ref::TenantRef};
    use axum::{
        body::Body,
        http::{Method, Request, StatusCode},
    };
    use futures::future::BoxFuture;
    use pretty_assertions::assert_ne;
    use std::{error::Error, sync::Arc};
    use tower::ServiceExt;

    struct RejectingResolver;

    impl TenantServicesResolver<SnapshotRouteServices> for RejectingResolver {
        fn resolve<'a>(
            &'a self,
            _tenant: &'a TenantRef,
            _creation_policy: TenantCreationPolicy,
        ) -> BoxFuture<'a, Result<Arc<SnapshotRouteServices>, TenancyError>> {
            Box::pin(async { Err(TenancyError::MultiTenancyDisabled) })
        }
    }

    #[tokio::test]
    async fn owns_the_complete_snapshot_inventory() -> Result<(), Box<dyn Error>> {
        let routes = SnapshotRoutes::new(Arc::new(RejectingResolver)).into_router();
        for (method, path) in [
            (Method::POST, "/ngsi-ld/v1/snapshots"),
            (Method::DELETE, "/ngsi-ld/v1/snapshots"),
            (Method::GET, "/ngsi-ld/v1/snapshots/urn:ngsi-ld:Snapshot:1"),
            (Method::PATCH, "/ngsi-ld/v1/snapshots/urn:ngsi-ld:Snapshot:1"),
            (Method::DELETE, "/ngsi-ld/v1/snapshots/urn:ngsi-ld:Snapshot:1"),
            (Method::POST, "/ngsi-ld/v1/snapshots/urn:ngsi-ld:Snapshot:1/clone"),
        ] {
            let request = Request::builder()
                .method(method.clone())
                .uri(path)
                .header("content-type", "application/json")
                .body(Body::from("{}"))?;
            let response = routes.clone().oneshot(request).await?;
            assert_ne!(response.status(), StatusCode::NOT_FOUND, "{method} {path} was not routed");
            assert_ne!(response.status(), StatusCode::METHOD_NOT_ALLOWED, "{method} {path} lost its method");
        }
        Ok(())
    }
}
