//! What the broker records of each tenant database it opens completely: the
//! platform record of the database's extension versions, which every complete
//! open writes, and the standing the database held once that open's checks had
//! run, which this process remembers.
//!
//! An open, or a wake probe, that finds the standing a database held after its
//! last complete open skips every check that standing decides: the schema
//! contract, the extension updates and installations, the session defaults,
//! the pattern restatements, the history storage policy and the edition probe.
//! The memory lives as long as the process, so a new build, whose schema
//! contract and renderings may differ, checks every database once again.
//!
//! A database is remembered only once its platform record is written: the
//! wake pass loads the tenants the record shows behind the server's extension
//! versions, so a database whose record could not be written is opened
//! completely again until it is, rather than loaded for its record forever.
//!
//! The record also keeps what a wake probe last read of a database it
//! vouched for, with the probe's connection when a build follows at once,
//! until the build that follows the wake takes it.

use crate::tenant_factory::wake_reading::{WakeReading, WakeReadings};
use andromeda_ngsi_ld_lexicon::tenant_database_name::TenantDatabaseName;
use andromeda_postgresql_context_store::{
    database_standing::{DatabaseStanding, read_database_standing},
    tenant_extension_versions::PostgresTenantExtensionVersions,
};
use andromeda_postgresql_temporal_store::columnstore_capability::ColumnstoreSupport;
use dashmap::DashMap;
use sqlx::PgPool;
use std::{sync::Arc, time::Duration};
use tracing::warn;

/// How one open of a tenant database went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TenantOpening {
    /// The database held the standing its last complete open left, so no check
    /// ran and the edition is the one that open detected.
    Verified(ColumnstoreSupport),
    /// Every check ran and the edition was detected; the standing the open
    /// leaves is recorded once the runtime is built.
    Checked(ColumnstoreSupport),
}

impl TenantOpening {
    /// The columnstore support of the database's edition.
    pub(crate) const fn columnstore(self) -> ColumnstoreSupport {
        match self {
            TenantOpening::Verified(columnstore) | TenantOpening::Checked(columnstore) => columnstore,
        }
    }
}

/// What one complete open of a database left.
#[derive(Debug)]
struct VerifiedDatabase {
    /// The standing the database held once every check had run.
    standing: DatabaseStanding,
    /// The columnstore support the open detected.
    columnstore: ColumnstoreSupport,
}

/// The broker's record of the tenant databases it opened completely.
pub(crate) struct TenantOpenRecord {
    /// The platform record of the extension versions each opened database
    /// holds.
    extension_versions: Arc<PostgresTenantExtensionVersions>,
    /// What each database's last complete open in this process left.
    verified: DashMap<TenantDatabaseName, VerifiedDatabase>,
    /// What a wake probe last read of each database it vouched for.
    readings: WakeReadings,
}

impl TenantOpenRecord {
    /// A record writing its platform side to `extension_versions`, remembering
    /// nothing yet.
    pub(crate) fn new(extension_versions: Arc<PostgresTenantExtensionVersions>) -> TenantOpenRecord {
        TenantOpenRecord {
            extension_versions,
            verified: DashMap::new(),
            readings: WakeReadings::default(),
        }
    }

    /// The columnstore support `database`'s last complete open detected, when
    /// that open left `standing`; `None` when no complete open in this process
    /// left it, so every check has to run.
    pub(crate) fn verified(&self, database: &TenantDatabaseName, standing: &DatabaseStanding) -> Option<ColumnstoreSupport> {
        self.verified
            .get(database)
            .filter(|verified| verified.standing == *standing)
            .map(|verified| verified.columnstore)
    }

    /// Keep `reading`, which a wake probe took of `database` after this record
    /// vouched for its standing, for the build that follows; the pool of a
    /// reading it replaces is closed.
    pub(crate) async fn keep_reading(&self, database: &TenantDatabaseName, reading: WakeReading) {
        self.readings.keep(database, reading).await;
    }

    /// Take the reading a wake probe kept of `database`, when it finished less
    /// than `within` ago; an older one has its pool closed.
    pub(crate) async fn take_reading(&self, database: &TenantDatabaseName, within: Duration) -> Option<WakeReading> {
        self.readings.take_fresh(database, within).await
    }

    /// Record the complete open of `database`, read over `pool`, that
    /// detected `columnstore`: its extension versions on the platform, then
    /// its standing in this process.
    ///
    /// A failure only costs the next open its checks again, so it is logged
    /// and never fails the open.
    pub(crate) async fn record_checked_open(&self, database: &TenantDatabaseName, pool: &PgPool, columnstore: ColumnstoreSupport) {
        let standing = match read_database_standing(pool).await {
            Ok(standing) => standing,
            Err(error) => {
                warn!(error = %error, event = "tenant_open_standing_unread", "the opened tenant database's standing could not be read");
                return;
            }
        };
        // The record only steers which dormant tenants a wake pass brings up to
        // date, so a failed write costs at most one more load and never the open.
        if let Err(error) = self.extension_versions.record(database, &standing).await {
            warn!(error = %error, event = "tenant_extension_versions_unrecorded", "the tenant's extension versions could not be recorded");
            return;
        }
        // clone: the map owns its key, which the caller keeps.
        self.verified.insert(database.clone(), VerifiedDatabase { standing, columnstore });
    }
}
