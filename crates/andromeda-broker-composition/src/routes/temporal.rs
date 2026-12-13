//! Composition adapters that supply focused broker capabilities to temporal HTTP routes.

use crate::{routes::context_target::BrokerSnapshotTargetResolver, tenant_factory::BrokerTenantFactory, tenant_services::TenantServices};
use andromeda_http_extraction::{
    context_target::SnapshotTargetResolver,
    creating_tenant::CreatingTenantServicesResolver,
    tenant_state::TenantServicesResolver,
};
use andromeda_http_temporal::state::TemporalRouteServices;
use andromeda_postgresql_context_store::tenant_registry::PostgresTenantRegistry;
use andromeda_temporal::temporal_write_admission::TemporalWriteAdmission;
use andromeda_tenancy::{
    creation_policy::TenantCreationPolicy,
    error::TenancyError,
    runtime::{TenantRuntimeManager, lease::LeasedState},
    tenant_ref::TenantRef,
};
use futures::future::BoxFuture;
use std::sync::Arc;

/// Resolves a complete broker tenant and projects only temporal-route capabilities from it.
pub(crate) struct BrokerTemporalStateResolver {
    /// The process tenant runtimes; each resolution leases the tenant's state
    /// for the lifetime of the request.
    tenants: Arc<TenantRuntimeManager<PostgresTenantRegistry, BrokerTenantFactory>>,
    /// What a creating request naming a tenant not provisioned yet is judged by.
    unprovisioned: TemporalWriteAdmission,
}

impl BrokerTemporalStateResolver {
    /// Construct the focused resolver over the process tenant runtime manager,
    /// judging a request to a tenant not provisioned yet with `unprovisioned`.
    pub(crate) const fn new(
        tenants: Arc<TenantRuntimeManager<PostgresTenantRegistry, BrokerTenantFactory>>,
        unprovisioned: TemporalWriteAdmission,
    ) -> BrokerTemporalStateResolver {
        BrokerTemporalStateResolver { tenants, unprovisioned }
    }
}

/// The temporal-route capabilities of the leased tenant.
fn temporal_services(LeasedState { state, lease }: LeasedState<TenantServices>) -> Arc<TemporalRouteServices> {
    let snapshot_targets: Arc<dyn SnapshotTargetResolver> = Arc::new(BrokerSnapshotTargetResolver::new(Arc::clone(&state.snapshots)));
    Arc::new(
        TemporalRouteServices::builder()
            .runtime_lease(lease)
            .temporal(Arc::clone(&state.temporal))
            .forwarding(Arc::clone(&state.forwarding))
            .entity_maps(Arc::clone(&state.entity_maps))
            .posted_queries(Arc::clone(&state.posted_queries))
            .live_target(state.live_target.clone())
            .snapshot_targets(snapshot_targets)
            .context_hosting(state.context_hosting.clone())
            .build(),
    )
}

impl TenantServicesResolver<TemporalRouteServices> for BrokerTemporalStateResolver {
    fn resolve<'a>(&'a self, tenant: &'a TenantRef, creation_policy: TenantCreationPolicy) -> BoxFuture<'a, Result<Arc<TemporalRouteServices>, TenancyError>> {
        Box::pin(async move { Ok(temporal_services(self.tenants.resolve_state(tenant, creation_policy).await?)) })
    }
}

impl CreatingTenantServicesResolver<TemporalRouteServices> for BrokerTemporalStateResolver {
    fn resolve_registered<'a>(&'a self, tenant: &'a TenantRef) -> BoxFuture<'a, Result<Option<Arc<TemporalRouteServices>>, TenancyError>> {
        Box::pin(async move { Ok(self.tenants.resolve_registered_state(tenant).await?.map(temporal_services)) })
    }

    fn unprovisioned_admission(&self) -> &TemporalWriteAdmission {
        &self.unprovisioned
    }
}
