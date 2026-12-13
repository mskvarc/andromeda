//! Composition of focused subscription HTTP capabilities.

use crate::{routes::context_target::BrokerSnapshotTargetResolver, tenant_factory::BrokerTenantFactory, tenant_services::TenantServices};
use andromeda_http_extraction::{
    context_target::SnapshotTargetResolver,
    creating_tenant::CreatingTenantServicesResolver,
    tenant_state::TenantServicesResolver,
};
use andromeda_http_subscription::state::{SubscriptionRouteAdmission, SubscriptionRouteServices};
use andromeda_postgresql_context_store::tenant_registry::PostgresTenantRegistry;
use andromeda_tenancy::{
    creation_policy::TenantCreationPolicy,
    error::TenancyError,
    runtime::{TenantRuntimeManager, lease::LeasedState},
    tenant_ref::TenantRef,
};
use futures::future::BoxFuture;
use std::sync::Arc;

/// Resolves one broker tenant and projects only subscription capabilities.
pub(crate) struct BrokerSubscriptionStateResolver {
    /// The process tenant runtimes; each resolution leases the tenant's state
    /// for the lifetime of the request.
    tenants: Arc<TenantRuntimeManager<PostgresTenantRegistry, BrokerTenantFactory>>,
    /// What a creating request naming a tenant not provisioned yet is judged by.
    unprovisioned: SubscriptionRouteAdmission,
}

impl BrokerSubscriptionStateResolver {
    /// Construct a focused resolver over the tenant runtime manager, judging a
    /// request to a tenant not provisioned yet with `unprovisioned`.
    pub(crate) const fn new(
        tenants: Arc<TenantRuntimeManager<PostgresTenantRegistry, BrokerTenantFactory>>,
        unprovisioned: SubscriptionRouteAdmission,
    ) -> BrokerSubscriptionStateResolver {
        BrokerSubscriptionStateResolver { tenants, unprovisioned }
    }
}

/// The subscription capabilities of the leased tenant.
fn subscription_services(LeasedState { state, lease }: LeasedState<TenantServices>) -> Arc<SubscriptionRouteServices> {
    let snapshot_targets: Arc<dyn SnapshotTargetResolver> = Arc::new(BrokerSnapshotTargetResolver::new(Arc::clone(&state.snapshots)));
    let admission = SubscriptionRouteAdmission {
        subscriptions: Arc::clone(state.subscriptions.admission()),
        csource_subscriptions: Arc::clone(state.csr_subscriptions.admission()),
    };
    Arc::new(
        SubscriptionRouteServices::builder()
            .runtime_lease(lease)
            .live_target(state.live_target.clone())
            .snapshot_targets(snapshot_targets)
            .subscriptions(Arc::clone(&state.subscriptions))
            .csource_subscriptions(Arc::clone(&state.csr_subscriptions))
            .admission(admission)
            .engine(state.entity_query.engine().clone())
            .context_hosting(state.context_hosting.clone())
            .build(),
    )
}

impl TenantServicesResolver<SubscriptionRouteServices> for BrokerSubscriptionStateResolver {
    fn resolve<'a>(
        &'a self,
        tenant: &'a TenantRef,
        creation_policy: TenantCreationPolicy,
    ) -> BoxFuture<'a, Result<Arc<SubscriptionRouteServices>, TenancyError>> {
        Box::pin(async move { Ok(subscription_services(self.tenants.resolve_state(tenant, creation_policy).await?)) })
    }
}

impl CreatingTenantServicesResolver<SubscriptionRouteServices> for BrokerSubscriptionStateResolver {
    fn resolve_registered<'a>(&'a self, tenant: &'a TenantRef) -> BoxFuture<'a, Result<Option<Arc<SubscriptionRouteServices>>, TenancyError>> {
        Box::pin(async move { Ok(self.tenants.resolve_registered_state(tenant).await?.map(subscription_services)) })
    }

    fn unprovisioned_admission(&self) -> &SubscriptionRouteAdmission {
        &self.unprovisioned
    }
}
