//! Resolving a request that may create its tenant before the tenant is
//! provisioned: a tenant that exists in any form is served as a creating
//! request is, and a name the registry holds no row for is left untouched.

use crate::{
    database::TenantDatabase,
    error::TenancyError,
    runtime::{
        TenantRuntimeManager,
        admission_mode::{AdmissionMode, Admitted},
        lease::LeasedState,
        shed_report::report_shed,
    },
    state_factory::TenantStateFactory,
    tenant_ref::TenantRef,
};

impl<D: TenantDatabase, F: TenantStateFactory> TenantRuntimeManager<D, F> {
    /// The state of a tenant a creating request names, when the tenant is
    /// already known, or `None` when no tenant of that name is registered.
    ///
    /// A tenant with a cached runtime, the unnamed default and a named tenant
    /// holding any registry row are resolved exactly as
    /// [`resolve_state`](Self::resolve_state) resolves them for a request that
    /// may create its tenant, so a provisional tenant is served and a
    /// suspended one refused. For a
    /// named tenant the registry holds no row for, nothing is provisioned,
    /// built or written: the caller judges the request first and provisions
    /// the tenant through [`resolve_state`](Self::resolve_state) only once it
    /// is admitted.
    ///
    /// The registry is read at most once per cold admission, under the
    /// tenant's single-flight build lock, and never for a cached runtime.
    ///
    /// # Errors
    ///
    /// Returns [`TenancyError::MultiTenancyDisabled`] when a named tenant is
    /// addressed on a deployment that serves only the unnamed default, the
    /// failure of the registry read, and every failure of
    /// [`resolve_state`](Self::resolve_state) for a tenant that is known.
    pub async fn resolve_registered_state(&self, tenant: &TenantRef) -> Result<Option<LeasedState<F::State>>, TenancyError> {
        match report_shed(self.admit(tenant, AdmissionMode::RegisteredOnly)).await? {
            Admitted::Served(leased) => Ok(Some(leased)),
            Admitted::Unregistered(_) => Ok(None),
        }
    }
}
