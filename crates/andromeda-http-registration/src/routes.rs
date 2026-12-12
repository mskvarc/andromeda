//! Typed, state-complete inventory of context-source registration routes.

use crate::{handler, state::RegistrationRouteServices};
use andromeda_http_extraction::{ngsi_ld_path, snapshot_scope_guard::SnapshotScopeGuard, tenant_state::TenantServicesResolver};
use andromeda_http_middleware::request_guard::RequestGuardLayer;
use axum::{
    Router,
    routing::{get, post},
};
use std::sync::Arc;

/// The complete context-source registration route fragment.
pub struct RegistrationRoutes {
    /// The `/csourceRegistrations` routes with the tenant resolver bound as state.
    router: Router,
}

impl RegistrationRoutes {
    /// Construct every registration route with its focused resolver. The
    /// Registry API takes no Snapshot (clause 5.5.15), so each route refuses
    /// one. No route reads `Accept-Language`: the clause 4.15 language filter
    /// converts the `LanguageProperty` Attributes of Entities, and a
    /// registration holds none (Table 5.2.9-1).
    pub fn new(resolver: Arc<dyn TenantServicesResolver<RegistrationRouteServices>>) -> RegistrationRoutes {
        let router = Router::new()
            .route(ngsi_ld_path!("/csourceRegistrations"), post(handler::create).get(handler::query))
            .route(
                ngsi_ld_path!("/csourceRegistrations/{registration_id}"),
                get(handler::get).patch(handler::update).delete(handler::delete),
            )
            .with_state(resolver)
            .layer(RequestGuardLayer::new(SnapshotScopeGuard));
        RegistrationRoutes { router }
    }

    /// Consume the state-complete route fragment.
    pub fn into_router(self) -> Router {
        self.router
    }
}

#[cfg(test)]
mod tests {
    use crate::{routes::RegistrationRoutes, state::RegistrationRouteServices};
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

    impl TenantServicesResolver<RegistrationRouteServices> for RejectingResolver {
        fn resolve<'a>(
            &'a self,
            _tenant: &'a TenantRef,
            _creation_policy: TenantCreationPolicy,
        ) -> BoxFuture<'a, Result<Arc<RegistrationRouteServices>, TenancyError>> {
            Box::pin(async { Err(TenancyError::MultiTenancyDisabled) })
        }
    }

    #[tokio::test]
    async fn owns_the_complete_registration_inventory() -> Result<(), Box<dyn Error>> {
        let routes = RegistrationRoutes::new(Arc::new(RejectingResolver)).into_router();
        for (method, path) in [
            (Method::POST, "/ngsi-ld/v1/csourceRegistrations"),
            (Method::GET, "/ngsi-ld/v1/csourceRegistrations"),
            (Method::GET, "/ngsi-ld/v1/csourceRegistrations/urn:ngsi-ld:ContextSourceRegistration:1"),
            (Method::PATCH, "/ngsi-ld/v1/csourceRegistrations/urn:ngsi-ld:ContextSourceRegistration:1"),
            (Method::DELETE, "/ngsi-ld/v1/csourceRegistrations/urn:ngsi-ld:ContextSourceRegistration:1"),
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
