//! Typed, state-complete inventory of Entity Map routes.

use crate::{handler, query_creation, state::EntityMapRouteServices};
use andromeda_extensions::enabled::EnabledExtensions;
use andromeda_http_extraction::{ngsi_ld_path, snapshot_scope_guard::SnapshotScopeGuard, tenant_state::TenantServicesResolver};
use andromeda_http_middleware::request_guard::RequestGuardLayer;
use andromeda_http_temporal::extension_gate::TemporalExtensionGate;
use axum::{Extension, Router, routing::get};
use std::sync::Arc;
use tower::ServiceBuilder;

/// Current and temporal Entity Map route fragments.
pub struct EntityMapRoutes {
    /// The `/entityMaps` and `/temporal/entityMaps` routes with the tenant resolver bound as state.
    router: Router,
}

impl EntityMapRoutes {
    /// Construct all Entity Map routes with focused state, the temporal ones
    /// admitting their query by the `enabled` extensions as the temporal query
    /// routes do (clause 5.14.5.4). An entity map serves only distributed
    /// operations and an operation on a Snapshot is always local
    /// (clause 5.5.15), so each route refuses a Snapshot.
    pub fn new(resolver: Arc<dyn TenantServicesResolver<EntityMapRouteServices>>, enabled: EnabledExtensions) -> EntityMapRoutes {
        let snapshot_refusal = RequestGuardLayer::new(SnapshotScopeGuard);
        let current_routes = Router::new()
            .route(
                ngsi_ld_path!("/entityMaps"),
                get(query_creation::create_from_query).post(query_creation::create_from_query_post),
            )
            .route(
                ngsi_ld_path!("/entityMaps/{entity_map_id}"),
                get(handler::get).patch(handler::update).delete(handler::delete),
            )
            .layer(snapshot_refusal);
        let temporal_routes = Router::new()
            .route(
                ngsi_ld_path!("/temporal/entityMaps"),
                get(query_creation::create_temporal_from_query).post(query_creation::create_temporal_from_query_post),
            )
            .layer(
                ServiceBuilder::new()
                    .layer(snapshot_refusal)
                    .layer(Extension(TemporalExtensionGate::new(enabled))),
            );
        let router = current_routes.merge(temporal_routes).with_state(resolver);
        EntityMapRoutes { router }
    }

    /// Consume both state-complete route fragments.
    pub fn into_router(self) -> Router {
        self.router
    }
}

#[cfg(test)]
mod tests {
    use crate::{routes::EntityMapRoutes, state::EntityMapRouteServices};
    use andromeda_extensions::enabled::EnabledExtensions;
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

    impl TenantServicesResolver<EntityMapRouteServices> for RejectingResolver {
        fn resolve<'a>(
            &'a self,
            _tenant: &'a TenantRef,
            _creation_policy: TenantCreationPolicy,
        ) -> BoxFuture<'a, Result<Arc<EntityMapRouteServices>, TenancyError>> {
            Box::pin(async { Err(TenancyError::MultiTenancyDisabled) })
        }
    }

    #[tokio::test]
    async fn owns_current_and_temporal_entity_map_inventory() -> Result<(), Box<dyn Error>> {
        let routes = EntityMapRoutes::new(Arc::new(RejectingResolver), EnabledExtensions::none()).into_router();
        for (method, path) in [
            (Method::GET, "/ngsi-ld/v1/entityMaps"),
            (Method::POST, "/ngsi-ld/v1/entityMaps"),
            (Method::GET, "/ngsi-ld/v1/entityMaps/urn:ngsi-ld:EntityMap:1"),
            (Method::PATCH, "/ngsi-ld/v1/entityMaps/urn:ngsi-ld:EntityMap:1"),
            (Method::DELETE, "/ngsi-ld/v1/entityMaps/urn:ngsi-ld:EntityMap:1"),
            (Method::GET, "/ngsi-ld/v1/temporal/entityMaps"),
            (Method::POST, "/ngsi-ld/v1/temporal/entityMaps"),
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
