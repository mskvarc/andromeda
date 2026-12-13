//! Where an admitted request's tenant keeps its data, read from the registry
//! once under the tenant's single-flight build lock.

use crate::{
    database::TenantDatabase,
    error::TenancyError,
    registered_tenant::RegisteredTenant,
    runtime::{
        TenantRuntimeManager,
        admission::unknown,
        admission_mode::{AdmissionMode, Admitted},
    },
    saturated_wait::SaturatedWait,
    state_factory::TenantStateFactory,
    status::TenantStatus,
    tenant_existence::TenantExistence,
    tenant_ref::TenantRef,
};
use andromeda_ngsi_ld_lexicon::tenant_database_name::TenantDatabaseName;
use std::sync::Arc;
use tokio::time::Instant;

impl<D: TenantDatabase, F: TenantStateFactory> TenantRuntimeManager<D, F> {
    /// Where a tenant's data lives and whether it exists yet, for a request
    /// admitted in `mode`.
    ///
    /// A suspended tenant is refused on the data path exactly as an absent one
    /// is (clause 5.5.10): it is never cold-loaded, so a request bearing its
    /// `NGSILD-Tenant` header sees a 404 `NonexistentTenant`, and the suspension
    /// cannot be probed by whether a request succeeds. A provisional tenant is
    /// refused the same way under [`AdmissionMode::MustExist`] until its
    /// database holds information. A request that may create the tenant
    /// provisions it, which also prepares the database of a provisional tenant
    /// whose provisioning was interrupted. The provisioning runs on its own and
    /// is waited for until `deadline`. Under [`AdmissionMode::RegisteredOnly`]
    /// a name the registry holds no row for is reported unregistered and
    /// nothing is provisioned.
    pub(super) async fn admitted_database(
        &self,
        tenant: &TenantRef,
        mode: AdmissionMode,
        deadline: Instant,
    ) -> Result<Admitted<(TenantDatabaseName, TenantExistence)>, TenancyError> {
        let TenantRef::Named(name) = tenant else {
            return Ok(Admitted::Served((self.database.default_database(), TenantExistence::Established)));
        };
        match (self.database.registered_tenant(name).await?, mode) {
            (Some(RegisteredTenant::Established(record)), AdmissionMode::MustExist | AdmissionMode::CreateOnDemand | AdmissionMode::RegisteredOnly) => {
                match record.status {
                    TenantStatus::Suspended => Err(unknown(name)),
                    TenantStatus::Active => Ok(Admitted::Served((record.database, TenantExistence::Established))),
                }
            }
            (Some(RegisteredTenant::Provisional { database }), AdmissionMode::MustExist) => {
                self.require_established(name).await?;
                Ok(Admitted::Served((database, TenantExistence::Established)))
            }
            (Some(RegisteredTenant::Provisional { .. }), AdmissionMode::CreateOnDemand | AdmissionMode::RegisteredOnly)
            | (None, AdmissionMode::CreateOnDemand) => {
                let database = Arc::clone(&self.database);
                let provisioned = name.clone();
                let work = move || async move { database.provision(&provisioned).await };
                let database = self
                    .provisioning
                    .outcome(name, tenant, deadline, SaturatedWait::Provisioning, &self.build_permits, work)
                    .await?;
                Ok(Admitted::Served((database, TenantExistence::Provisional)))
            }
            (None, AdmissionMode::MustExist) => Err(unknown(name)),
            (None, AdmissionMode::RegisteredOnly) => Ok(Admitted::Unregistered(name.clone())),
        }
    }
}
