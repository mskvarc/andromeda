//! The dormant-tenant wake probe: every store answering for the work it owns,
//! over one connection.
//!
//! The probe opens a single transient connection to the tenant's database,
//! through the request path for an established tenant and directly for a
//! provisional one, so it adds no permanent backend and is safe through a
//! transaction pooler. On it, the tenant's schema is vouched for first: by the
//! standing the database held after this process last opened it completely,
//! or else by the schema contract itself. The context store then answers for
//! its queues, expiries and periodic notifications, and the temporal store for
//! the history chunks its conversion and retention sweeps act on, and the
//! answers fold into the tenant's earliest work due. A probe whose standing
//! was vouched for reads each obligation as the tenant's pacer does, and keeps
//! that reading for the build of the tenant that follows a wake.
//!
//! The probe's pool is a background pool, tuned as the runtime's. A probe of
//! an established tenant that found work due as its read finished keeps the
//! pool open in its reading, since the wake builds the runtime next and the
//! build adopts it as the runtime's background pool; every other probe closes
//! it.

use crate::tenant_factory::{
    background_pool::open_background_pool,
    obligation_source::{DueObligations, ObligationReadError, read_due_obligations},
    open_record::TenantOpenRecord,
    subscription_services::placement_terms,
    wake_reading::WakeReading,
};
use andromeda_configuration::{broker_config::BrokerConfig, schema::temporal::storage::StorageDaysError};
use andromeda_ngsi_ld_lexicon::tenant_database_name::TenantDatabaseName;
use andromeda_postgresql_context_store::{
    database_standing::read_database_standing,
    pending_work::{obligation_pending_work, obligations_readable, pending_work_error},
};
use andromeda_postgresql_pool::{pending_work_failure::pending_work_failure, tenant_probe_urls::TenantProbeUrls};
use andromeda_postgresql_temporal_store::{
    columnstore_capability::ColumnstoreSupport,
    history_due::HistorySchedule,
    history_work_probe::history_pending_work,
    retention_sweep::TemporalRetentionHorizonInvalid,
};
use andromeda_subscription_forwarding::placement_terms::PlacementTerms;
use andromeda_temporal::storage_policy::TemporalStoragePolicy;
use andromeda_tenancy::{
    pending_work::{PendingWork, PendingWorkError, PendingWorkProbe},
    pending_work_fold::PendingWorkFold,
    tenant_existence::TenantExistence,
};
use async_trait::async_trait;
use sqlx::PgPool;
use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};
use thiserror::Error;

/// `temporal.storage` names no usable sweep horizon, which configuration
/// validation refuses first.
#[derive(Debug, Error)]
pub(crate) enum PendingWorkProbeError {
    /// A `temporal.storage` horizon is not a positive whole number of days.
    #[error("invalid configuration: {0}")]
    TemporalStorage(#[from] StorageDaysError),
    /// The retention horizon reaches past the representable instants.
    #[error("invalid configuration: {0}")]
    TemporalRetention(#[from] TemporalRetentionHorizonInvalid),
}

/// What becomes of a probe's pool once its read is done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProbePool {
    /// The reading kept it open for the build that follows the wake.
    HandedOff,
    /// Nothing takes it over, so the probe closes it.
    Released,
}

/// Reads a dormant tenant's own database for the earliest instant it has work
/// due, over one transient connection.
struct DormantTenantProbe {
    /// The bases every per-tenant probe connection is derived from.
    urls: TenantProbeUrls,
    /// How long the probe waits for its connection before it treats the
    /// backend as saturated.
    acquire_timeout: Duration,
    /// The terms the distributed subscription side places its copies under,
    /// `None` when it does not run.
    forwarding: Option<PlacementTerms>,
    /// The horizons the history sweeps act on.
    history: HistorySchedule,
    /// The complete opens this process recorded, whose standing vouches for a
    /// schema without the contract check, and where a probe of a vouched
    /// database keeps what it read for the build that follows.
    open_record: Arc<TenantOpenRecord>,
}

#[async_trait]
impl PendingWorkProbe for DormantTenantProbe {
    async fn earliest_pending_work(&self, database: &TenantDatabaseName, existence: TenantExistence) -> Result<PendingWork, PendingWorkError> {
        let url = self.urls.tenant_url(database, existence);
        let pool = open_background_pool(&url, self.acquire_timeout)
            .await
            .map_err(|error| pending_work_failure(&error, database))?;
        let (earliest, ending) = self.earliest_over(&pool, database, existence).await;
        match ending {
            ProbePool::HandedOff => {}
            ProbePool::Released => pool.close().await,
        }
        earliest
    }
}

impl DormantTenantProbe {
    /// Vouch for the schema, then read what the tenant owes, over `pool`,
    /// which reaches a tenant of `existence`, and say whether the reading kept
    /// the pool.
    ///
    /// A standing the last complete open left vouches for the schema and names
    /// the edition: each obligation is then read as the tenant's pacer reads
    /// it, and the reading kept for the build that follows. Any other
    /// standing, or one that cannot be read, leaves the contract to be checked
    /// and the edition to be probed with the history, and keeps nothing.
    async fn earliest_over(
        &self,
        pool: &PgPool,
        database: &TenantDatabaseName,
        existence: TenantExistence,
    ) -> (Result<PendingWork, PendingWorkError>, ProbePool) {
        let Some(columnstore) = self.vouched_columnstore(pool, database).await else {
            return (self.earliest_unvouched(pool, database).await, ProbePool::Released);
        };
        let obligations = match read_due_obligations(pool, self.forwarding.as_ref(), self.history, columnstore).await {
            Ok(obligations) => obligations,
            Err(error) => return (Err(obligation_failure(error, database)), ProbePool::Released),
        };
        let ending = handed_off(&obligations, existence, SystemTime::now());
        let kept = match ending {
            ProbePool::HandedOff => Some(pool.clone()),
            ProbePool::Released => None,
        };
        self.open_record
            .keep_reading(database, WakeReading::finished_now(columnstore, obligations, kept))
            .await;
        (Ok(obligations.earliest().map_or(PendingWork::None, PendingWork::DueAt)), ending)
    }

    /// Check the schema contract, then fold the context store's and the
    /// history's answers, over `pool`.
    async fn earliest_unvouched(&self, pool: &PgPool, database: &TenantDatabaseName) -> Result<PendingWork, PendingWorkError> {
        obligations_readable(pool, database).await?;
        PendingWorkFold::default()
            .with(obligation_pending_work(pool, database, self.forwarding.as_ref()).await)?
            .with(history_pending_work(pool, database, None, self.history).await)?
            .answer()
    }

    /// The columnstore support the record holds for the standing `database`
    /// holds now, `None` when no complete open in this process left that
    /// standing or it cannot be read.
    async fn vouched_columnstore(&self, pool: &PgPool, database: &TenantDatabaseName) -> Option<ColumnstoreSupport> {
        let standing = read_database_standing(pool).await.ok()?;
        self.open_record.verified(database, &standing)
    }
}

/// Whether a probe that read `obligations` at `now` hands its pool to the
/// build that follows.
///
/// A wake builds the runtime only for work due by the time it reads the
/// probe's answer, so the pool is kept only when something was due at `now`.
/// Only an established tenant's probe connects over the serving URL the
/// runtime's background pool uses; a provisional tenant's connects directly.
fn handed_off(obligations: &DueObligations, existence: TenantExistence, now: SystemTime) -> ProbePool {
    match (existence, obligations.earliest()) {
        (TenantExistence::Established, Some(due)) if due <= now => ProbePool::HandedOff,
        (TenantExistence::Established | TenantExistence::Provisional, Some(_) | None) => ProbePool::Released,
    }
}

/// An obligation read of `database` that failed, classified as the wake loop
/// reads a probe's failure.
fn obligation_failure(error: ObligationReadError, database: &TenantDatabaseName) -> PendingWorkError {
    match error {
        ObligationReadError::Context(error) => pending_work_error(error, database),
        ObligationReadError::History(error) => pending_work_failure(&error, database),
    }
}

/// The probe the wake loop asks for a dormant tenant's earliest due work,
/// vouching for schemas by the complete opens `open_record` holds and keeping
/// there what it read of a vouched database.
///
/// # Errors
///
/// Returns [`PendingWorkProbeError`] when `temporal.storage` names no usable
/// sweep horizon.
pub(crate) fn pending_work_probe(
    urls: TenantProbeUrls,
    config: &BrokerConfig,
    open_record: Arc<TenantOpenRecord>,
) -> Result<Arc<dyn PendingWorkProbe>, PendingWorkProbeError> {
    Ok(Arc::new(DormantTenantProbe {
        urls,
        acquire_timeout: config.database.acquire_timeout(),
        forwarding: placement_terms(&config.server, &config.federation.query),
        history: HistorySchedule::try_from(&TemporalStoragePolicy::try_from(&config.temporal.storage)?)?,
        open_record,
    }))
}

#[cfg(test)]
mod tests {
    use crate::{
        pending_work_probe::{ProbePool, handed_off},
        tenant_factory::obligation_source::{DueObligations, Obligation},
    };
    use andromeda_tenancy::tenant_existence::TenantExistence;
    use std::time::{Duration, SystemTime};

    fn now() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000)
    }

    #[test]
    fn an_established_tenant_with_work_due_hands_its_pool_to_the_build() {
        let due = DueObligations::only(Obligation::PeriodicNotification, now() - Duration::from_secs(1));
        pretty_assertions::assert_eq!(handed_off(&due, TenantExistence::Established, now()), ProbePool::HandedOff);
        let due_at_once = DueObligations::only(Obligation::PeriodicNotification, now());
        pretty_assertions::assert_eq!(handed_off(&due_at_once, TenantExistence::Established, now()), ProbePool::HandedOff);
    }

    #[test]
    fn a_probe_no_build_follows_releases_its_pool() {
        let later = DueObligations::only(Obligation::PeriodicNotification, now() + Duration::from_secs(1));
        pretty_assertions::assert_eq!(handed_off(&later, TenantExistence::Established, now()), ProbePool::Released);
        pretty_assertions::assert_eq!(handed_off(&DueObligations::default(), TenantExistence::Established, now()), ProbePool::Released);
    }

    /// A provisional tenant's probe connects directly, never over the serving
    /// URL the runtime's background pool uses.
    #[test]
    fn a_provisional_tenant_releases_its_pool_even_with_work_due() {
        let due = DueObligations::only(Obligation::SideEffect, now() - Duration::from_secs(1));
        pretty_assertions::assert_eq!(handed_off(&due, TenantExistence::Provisional, now()), ProbePool::Released);
    }
}
