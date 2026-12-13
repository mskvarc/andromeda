//! Typed, state-complete inventory of temporal HTTP routes.

use crate::{extension_gate::TemporalExtensionGate, operation_query, state::TemporalRouteServices, temporal};
use andromeda_extensions::enabled::EnabledExtensions;
use andromeda_http_extraction::{
    accept_language::AcceptLanguageReading,
    creating_tenant::CreatingTenantServicesResolver,
    ngsi_ld_path,
    scoped_response::SnapshotEcho,
};
use andromeda_http_middleware::exchange_hook::ExchangeHookLayer;
use axum::{
    Extension,
    Router,
    routing::{delete, get, patch, post},
};
use std::sync::Arc;
use tower::ServiceBuilder;

/// The state-complete temporal route fragment consumed by router assembly.
pub struct TemporalRoutes {
    /// Router whose focused temporal state has already been supplied.
    router: Router,
}

impl TemporalRoutes {
    /// Construct the complete temporal route inventory with a focused tenant
    /// resolver, the enabled-extension set, and how Retrieve and Query Temporal
    /// Evolution read `Accept-Language`.
    ///
    /// `DELETE /temporal/entities` is added only when the
    /// `temporal_delete_by_query` extension is enabled; when it is not, the
    /// route is absent and the method answers `405`, exactly as a conformant
    /// broker that never implemented it does.
    pub fn new(
        resolver: Arc<dyn CreatingTenantServicesResolver<TemporalRouteServices>>,
        enabled: EnabledExtensions,
        accept_language: AcceptLanguageReading,
    ) -> TemporalRoutes {
        let mut router = Router::new()
            .route(ngsi_ld_path!("/temporal/entities"), post(temporal::create_or_update::create_or_update))
            .route(
                ngsi_ld_path!("/temporal/entities"),
                accept_language.negotiate(get(temporal::query::request::query)),
            )
            .route(
                ngsi_ld_path!("/temporal/entities/{id}"),
                accept_language.negotiate(get(temporal::retrieve::get)),
            )
            .route(ngsi_ld_path!("/temporal/entities/{id}"), delete(temporal::delete::delete))
            .route(ngsi_ld_path!("/temporal/entities/{id}/attrs"), post(temporal::add_attributes::add_attrs))
            .route(
                ngsi_ld_path!("/temporal/entities/{id}/attrs/{attr_id}"),
                delete(temporal::delete_attribute::delete_attr),
            )
            .route(
                ngsi_ld_path!("/temporal/entities/{id}/attrs/{attr_id}/{instance_id}"),
                patch(temporal::update_attribute_instance::update_attr_instance),
            )
            .route(
                ngsi_ld_path!("/temporal/entities/{id}/attrs/{attr_id}/{instance_id}"),
                delete(temporal::delete_attribute_instance::delete_attr_instance),
            )
            .route(
                ngsi_ld_path!("/temporal/entityOperations/query"),
                accept_language.negotiate(post(operation_query::query)),
            );
        if enabled.temporal_delete_by_query_enabled() {
            router = router.route(ngsi_ld_path!("/temporal/entities"), delete(temporal::delete_by_query::delete_by_query));
        }
        let router = router
            .layer(
                ServiceBuilder::new()
                    // The temporal query bindings read their parameters through
                    // the extension gate installed here: they reject
                    // `aggrGroupBy`, `groupedValues` and the join parameters
                    // when the extension defining them is off, exactly as a
                    // broker that never implemented them does.
                    .layer(Extension(TemporalExtensionGate::new(enabled)))
                    .layer(ExchangeHookLayer::new(SnapshotEcho)),
            )
            .with_state(resolver);
        TemporalRoutes { router }
    }

    /// Consume the typed fragment and return its state-complete Axum router for assembly.
    pub fn into_router(self) -> Router {
        self.router
    }
}

#[cfg(test)]
mod tests {
    use crate::{routes::TemporalRoutes, state::TemporalRouteServices};
    use andromeda_extensions::enabled::EnabledExtensions;
    use andromeda_http_extraction::{
        accept_language::AcceptLanguageReading,
        creating_tenant::CreatingTenantServicesResolver,
        tenant_state::TenantServicesResolver,
    };
    use andromeda_temporal::temporal_write_admission::TemporalWriteAdmission;
    use andromeda_tenancy::{creation_policy::TenantCreationPolicy, error::TenancyError, tenant_ref::TenantRef};
    use axum::{
        body::Body,
        http,
        http::{Method, Request, StatusCode},
    };
    use futures::future::BoxFuture;
    use std::{error::Error, sync::Arc};
    use tower::ServiceExt;

    /// A resolver refusing every tenant, so no request reaches an admission.
    struct RejectingResolver;

    impl RejectingResolver {
        fn new() -> Arc<RejectingResolver> {
            Arc::new(RejectingResolver)
        }
    }

    impl TenantServicesResolver<TemporalRouteServices> for RejectingResolver {
        fn resolve<'a>(
            &'a self,
            _tenant: &'a TenantRef,
            _creation_policy: TenantCreationPolicy,
        ) -> BoxFuture<'a, Result<Arc<TemporalRouteServices>, TenancyError>> {
            Box::pin(async { Err(TenancyError::MultiTenancyDisabled) })
        }
    }

    impl CreatingTenantServicesResolver<TemporalRouteServices> for RejectingResolver {
        fn resolve_registered<'a>(&'a self, _tenant: &'a TenantRef) -> BoxFuture<'a, Result<Option<Arc<TemporalRouteServices>>, TenancyError>> {
            Box::pin(async { Err(TenancyError::MultiTenancyDisabled) })
        }

        fn unprovisioned_admission(&self) -> &TemporalWriteAdmission {
            panic!("a resolver refusing every tenant judges no request")
        }
    }

    fn request(method: Method, path: &str) -> Result<Request<Body>, http::Error> {
        Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json")
            .body(Body::from("{}"))
    }

    #[tokio::test]
    async fn complete_temporal_route_inventory_is_owned_by_this_fragment() -> Result<(), Box<dyn Error>> {
        let routes = TemporalRoutes::new(RejectingResolver::new(), EnabledExtensions::none(), AcceptLanguageReading::Ignored).into_router();
        for (method, path) in [
            (Method::POST, "/ngsi-ld/v1/temporal/entities"),
            (Method::GET, "/ngsi-ld/v1/temporal/entities"),
            (Method::GET, "/ngsi-ld/v1/temporal/entities/urn:ngsi-ld:Entity:1"),
            (Method::DELETE, "/ngsi-ld/v1/temporal/entities/urn:ngsi-ld:Entity:1"),
            (Method::POST, "/ngsi-ld/v1/temporal/entities/urn:ngsi-ld:Entity:1/attrs"),
            (Method::DELETE, "/ngsi-ld/v1/temporal/entities/urn:ngsi-ld:Entity:1/attrs/speed"),
            (
                Method::PATCH,
                "/ngsi-ld/v1/temporal/entities/urn:ngsi-ld:Entity:1/attrs/speed/urn:ngsi-ld:Instance:1",
            ),
            (
                Method::DELETE,
                "/ngsi-ld/v1/temporal/entities/urn:ngsi-ld:Entity:1/attrs/speed/urn:ngsi-ld:Instance:1",
            ),
            (Method::POST, "/ngsi-ld/v1/temporal/entityOperations/query"),
        ] {
            let response = routes.clone().oneshot(request(method.clone(), path)?).await?;
            assert_ne!(response.status(), StatusCode::NOT_FOUND, "{method} {path} was not routed");
            assert_ne!(response.status(), StatusCode::METHOD_NOT_ALLOWED, "{method} {path} lost its allowed method");
        }
        Ok(())
    }

    #[tokio::test]
    async fn methods_outside_the_inventory_are_rejected() -> Result<(), Box<dyn Error>> {
        let routes = TemporalRoutes::new(RejectingResolver::new(), EnabledExtensions::none(), AcceptLanguageReading::Ignored).into_router();
        for (method, path) in [
            (Method::PUT, "/ngsi-ld/v1/temporal/entities"),
            (Method::POST, "/ngsi-ld/v1/temporal/entities/urn:ngsi-ld:Entity:1"),
            (Method::GET, "/ngsi-ld/v1/temporal/entityOperations/query"),
        ] {
            let response = routes.clone().oneshot(request(method, path)?).await?;
            pretty_assertions::assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
        }
        Ok(())
    }

    /// With the extension off, `DELETE /temporal/entities` is not routed and the
    /// method is refused, exactly as a conformant broker that never implemented
    /// it answers.
    #[tokio::test]
    async fn delete_by_query_is_absent_when_the_extension_is_off() -> Result<(), Box<dyn Error>> {
        let routes = TemporalRoutes::new(RejectingResolver::new(), EnabledExtensions::none(), AcceptLanguageReading::Ignored).into_router();
        let response = routes.oneshot(request(Method::DELETE, "/ngsi-ld/v1/temporal/entities")?).await?;
        pretty_assertions::assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
        Ok(())
    }

    /// With the extension on, `DELETE /temporal/entities` is routed: it reaches
    /// the handler rather than answering `404`/`405`.
    #[tokio::test]
    async fn delete_by_query_is_routed_when_the_extension_is_on() -> Result<(), Box<dyn Error>> {
        let routes = TemporalRoutes::new(RejectingResolver::new(), EnabledExtensions::all(), AcceptLanguageReading::Honoured).into_router();
        let response = routes
            .oneshot(request(Method::DELETE, "/ngsi-ld/v1/temporal/entities?type=Vehicle&drop=speed")?)
            .await?;
        assert_ne!(response.status(), StatusCode::NOT_FOUND, "DELETE /temporal/entities was not routed");
        assert_ne!(response.status(), StatusCode::METHOD_NOT_ALLOWED, "DELETE /temporal/entities lost its method");
        Ok(())
    }
}
