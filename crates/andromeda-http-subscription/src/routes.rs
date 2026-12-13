//! Typed, state-complete inventory of subscription routes.

use crate::{csource_subscription, state::SubscriptionRouteServices, subscription};
use andromeda_http_extraction::{
    creating_tenant::CreatingTenantServicesResolver,
    ngsi_ld_path,
    scoped_response::SnapshotEcho,
    snapshot_scope_guard::SnapshotScopeGuard,
};
use andromeda_http_middleware::{exchange_hook::ExchangeHookLayer, request_guard::RequestGuardLayer};
use axum::{
    Router,
    routing::{get, post},
};
use std::sync::Arc;

/// The complete entity and context-source subscription route fragment.
pub struct SubscriptionRoutes {
    /// The `/subscriptions` and `/csourceSubscriptions` routes with the tenant resolver bound as state.
    router: Router,
}

impl SubscriptionRoutes {
    /// Construct subscription lifecycle routes with focused state. Entity
    /// Subscriptions belong to the Core API and take a Snapshot; Context
    /// Source Registration Subscriptions belong to the Registry API and
    /// refuse one (clause 5.5.15).
    pub fn new(resolver: Arc<dyn CreatingTenantServicesResolver<SubscriptionRouteServices>>) -> SubscriptionRoutes {
        let subscriptions = Router::new()
            .route(ngsi_ld_path!("/subscriptions"), post(subscription::create).get(subscription::query))
            .route(
                ngsi_ld_path!("/subscriptions/{subscription_id}"),
                get(subscription::get).patch(subscription::update).delete(subscription::delete),
            )
            .layer(ExchangeHookLayer::new(SnapshotEcho));
        let csource_subscriptions = Router::new()
            .route(
                ngsi_ld_path!("/csourceSubscriptions"),
                post(csource_subscription::create).get(csource_subscription::query),
            )
            .route(
                ngsi_ld_path!("/csourceSubscriptions/{subscription_id}"),
                get(csource_subscription::get)
                    .patch(csource_subscription::update)
                    .delete(csource_subscription::delete),
            )
            .layer(RequestGuardLayer::new(SnapshotScopeGuard));
        let router = subscriptions.merge(csource_subscriptions).with_state(resolver);
        SubscriptionRoutes { router }
    }

    /// Consume the state-complete route fragment.
    pub fn into_router(self) -> Router {
        self.router
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        routes::SubscriptionRoutes,
        state::{SubscriptionRouteAdmission, SubscriptionRouteServices},
    };
    use andromeda_http_extraction::{creating_tenant::CreatingTenantServicesResolver, tenant_state::TenantServicesResolver};
    use andromeda_tenancy::{creation_policy::TenantCreationPolicy, error::TenancyError, tenant_ref::TenantRef};
    use axum::{
        body::Body,
        http::{Method, Request, StatusCode},
    };
    use futures::future::BoxFuture;
    use pretty_assertions::assert_ne;
    use std::{error::Error, sync::Arc};
    use tower::ServiceExt;

    /// A resolver refusing every tenant, so no request reaches an admission.
    struct RejectingResolver;

    impl RejectingResolver {
        fn new() -> Arc<RejectingResolver> {
            Arc::new(RejectingResolver)
        }
    }

    impl TenantServicesResolver<SubscriptionRouteServices> for RejectingResolver {
        fn resolve<'a>(
            &'a self,
            _tenant: &'a TenantRef,
            _creation_policy: TenantCreationPolicy,
        ) -> BoxFuture<'a, Result<Arc<SubscriptionRouteServices>, TenancyError>> {
            Box::pin(async { Err(TenancyError::MultiTenancyDisabled) })
        }
    }

    impl CreatingTenantServicesResolver<SubscriptionRouteServices> for RejectingResolver {
        fn resolve_registered<'a>(&'a self, _tenant: &'a TenantRef) -> BoxFuture<'a, Result<Option<Arc<SubscriptionRouteServices>>, TenancyError>> {
            Box::pin(async { Err(TenancyError::MultiTenancyDisabled) })
        }

        fn unprovisioned_admission(&self) -> &SubscriptionRouteAdmission {
            panic!("a resolver refusing every tenant judges no request")
        }
    }

    #[tokio::test]
    async fn owns_subscription_route_inventory() -> Result<(), Box<dyn Error>> {
        let routes = SubscriptionRoutes::new(RejectingResolver::new()).into_router();
        for (method, path) in [
            (Method::POST, "/ngsi-ld/v1/subscriptions"),
            (Method::GET, "/ngsi-ld/v1/subscriptions"),
            (Method::GET, "/ngsi-ld/v1/subscriptions/urn:ngsi-ld:Subscription:1"),
            (Method::PATCH, "/ngsi-ld/v1/subscriptions/urn:ngsi-ld:Subscription:1"),
            (Method::DELETE, "/ngsi-ld/v1/subscriptions/urn:ngsi-ld:Subscription:1"),
            (Method::POST, "/ngsi-ld/v1/csourceSubscriptions"),
            (Method::GET, "/ngsi-ld/v1/csourceSubscriptions"),
            (Method::GET, "/ngsi-ld/v1/csourceSubscriptions/urn:ngsi-ld:Subscription:2"),
            (Method::PATCH, "/ngsi-ld/v1/csourceSubscriptions/urn:ngsi-ld:Subscription:2"),
            (Method::DELETE, "/ngsi-ld/v1/csourceSubscriptions/urn:ngsi-ld:Subscription:2"),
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
