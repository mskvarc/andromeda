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

use crate::tenant_factory::{
    obligation_source::{ObligationReadError, read_due_obligations},
    open_record::TenantOpenRecord,
    subscription_services::advertised_receiver,
    wake_reading::WakeReading,
};
use andromeda_configuration::{broker_config::BrokerConfig, schema::temporal::storage::StorageDaysError};
use andromeda_ngsi_ld_lexicon::tenant_database_name::TenantDatabaseName;
use andromeda_postgresql_context_store::{
    database_standing::read_database_standing,
    pending_work::{obligation_pending_work, obligations_readable, pending_work_error},
};
use andromeda_postgresql_pool::{pending_work_failure::pending_work_failure, pool_options::configure_pool_options, tenant_probe_urls::TenantProbeUrls};
use andromeda_postgresql_temporal_store::{
    columnstore_capability::ColumnstoreSupport,
    history_due::HistorySchedule,
    history_work_probe::history_pending_work,
    retention_sweep::TemporalRetentionHorizonInvalid,
};
use andromeda_subscription_forwarding::receiver::ReceiverEndpoint;
use andromeda_temporal::storage_policy::TemporalStoragePolicy;
use andromeda_tenancy::{
    pending_work::{PendingWork, PendingWorkError, PendingWorkProbe},
    pending_work_fold::PendingWorkFold,
    tenant_existence::TenantExistence,
};
use async_trait::async_trait;
use sqlx::PgPool;
use std::{sync::Arc, time::Duration};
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

/// Reads a dormant tenant's own database for the earliest instant it has work
/// due, over one transient connection.
struct DormantTenantProbe {
    /// The bases every per-tenant probe connection is derived from.
    urls: TenantProbeUrls,
    /// How long the probe waits for its connection before it treats the
    /// backend as saturated.
    acquire_timeout: Duration,
    /// The receiver the distributed subscription side has context sources
    /// notify, `None` when it does not run.
    forwarding: Option<ReceiverEndpoint>,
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
        let pool = configure_pool_options(1, self.acquire_timeout)
            .connect(url.as_str())
            .await
            .map_err(|error| pending_work_failure(&error, database))?;
        let earliest = self.earliest_over(&pool, database).await;
        pool.close().await;
        earliest
    }
}

impl DormantTenantProbe {
    /// Vouch for the schema, then read what the tenant owes, over `pool`.
    ///
    /// A standing the last complete open left vouches for the schema and names
    /// the edition: each obligation is then read as the tenant's pacer reads
    /// it, and the reading kept for the build that follows. Any other
    /// standing, or one that cannot be read, leaves the contract to be checked
    /// and the edition to be probed with the history, and keeps nothing.
    async fn earliest_over(&self, pool: &PgPool, database: &TenantDatabaseName) -> Result<PendingWork, PendingWorkError> {
        if let Some(columnstore) = self.vouched_columnstore(pool, database).await {
            let obligations = read_due_obligations(pool, self.forwarding.as_ref(), self.history, columnstore)
                .await
                .map_err(|error| obligation_failure(error, database))?;
            self.open_record.keep_reading(database, WakeReading::finished_now(columnstore, obligations));
            return Ok(obligations.earliest().map_or(PendingWork::None, PendingWork::DueAt));
        }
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
        forwarding: advertised_receiver(&config.server),
        history: HistorySchedule::try_from(&TemporalStoragePolicy::try_from(&config.temporal.storage)?)?,
        open_record,
    }))
}
