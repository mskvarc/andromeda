//! How a request is admitted to a named tenant's runtime by what the registry
//! holds for the tenant, and what that admission comes to.

use crate::creation_policy::TenantCreationPolicy;
use andromeda_ngsi_ld_lexicon::tenant::TenantName;

/// How admission treats a named tenant, by the registry row it holds for it.
///
/// Decided under the tenant's single-flight build lock, so the one registry
/// read a cold admission takes serves every concurrent request for the tenant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AdmissionMode {
    /// A tenant that does not exist yet is refused, as
    /// [`TenantCreationPolicy::MustExist`] asks.
    MustExist,
    /// A tenant that does not exist yet is provisioned, as
    /// [`TenantCreationPolicy::CreateOnDemand`] asks.
    CreateOnDemand,
    /// A tenant the registry holds any row for is admitted as under
    /// [`AdmissionMode::CreateOnDemand`]; a name it holds no row for is
    /// reported [`Admitted::Unregistered`], with nothing provisioned, built or
    /// written.
    RegisteredOnly,
}

impl AdmissionMode {
    /// The mode a request resolved under `policy` is admitted in.
    pub(super) const fn of(policy: TenantCreationPolicy) -> AdmissionMode {
        match policy {
            TenantCreationPolicy::MustExist => AdmissionMode::MustExist,
            TenantCreationPolicy::CreateOnDemand => AdmissionMode::CreateOnDemand,
        }
    }
}

/// What admitting a request to a tenant comes to, short of a refusal.
pub(super) enum Admitted<T> {
    /// The tenant is served: `T` is what admission has reached for it so far
    /// (its database, its runtime's lease, or its leased state).
    Served(T),
    /// The registry holds no row for the named tenant and the request was
    /// admitted under [`AdmissionMode::RegisteredOnly`]. Being unregistered is
    /// an outcome, not a failure: the caller decides what it means.
    Unregistered(TenantName),
}
