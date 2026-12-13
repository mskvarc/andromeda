//! Typed, state-complete inventory of entity HTTP routes.

use crate::{attribute, entity, entity_operations, entity_type, state::EntityRouteServices};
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
    routing::{delete, get, patch, post, put},
};
use std::sync::Arc;
use tower::ServiceBuilder;

/// The state-complete entity route fragment consumed by current router assembly.
pub struct EntityRoutes {
    /// Router whose focused entity state has already been supplied.
    router: Router,
}

impl EntityRoutes {
    /// Construct every entity, entity-operation, type, and attribute route with
    /// a focused tenant resolver, the enabled-extension set, and how Retrieve
    /// and Query Entities read `Accept-Language`.
    ///
    /// The extension set is attached as a request extension to the `/entities`
    /// routes, and only the `DELETE /entities` handler reads it: the purge's
    /// parameter extractor has no config access, so the `purge_dataset_scope`
    /// gate is applied in the handler off this layer.
    pub fn new(
        resolver: Arc<dyn CreatingTenantServicesResolver<EntityRouteServices>>,
        enabled: EnabledExtensions,
        accept_language: AcceptLanguageReading,
    ) -> EntityRoutes {
        let snapshot_echo = ExchangeHookLayer::new(SnapshotEcho);
        let entity_routes = Router::new()
            .route(ngsi_ld_path!("/entities"), post(entity::create::create))
            .route(ngsi_ld_path!("/entities"), accept_language.negotiate(get(entity::query::query)))
            .route(ngsi_ld_path!("/entities"), delete(entity::delete_by_query::delete_by_query))
            .route(ngsi_ld_path!("/entities/{id}"), accept_language.negotiate(get(entity::retrieve::get)))
            .route(ngsi_ld_path!("/entities/{id}"), delete(entity::delete::delete))
            .route(ngsi_ld_path!("/entities/{id}"), patch(entity::merge::merge))
            .route(ngsi_ld_path!("/entities/{id}"), put(entity::replace::update))
            .route(ngsi_ld_path!("/entities/{id}/attrs"), post(entity::append_attributes::append_attrs))
            .route(ngsi_ld_path!("/entities/{id}/attrs"), patch(entity::update_attributes::update_attrs))
            .route(
                ngsi_ld_path!("/entities/{id}/attrs/{attr_id}"),
                patch(entity::partial_update_attribute::partial_update_attr),
            )
            .route(ngsi_ld_path!("/entities/{id}/attrs/{attr_id}"), delete(entity::delete_attribute::delete_attr))
            .route(ngsi_ld_path!("/entities/{id}/attrs/{attr_id}"), put(entity::replace_attribute::replace_attr))
            .layer(ServiceBuilder::new().layer(snapshot_echo).layer(Extension(enabled)));
        let other_routes = Router::new()
            .route(ngsi_ld_path!("/entityOperations/create"), post(entity_operations::create::batch_create))
            .route(ngsi_ld_path!("/entityOperations/upsert"), post(entity_operations::upsert::batch_upsert))
            .route(ngsi_ld_path!("/entityOperations/update"), post(entity_operations::update::batch_update))
            .route(ngsi_ld_path!("/entityOperations/merge"), post(entity_operations::merge::batch_merge))
            .route(ngsi_ld_path!("/entityOperations/delete"), post(entity_operations::delete::batch_delete))
            .route(
                ngsi_ld_path!("/entityOperations/query"),
                accept_language.negotiate(post(entity_operations::query::query)),
            )
            .route(ngsi_ld_path!("/types"), get(entity_type::query))
            .route(ngsi_ld_path!("/types/{type_}"), get(entity_type::get))
            .route(ngsi_ld_path!("/attributes"), get(attribute::query))
            .route(ngsi_ld_path!("/attributes/{attr_id}"), get(attribute::get))
            .layer(snapshot_echo);
        let router = entity_routes.merge(other_routes).with_state(resolver);
        EntityRoutes { router }
    }

    /// Consume the typed fragment and return its state-complete Axum router for assembly.
    pub fn into_router(self) -> Router {
        self.router
    }
}

#[cfg(test)]
mod tests {
    use crate::{routes::EntityRoutes, state::EntityRouteServices};
    use andromeda_entity::write_admission::EntityWriteAdmission;
    use andromeda_extensions::enabled::EnabledExtensions;
    use andromeda_http_extraction::{
        accept_language::AcceptLanguageReading,
        creating_tenant::CreatingTenantServicesResolver,
        tenant_state::TenantServicesResolver,
    };
    use andromeda_tenancy::{creation_policy::TenantCreationPolicy, error::TenancyError, tenant_ref::TenantRef};
    use axum::{
        body::{Body, to_bytes},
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

    impl TenantServicesResolver<EntityRouteServices> for RejectingResolver {
        fn resolve<'a>(
            &'a self,
            _tenant: &'a TenantRef,
            _creation_policy: TenantCreationPolicy,
        ) -> BoxFuture<'a, Result<Arc<EntityRouteServices>, TenancyError>> {
            Box::pin(async { Err(TenancyError::MultiTenancyDisabled) })
        }
    }

    impl CreatingTenantServicesResolver<EntityRouteServices> for RejectingResolver {
        fn resolve_registered<'a>(&'a self, _tenant: &'a TenantRef) -> BoxFuture<'a, Result<Option<Arc<EntityRouteServices>>, TenancyError>> {
            Box::pin(async { Err(TenancyError::MultiTenancyDisabled) })
        }

        fn unprovisioned_admission(&self) -> &EntityWriteAdmission {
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
    async fn complete_entity_route_inventory_is_owned_by_this_fragment() -> Result<(), Box<dyn Error>> {
        let routes = EntityRoutes::new(RejectingResolver::new(), EnabledExtensions::none(), AcceptLanguageReading::Ignored).into_router();
        for (method, path) in [
            (Method::POST, "/ngsi-ld/v1/entities"),
            (Method::GET, "/ngsi-ld/v1/entities"),
            (Method::DELETE, "/ngsi-ld/v1/entities"),
            (Method::GET, "/ngsi-ld/v1/entities/urn:ngsi-ld:Entity:1"),
            (Method::DELETE, "/ngsi-ld/v1/entities/urn:ngsi-ld:Entity:1"),
            (Method::PATCH, "/ngsi-ld/v1/entities/urn:ngsi-ld:Entity:1"),
            (Method::PUT, "/ngsi-ld/v1/entities/urn:ngsi-ld:Entity:1"),
            (Method::POST, "/ngsi-ld/v1/entities/urn:ngsi-ld:Entity:1/attrs"),
            (Method::PATCH, "/ngsi-ld/v1/entities/urn:ngsi-ld:Entity:1/attrs"),
            (Method::PATCH, "/ngsi-ld/v1/entities/urn:ngsi-ld:Entity:1/attrs/speed"),
            (Method::DELETE, "/ngsi-ld/v1/entities/urn:ngsi-ld:Entity:1/attrs/speed"),
            (Method::PUT, "/ngsi-ld/v1/entities/urn:ngsi-ld:Entity:1/attrs/speed"),
            (Method::POST, "/ngsi-ld/v1/entityOperations/create"),
            (Method::POST, "/ngsi-ld/v1/entityOperations/upsert"),
            (Method::POST, "/ngsi-ld/v1/entityOperations/update"),
            (Method::POST, "/ngsi-ld/v1/entityOperations/merge"),
            (Method::POST, "/ngsi-ld/v1/entityOperations/delete"),
            (Method::POST, "/ngsi-ld/v1/entityOperations/query"),
            (Method::GET, "/ngsi-ld/v1/types"),
            (Method::GET, "/ngsi-ld/v1/types/Vehicle"),
            (Method::GET, "/ngsi-ld/v1/attributes"),
            (Method::GET, "/ngsi-ld/v1/attributes/speed"),
        ] {
            let response = routes.clone().oneshot(request(method.clone(), path)?).await?;
            assert_ne!(response.status(), StatusCode::NOT_FOUND, "{method} {path} was not routed");
            assert_ne!(response.status(), StatusCode::METHOD_NOT_ALLOWED, "{method} {path} lost its allowed method");
        }
        Ok(())
    }

    /// Snapshot-scoped Core operations, including writes, reach the ordinary
    /// handlers with the branch target resolved at the HTTP boundary.
    #[tokio::test]
    async fn snapshot_scoped_core_operations_reach_their_handlers() -> Result<(), Box<dyn Error>> {
        let routes = EntityRoutes::new(RejectingResolver::new(), EnabledExtensions::none(), AcceptLanguageReading::Ignored).into_router();
        for (method, path) in [
            (Method::POST, "/ngsi-ld/v1/entities"),
            (Method::PATCH, "/ngsi-ld/v1/entities/urn:ngsi-ld:Entity:1"),
            (Method::DELETE, "/ngsi-ld/v1/entities/urn:ngsi-ld:Entity:1/attrs/speed"),
            (Method::POST, "/ngsi-ld/v1/entityOperations/upsert"),
            (Method::GET, "/ngsi-ld/v1/entities"),
            (Method::POST, "/ngsi-ld/v1/entityOperations/query"),
            (Method::GET, "/ngsi-ld/v1/types"),
        ] {
            let mut scoped = request(method.clone(), path)?;
            scoped
                .headers_mut()
                .insert("ngsild-snapshot", http::HeaderValue::from_static("urn:ngsi-ld:Snapshot:1"));
            let response = routes.clone().oneshot(scoped).await?;
            assert_ne!(response.status(), StatusCode::UNPROCESSABLE_ENTITY, "{method} {path} must reach its handler");
        }
        Ok(())
    }

    /// Clause 6.3.4: a batch delete is an HTTP POST with a payload body, so an
    /// unsupported `Content-Type` is "just a 415 HTTP status code (without any
    /// payload body)", and it holds before the addressed tenant is resolved.
    #[tokio::test]
    async fn a_batch_delete_with_an_unsupported_media_type_is_the_bare_415() -> Result<(), Box<dyn Error>> {
        let routes = EntityRoutes::new(RejectingResolver::new(), EnabledExtensions::none(), AcceptLanguageReading::Ignored).into_router();
        for content_type in [Some("application/xml"), Some("text/plain"), None] {
            let mut builder = Request::builder()
                .method(Method::POST)
                .uri("/ngsi-ld/v1/entityOperations/delete")
                .header("content-length", "2");
            if let Some(content_type) = content_type {
                builder = builder.header("content-type", content_type);
            }

            let response = routes.clone().oneshot(builder.body(Body::from("[]"))?).await?;

            pretty_assertions::assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE, "{content_type:?}");
            let body = to_bytes(response.into_body(), usize::MAX).await?;
            assert!(body.is_empty(), "clause 6.3.4 forbids a payload body on a 415: {body:?}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn methods_outside_the_inventory_are_rejected() -> Result<(), Box<dyn Error>> {
        let routes = EntityRoutes::new(RejectingResolver::new(), EnabledExtensions::none(), AcceptLanguageReading::Ignored).into_router();
        for (method, path) in [
            (Method::PATCH, "/ngsi-ld/v1/entities"),
            (Method::PUT, "/ngsi-ld/v1/entities"),
            (Method::POST, "/ngsi-ld/v1/types"),
            (Method::DELETE, "/ngsi-ld/v1/attributes/speed"),
            (Method::GET, "/ngsi-ld/v1/entityOperations/create"),
        ] {
            let response = routes.clone().oneshot(request(method, path)?).await?;
            pretty_assertions::assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
        }
        Ok(())
    }
}
