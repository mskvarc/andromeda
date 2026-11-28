//! What a wake probe read of a tenant's database, kept for the build that
//! follows it.
//!
//! A wake probes a dormant tenant's database and, finding its work due,
//! builds the tenant's runtime at once. The probe has read the database's
//! standing, which the record of its last complete open vouched for, and every
//! obligation the tenant owes. The build would read both again a moment later:
//! the standing to skip its open's checks, the obligations for its pacer's
//! first verdict. A build that finds a reading the probe took within one of the
//! pacer's cadences takes it instead, as the pacer itself trusts a read for a
//! cadence after a use; an older reading is read again.

use crate::tenant_factory::obligation_source::DueObligations;
use andromeda_ngsi_ld_lexicon::tenant_database_name::TenantDatabaseName;
use andromeda_postgresql_temporal_store::columnstore_capability::ColumnstoreSupport;
use dashmap::DashMap;
use std::time::{Duration, SystemTime};
use tokio::time::Instant;

/// What one probe read of a tenant database whose standing the record of its
/// last complete open vouched for.
#[derive(Clone, Debug)]
pub(crate) struct WakeReading {
    /// The columnstore support the record holds for the vouched standing.
    pub(crate) columnstore: ColumnstoreSupport,
    /// When each obligation falls due, as the probe read them.
    pub(crate) obligations: DueObligations,
    /// The monotonic instant the read finished at.
    pub(crate) read_at: Instant,
    /// The wall-clock instant the read finished at.
    pub(crate) read_at_wall: SystemTime,
}

impl WakeReading {
    /// A reading of `obligations` on an edition of `columnstore` support,
    /// finished now.
    pub(crate) fn finished_now(columnstore: ColumnstoreSupport, obligations: DueObligations) -> WakeReading {
        WakeReading {
            columnstore,
            obligations,
            read_at: Instant::now(),
            read_at_wall: SystemTime::now(),
        }
    }
}

/// The latest probe reading of each tenant database, until a build takes it.
#[derive(Debug, Default)]
pub(crate) struct WakeReadings {
    /// The latest reading of each database.
    readings: DashMap<TenantDatabaseName, WakeReading>,
}

impl WakeReadings {
    /// Keep `reading` as the latest of `database`.
    pub(crate) fn keep(&self, database: &TenantDatabaseName, reading: WakeReading) {
        // clone: the map owns its key, which the probe keeps.
        self.readings.insert(database.clone(), reading);
    }

    /// Take the latest reading of `database` when it finished less than
    /// `within` ago; an older one is dropped.
    pub(crate) fn take_fresh(&self, database: &TenantDatabaseName, within: Duration) -> Option<WakeReading> {
        self.readings
            .remove(database)
            .map(|(_, reading)| reading)
            .filter(|reading| reading.read_at.elapsed() < within)
    }
}

#[cfg(test)]
mod tests {
    use crate::tenant_factory::{
        obligation_source::DueObligations,
        wake_reading::{WakeReading, WakeReadings},
    };
    use andromeda_ngsi_ld_lexicon::tenant_database_name::TenantDatabaseName;
    use andromeda_postgresql_temporal_store::columnstore_capability::ColumnstoreSupport;
    use std::time::Duration;
    use tokio::time::advance;

    fn database() -> TenantDatabaseName {
        TenantDatabaseName::from("andromeda_tenant_acme".to_string())
    }

    #[tokio::test(start_paused = true)]
    async fn a_reading_younger_than_the_bound_is_taken_once() {
        let readings = WakeReadings::default();
        readings.keep(&database(), WakeReading::finished_now(ColumnstoreSupport::Absent, DueObligations::default()));
        advance(Duration::from_secs(4)).await;

        assert!(readings.take_fresh(&database(), Duration::from_secs(5)).is_some());
        assert!(readings.take_fresh(&database(), Duration::from_secs(5)).is_none(), "a reading serves one build");
    }

    #[tokio::test(start_paused = true)]
    async fn a_reading_as_old_as_the_bound_is_dropped() {
        let readings = WakeReadings::default();
        readings.keep(&database(), WakeReading::finished_now(ColumnstoreSupport::Absent, DueObligations::default()));
        advance(Duration::from_secs(5)).await;

        assert!(readings.take_fresh(&database(), Duration::from_secs(5)).is_none());
        assert!(readings.take_fresh(&database(), Duration::from_secs(60)).is_none(), "the stale reading is gone");
    }
}
