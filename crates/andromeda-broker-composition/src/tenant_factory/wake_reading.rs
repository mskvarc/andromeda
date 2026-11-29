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
//!
//! A probe that found work due as its read finished keeps its connection open
//! in the reading, since the wake builds the runtime next, and the build
//! adopts that pool as the runtime's background pool rather than opening
//! another. Every reading that no build takes, because a later probe took its
//! place or it grew stale, has its pool closed.

use crate::tenant_factory::obligation_source::DueObligations;
use andromeda_ngsi_ld_lexicon::tenant_database_name::TenantDatabaseName;
use andromeda_postgresql_temporal_store::columnstore_capability::ColumnstoreSupport;
use dashmap::DashMap;
use sqlx::PgPool;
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
    /// The probe's one-connection pool, still open, through the tenant's
    /// serving URL; `None` when nothing was due as the read finished, so no
    /// build follows at once and the probe closed it.
    background_pool: Option<PgPool>,
}

impl WakeReading {
    /// A reading of `obligations` on an edition of `columnstore` support,
    /// finished now, keeping `background_pool` open for the build that
    /// follows.
    pub(crate) fn finished_now(columnstore: ColumnstoreSupport, obligations: DueObligations, background_pool: Option<PgPool>) -> WakeReading {
        WakeReading {
            columnstore,
            obligations,
            read_at: Instant::now(),
            read_at_wall: SystemTime::now(),
            background_pool,
        }
    }

    /// The probe's pool the reading keeps open, for the build to adopt as the
    /// runtime's background pool.
    pub(crate) const fn background_pool(&self) -> Option<&PgPool> {
        self.background_pool.as_ref()
    }

    /// Whether the read finished less than `within` ago.
    fn is_fresh(&self, within: Duration) -> bool {
        self.read_at.elapsed() < within
    }

    /// Close the pool the reading kept, for a reading no build takes.
    async fn discard(self) {
        if let Some(pool) = self.background_pool {
            pool.close().await;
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
    /// Keep `reading` as the latest of `database`, closing the pool of the
    /// reading it replaces.
    pub(crate) async fn keep(&self, database: &TenantDatabaseName, reading: WakeReading) {
        // clone: the map owns its key, which the probe keeps.
        let replaced = self.readings.insert(database.clone(), reading);
        if let Some(replaced) = replaced {
            replaced.discard().await;
        }
    }

    /// Take the latest reading of `database` when it finished less than
    /// `within` ago.
    ///
    /// Every reading as old as `within`, of `database` or another, is dropped
    /// and its pool closed, since no build takes it any more: a probe can keep
    /// a reading for a tenant that is then never built, and the next build of
    /// any tenant closes its pool.
    pub(crate) async fn take_fresh(&self, database: &TenantDatabaseName, within: Duration) -> Option<WakeReading> {
        let taken = self.readings.remove(database).map(|(_, reading)| reading);
        // clone: the keys are removed once the iteration has let go of the map.
        let stale: Vec<TenantDatabaseName> = self
            .readings
            .iter()
            .filter(|entry| !entry.value().is_fresh(within))
            .map(|entry| entry.key().clone())
            .collect();
        for key in stale {
            if let Some((_, reading)) = self.readings.remove_if(&key, |_, reading| !reading.is_fresh(within)) {
                reading.discard().await;
            }
        }
        match taken {
            Some(reading) if reading.is_fresh(within) => Some(reading),
            Some(stale) => {
                stale.discard().await;
                None
            }
            None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::tenant_factory::{
        background_pool::background_pool_options,
        obligation_source::DueObligations,
        wake_reading::{WakeReading, WakeReadings},
    };
    use andromeda_ngsi_ld_lexicon::tenant_database_name::TenantDatabaseName;
    use andromeda_postgresql_temporal_store::columnstore_capability::ColumnstoreSupport;
    use sqlx::PgPool;
    use std::time::Duration;
    use tokio::time::advance;

    fn database() -> TenantDatabaseName {
        TenantDatabaseName::from("andromeda_tenant_acme".to_string())
    }

    /// A background pool that never connects.
    fn unconnected_pool() -> PgPool {
        background_pool_options()
            .connect_lazy("postgres://unreachable.invalid/andromeda_tenant_acme")
            .expect("a lazy pool")
    }

    fn reading(pool: Option<PgPool>) -> WakeReading {
        WakeReading::finished_now(ColumnstoreSupport::Absent, DueObligations::default(), pool)
    }

    #[tokio::test(start_paused = true)]
    async fn a_reading_younger_than_the_bound_is_taken_once() {
        let readings = WakeReadings::default();
        readings.keep(&database(), reading(None)).await;
        advance(Duration::from_secs(4)).await;

        assert!(readings.take_fresh(&database(), Duration::from_secs(5)).await.is_some());
        assert!(
            readings.take_fresh(&database(), Duration::from_secs(5)).await.is_none(),
            "a reading serves one build"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_reading_as_old_as_the_bound_is_dropped() {
        let readings = WakeReadings::default();
        readings.keep(&database(), reading(None)).await;
        advance(Duration::from_secs(5)).await;

        assert!(readings.take_fresh(&database(), Duration::from_secs(5)).await.is_none());
        assert!(
            readings.take_fresh(&database(), Duration::from_secs(60)).await.is_none(),
            "the stale reading is gone"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_fresh_reading_hands_its_open_pool_to_the_build() {
        let readings = WakeReadings::default();
        let pool = unconnected_pool();
        readings.keep(&database(), reading(Some(pool.clone()))).await;

        let taken = readings.take_fresh(&database(), Duration::from_secs(5)).await.expect("the fresh reading");

        assert!(
            taken.background_pool().is_some_and(|kept| !kept.is_closed()),
            "the build adopts the probe's open pool"
        );
        assert!(!pool.is_closed());
    }

    #[tokio::test(start_paused = true)]
    async fn a_stale_reading_closes_the_pool_it_kept() {
        let readings = WakeReadings::default();
        let pool = unconnected_pool();
        readings.keep(&database(), reading(Some(pool.clone()))).await;
        advance(Duration::from_secs(5)).await;

        assert!(readings.take_fresh(&database(), Duration::from_secs(5)).await.is_none());
        assert!(pool.is_closed(), "no build adopts a stale reading's pool");
    }

    #[tokio::test(start_paused = true)]
    async fn a_build_closes_the_pool_of_every_reading_no_build_takes_any_more() {
        let readings = WakeReadings::default();
        let orphaned = unconnected_pool();
        let other = TenantDatabaseName::from("andromeda_tenant_other".to_string());
        readings.keep(&other, reading(Some(orphaned.clone()))).await;
        advance(Duration::from_secs(5)).await;
        let fresh = unconnected_pool();
        readings.keep(&database(), reading(Some(fresh.clone()))).await;

        assert!(readings.take_fresh(&database(), Duration::from_secs(5)).await.is_some());

        assert!(orphaned.is_closed(), "the reading of a tenant never built is closed by the next build");
        assert!(!fresh.is_closed(), "the taken reading's pool stays open for its build");
        assert!(
            readings.take_fresh(&other, Duration::from_secs(60)).await.is_none(),
            "the orphaned reading is gone"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_replaced_reading_closes_the_pool_it_kept() {
        let readings = WakeReadings::default();
        let replaced = unconnected_pool();
        let latest = unconnected_pool();
        readings.keep(&database(), reading(Some(replaced.clone()))).await;
        readings.keep(&database(), reading(Some(latest.clone()))).await;

        assert!(replaced.is_closed(), "the replaced reading's pool is closed");
        assert!(!latest.is_closed(), "the latest reading's pool stays open for the build");
    }
}
