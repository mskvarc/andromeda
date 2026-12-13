//! Composition of focused registration HTTP capabilities.

use crate::{tenant_factory::BrokerTenantFactory, tenant_services::TenantServices};
use andromeda_http_extraction::{creating_tenant::CreatingTenantServicesResolver, tenant_state::TenantServicesResolver};
use andromeda_http_registration::state::RegistrationRouteServices;
use andromeda_postgresql_context_store::tenant_registry::PostgresTenantRegistry;
use andromeda_registration::registration_admission::RegistrationAdmission;
use andromeda_tenancy::{
    creation_policy::TenantCreationPolicy,
    error::TenancyError,
    runtime::{TenantRuntimeManager, lease::LeasedState},
    tenant_ref::TenantRef,
};
use futures::future::BoxFuture;
use std::sync::Arc;

/// Resolves one broker tenant and projects only registration capabilities.
pub(crate) struct BrokerRegistrationStateResolver {
    /// The process tenant runtimes; each resolution leases the tenant's state
    /// for the lifetime of the request.
    tenants: Arc<TenantRuntimeManager<PostgresTenantRegistry, BrokerTenantFactory>>,
    /// What a creating request naming a tenant not provisioned yet is judged by.
    unprovisioned: RegistrationAdmission,
}

impl BrokerRegistrationStateResolver {
    /// Construct a focused resolver over the tenant runtime manager, judging a
    /// request to a tenant not provisioned yet with `unprovisioned`.
    pub(crate) const fn new(
        tenants: Arc<TenantRuntimeManager<PostgresTenantRegistry, BrokerTenantFactory>>,
        unprovisioned: RegistrationAdmission,
    ) -> BrokerRegistrationStateResolver {
        BrokerRegistrationStateResolver { tenants, unprovisioned }
    }
}

/// The registration capabilities of the leased tenant.
fn registration_services(LeasedState { state, lease }: LeasedState<TenantServices>) -> Arc<RegistrationRouteServices> {
    Arc::new(RegistrationRouteServices::new(Arc::clone(&state.csr), state.context_hosting.clone(), lease))
}

impl TenantServicesResolver<RegistrationRouteServices> for BrokerRegistrationStateResolver {
    fn resolve<'a>(
        &'a self,
        tenant: &'a TenantRef,
        creation_policy: TenantCreationPolicy,
    ) -> BoxFuture<'a, Result<Arc<RegistrationRouteServices>, TenancyError>> {
        Box::pin(async move { Ok(registration_services(self.tenants.resolve_state(tenant, creation_policy).await?)) })
    }
}

impl CreatingTenantServicesResolver<RegistrationRouteServices> for BrokerRegistrationStateResolver {
    fn resolve_registered<'a>(&'a self, tenant: &'a TenantRef) -> BoxFuture<'a, Result<Option<Arc<RegistrationRouteServices>>, TenancyError>> {
        Box::pin(async move { Ok(self.tenants.resolve_registered_state(tenant).await?.map(registration_services)) })
    }

    fn unprovisioned_admission(&self) -> &RegistrationAdmission {
        &self.unprovisioned
    }
}
