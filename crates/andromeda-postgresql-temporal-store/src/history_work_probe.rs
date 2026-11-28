//! Answering the wake loop for the history a dormant tenant owes its sweeps.
//!
//! The conversion and retention sweeps run as tasks of a loaded tenant, so a
//! tenant no request loads would keep its aged chunks in the rowstore and its
//! expired history in storage. This answer reports when the tenant's history
//! next falls due ([`crate::history_due`]), and the wake loop loads the tenant
//! then, as it does for any other obligation. It reads over the connection the
//! wake loop's probe opens.

use crate::{
    columnstore_capability::ColumnstoreSupport,
    history_due::{HistorySchedule, earliest_history_due},
};
use andromeda_ngsi_ld_lexicon::tenant_database_name::TenantDatabaseName;
use andromeda_postgresql_pool::pending_work_failure::pending_work_failure;
use andromeda_tenancy::pending_work::{PendingWork, PendingWorkError};
use chrono::{DateTime, Utc};
use sqlx::{PgConnection, PgPool};
use std::time::SystemTime;

/// When the history of the database behind `pool` next owes a sweep work,
/// under `schedule`, as the answer the wake loop folds.
///
/// `columnstore` is the edition's columnstore support when an earlier read
/// established it, and `None` when the edition is still to be probed.
///
/// # Errors
///
/// Returns the read's failure classified as saturation, a gone database, or a
/// genuine fault.
pub async fn history_pending_work(
    pool: &PgPool,
    database: &TenantDatabaseName,
    columnstore: Option<ColumnstoreSupport>,
    schedule: HistorySchedule,
) -> Result<PendingWork, PendingWorkError> {
    let due = match pool.acquire().await {
        Ok(mut connection) => history_due_over(&mut connection, columnstore, schedule).await,
        Err(error) => Err(error),
    };
    due.map(|due| due.map_or(PendingWork::None, |due| PendingWork::DueAt(SystemTime::from(due))))
        .map_err(|error| pending_work_failure(&error, database))
}

/// The earliest instant the history owes a sweep work, over `connection`,
/// probing the edition first when `columnstore` does not name it.
async fn history_due_over(
    connection: &mut PgConnection,
    columnstore: Option<ColumnstoreSupport>,
    schedule: HistorySchedule,
) -> Result<Option<DateTime<Utc>>, sqlx::Error> {
    let support = match columnstore {
        Some(support) => support,
        None => ColumnstoreSupport::detect(&mut *connection).await?,
    };
    earliest_history_due(connection, support, schedule).await
}
