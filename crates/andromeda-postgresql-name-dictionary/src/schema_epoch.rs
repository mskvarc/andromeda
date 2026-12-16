//! The tenant schema stamp the name caches of a tenant are warmed against.
//!
//! A tenant schema dropped and recreated under the same name comes back with
//! fresh `IDENTITY` sequences, so every name->key mapping a cache published
//! against the previous generation points at a dictionary row that no longer
//! exists. `schema_metadata.applied_at` is re-stamped by every fresh migration,
//! so it is the generation marker a cache compares against to notice that.
//!
//! Every dictionary of a tenant reads the same row, so one [`SchemaEpoch`]
//! serves them all: a write that resolves attribute and type names after an
//! idle spell waits for one read of the stamp, not one per dictionary.

use crate::name_lookup::NameLookupError;
use andromeda_postgresql_schema::tenancy::SchemaMetadata;
use andromeda_postgresql_seaquery::statement::Statement;
use chrono::{DateTime, Utc};
use sea_query::{Expr, ExprTrait, Query, SelectStatement};
use sqlx::{Executor, Postgres, postgres::PgPool};
use std::{
    future::Future,
    sync::{
        LazyLock,
        atomic::{AtomicI64, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// The instant the epoch throttle measures elapsed time from. A process-wide
/// monotonic origin lets the last-checked stamp be a relaxed atomic store
/// rather than a lock.
static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Milliseconds elapsed since [`EPOCH`].
///
/// `Duration::as_millis` reports a `u128`; the origin is a process-monotonic
/// instant, so the elapsed value cannot approach the `u64` bound and saturating
/// there is unreachable rather than a silent narrowing.
pub(crate) fn now_millis() -> u64 {
    u64::try_from(EPOCH.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// The sentinel for a schema epoch not yet read. `schema_metadata.applied_at`
/// is a wall-clock instant that only ever advances, so this floor cannot
/// collide with an observed stamp.
pub(crate) const UNKNOWN_EPOCH: i64 = i64::MIN;

/// How long a resolution trusts the established schema epoch before it re-reads
/// the tenant schema stamp to detect an out-of-band drop and recreate. The
/// window bounds how long a stale cache can serve keys of a previous schema
/// generation; the broker itself performs no drop, so only operator surgery can
/// open it, and five seconds keeps the steady-state catalogue cost negligible.
pub(crate) const EPOCH_CHECK_INTERVAL: Duration = Duration::from_secs(5);

/// The tenant schema stamp: `SELECT applied_at FROM schema_metadata WHERE
/// singleton`, the instant the broker last stamped this schema's contract.
fn schema_epoch_query() -> SelectStatement {
    Query::select()
        .column(SchemaMetadata::AppliedAt)
        .from(SchemaMetadata::Table)
        .and_where(Expr::col(SchemaMetadata::Singleton).eq(true))
        .to_owned()
}

/// Read the tenant schema stamp on the given executor, as microseconds since
/// the Unix epoch, or `None` while the schema is migrated but not yet stamped.
///
/// Taken as an executor rather than always the pool so a minting resolution can
/// probe on the connection its transaction already holds, never reaching into
/// the pool for a second connection mid-commit.
pub(crate) async fn read_schema_epoch<'e, E: Executor<'e, Database = Postgres>>(executor: E) -> Result<Option<i64>, sqlx::Error> {
    let stamped: Option<DateTime<Utc>> = schema_epoch_query().to_query_scalar().fetch_optional(executor).await?;
    Ok(stamped.map(|applied_at| applied_at.timestamp_micros()))
}

/// [`EPOCH_CHECK_INTERVAL`] in the milliseconds [`now_millis`] counts.
const EPOCH_CHECK_MILLIS: u64 = EPOCH_CHECK_INTERVAL.as_secs() * 1_000;

/// The schema generation every name dictionary of one tenant checks its
/// cached keys against.
///
/// It re-reads the tenant schema stamp at most once per
/// [`EPOCH_CHECK_INTERVAL`], whichever dictionary resolves when the check
/// falls due, and counts the stamps that replaced a known one. A dictionary
/// holding keys from before the latest replacement clears them, at its next
/// resolution, with no read of its own.
#[derive(Debug)]
pub struct SchemaEpoch {
    /// The stamp last read, as microseconds since the Unix epoch, or
    /// [`UNKNOWN_EPOCH`] while none has been read.
    stamp: AtomicI64,
    /// The [`now_millis`] reading from which the next check is due.
    next_check_at: AtomicU64,
    /// How many stamps read differed from the known stamp before them: the
    /// generations that replaced the one the tenant was warmed against.
    replacements: AtomicU64,
}

impl SchemaEpoch {
    /// An epoch with no stamp yet, its first check due one interval from now,
    /// so the dictionaries built with it serve cached hits without a read
    /// until then.
    #[must_use]
    pub fn new() -> SchemaEpoch {
        SchemaEpoch {
            stamp: AtomicI64::new(UNKNOWN_EPOCH),
            next_check_at: AtomicU64::new(now_millis().saturating_add(EPOCH_CHECK_MILLIS)),
            replacements: AtomicU64::new(0),
        }
    }

    /// Read the tenant schema stamp over `pool` and adopt it as the baseline,
    /// before the dictionaries hold any key.
    ///
    /// A later drop and recreate is then a change from a known stamp: an
    /// epoch that only learned its stamp at its first check could adopt the
    /// recreated schema's stamp while its dictionaries still hold keys of the
    /// previous generation. A schema migrated but not yet stamped leaves the
    /// stamp unknown and only defers the next check.
    ///
    /// # Errors
    ///
    /// Returns [`NameLookupError::Statement`] when the stamp read fails.
    pub async fn establish(&self, pool: &PgPool) -> Result<(), NameLookupError> {
        self.adopt(read_schema_epoch(pool).await?);
        Ok(())
    }

    /// Adopt `stamp` as the baseline and defer the next check by an interval.
    fn adopt(&self, stamp: Option<i64>) {
        if let Some(stamp) = stamp {
            self.stamp.store(stamp, Ordering::Relaxed);
        }
        self.next_check_at.store(now_millis().saturating_add(EPOCH_CHECK_MILLIS), Ordering::Relaxed);
    }

    /// How many generations have replaced the one the tenant was warmed
    /// against, re-reading the stamp through `stamp` first when the check is
    /// due.
    ///
    /// `stamp` is awaited only by the one resolution that claims a due check;
    /// every other resolution, of any dictionary of the tenant, answers from
    /// what the last check found. A minting resolution passes a read on its own
    /// connection, so it never reaches into the pool for a second connection
    /// while its transaction holds one; a read passes one on an idle
    /// connection of the pool.
    ///
    /// # Errors
    ///
    /// Returns the driver's error when the claimed read fails. The check stays
    /// deferred by an interval all the same.
    pub(crate) async fn replacements(&self, stamp: impl Future<Output = Result<Option<i64>, sqlx::Error>>) -> Result<u64, sqlx::Error> {
        let now = now_millis();
        let due = self.next_check_at.load(Ordering::Relaxed);
        // Claimed before the read is sent, so the resolutions that arrive while
        // it runs answer from the last check instead of reading again.
        let claimed = now >= due
            && self
                .next_check_at
                .compare_exchange(due, now.saturating_add(EPOCH_CHECK_MILLIS), Ordering::Relaxed, Ordering::Relaxed)
                .is_ok();
        // A schema migrated but not yet stamped says nothing about staleness,
        // so the known stamp stays as it is until one appears.
        if claimed && let Some(observed) = stamp.await? {
            let previous = self.stamp.swap(observed, Ordering::Relaxed);
            if previous != UNKNOWN_EPOCH && previous != observed {
                self.replacements.fetch_add(1, Ordering::Relaxed);
            }
        }
        Ok(self.replacements.load(Ordering::Relaxed))
    }

    /// Whether the next check is due at `now`, a [`now_millis`] reading.
    pub(crate) fn check_due(&self, now: u64) -> bool {
        now >= self.next_check_at.load(Ordering::Relaxed)
    }

    /// How many generations replaced the baseline by the last check, without
    /// a check.
    pub(crate) fn replaced(&self) -> u64 {
        self.replacements.load(Ordering::Relaxed)
    }
}

// Hand-written because the first check falls due one interval after the clock
// reads now, which a derive cannot.
impl Default for SchemaEpoch {
    fn default() -> SchemaEpoch {
        SchemaEpoch::new()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use crate::schema_epoch::{EPOCH_CHECK_INTERVAL, EPOCH_CHECK_MILLIS, SchemaEpoch, UNKNOWN_EPOCH, now_millis, schema_epoch_query};
    use sea_query::PostgresQueryBuilder;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::task::yield_now;

    impl SchemaEpoch {
        /// Make the next check due now.
        fn fall_due(&self) {
            self.next_check_at.store(0, Ordering::Relaxed);
        }
    }

    /// A tenant schema generation warmed against `baseline`, its next check
    /// due now.
    pub(crate) fn due_epoch(baseline: Option<i64>) -> Arc<SchemaEpoch> {
        let epoch = SchemaEpoch::new();
        epoch.adopt(baseline);
        epoch.fall_due();
        Arc::new(epoch)
    }

    /// A stamp read that answers `stamp` and counts itself in `reads` when it
    /// is awaited, yielding once first as a read on a connection does.
    pub(crate) async fn counted_stamp(reads: &AtomicUsize, stamp: Option<i64>) -> Result<Option<i64>, sqlx::Error> {
        yield_now().await;
        reads.fetch_add(1, Ordering::Relaxed);
        Ok(stamp)
    }

    #[test]
    fn the_schema_stamp_is_read_from_the_singleton_metadata_row() {
        let sql = schema_epoch_query().to_string(PostgresQueryBuilder);
        assert_eq!(sql, "SELECT \"applied_at\" FROM \"schema_metadata\" WHERE \"singleton\" = TRUE");
    }

    #[test]
    fn the_monotonic_clock_never_reads_as_the_unknown_epoch_sentinel() {
        let now = now_millis();
        assert!(i64::try_from(now).is_ok_and(|millis| millis != UNKNOWN_EPOCH));
    }

    #[test]
    fn the_check_interval_counts_whole_milliseconds() {
        assert_eq!(u128::from(EPOCH_CHECK_MILLIS), EPOCH_CHECK_INTERVAL.as_millis());
    }

    /// Memory answers only while no check is due, since the check reads the
    /// stamp through the pool.
    #[test]
    fn the_check_falls_due_one_interval_after_the_last() {
        let epoch = SchemaEpoch::new();
        let due = epoch.next_check_at.load(Ordering::Relaxed);
        let checked = due - EPOCH_CHECK_MILLIS;
        assert!(!epoch.check_due(checked));
        assert!(!epoch.check_due(due - 1));
        assert!(epoch.check_due(due));
    }

    #[tokio::test]
    async fn a_new_epoch_reads_no_stamp_within_its_first_interval() -> Result<(), sqlx::Error> {
        let (epoch, reads) = (SchemaEpoch::new(), AtomicUsize::new(0));
        assert_eq!(epoch.replacements(counted_stamp(&reads, Some(1))).await?, 0);
        assert_eq!(reads.load(Ordering::Relaxed), 0);
        Ok(())
    }

    /// The point of one epoch per tenant: the resolutions that follow a due
    /// check, of whichever dictionary, answer from it.
    #[tokio::test]
    async fn a_due_check_reads_the_stamp_once_for_every_resolution_that_follows() -> Result<(), sqlx::Error> {
        let (epoch, reads) = (SchemaEpoch::new(), AtomicUsize::new(0));
        epoch.adopt(Some(1));
        epoch.fall_due();
        for _ in 0..3 {
            assert_eq!(epoch.replacements(counted_stamp(&reads, Some(1))).await?, 0);
        }
        assert_eq!(reads.load(Ordering::Relaxed), 1);
        Ok(())
    }

    /// Both resolutions find the check due; only the one that claims it reads.
    #[tokio::test]
    async fn concurrent_resolutions_at_a_due_check_read_the_stamp_once() -> Result<(), sqlx::Error> {
        let (epoch, reads) = (SchemaEpoch::new(), AtomicUsize::new(0));
        epoch.adopt(Some(1));
        epoch.fall_due();
        let (first, second) = tokio::join!(
            epoch.replacements(counted_stamp(&reads, Some(1))),
            epoch.replacements(counted_stamp(&reads, Some(1)))
        );
        assert_eq!((first?, second?), (0, 0));
        assert_eq!(reads.load(Ordering::Relaxed), 1);
        Ok(())
    }

    #[tokio::test]
    async fn a_changed_stamp_counts_one_replacement() -> Result<(), sqlx::Error> {
        let (epoch, reads) = (SchemaEpoch::new(), AtomicUsize::new(0));
        epoch.adopt(Some(1));
        epoch.fall_due();
        assert_eq!(epoch.replacements(counted_stamp(&reads, Some(2))).await?, 1);
        epoch.fall_due();
        assert_eq!(
            epoch.replacements(counted_stamp(&reads, Some(2))).await?,
            1,
            "the same stamp again replaces nothing"
        );
        assert_eq!(epoch.replaced(), 1);
        Ok(())
    }

    /// A schema stamped after the tenant was warmed had no generation before
    /// it to replace.
    #[tokio::test]
    async fn the_first_stamp_after_an_unstamped_baseline_replaces_nothing() -> Result<(), sqlx::Error> {
        let (epoch, reads) = (SchemaEpoch::new(), AtomicUsize::new(0));
        epoch.adopt(None);
        epoch.fall_due();
        assert_eq!(epoch.replacements(counted_stamp(&reads, None)).await?, 0);
        epoch.fall_due();
        assert_eq!(epoch.replacements(counted_stamp(&reads, Some(1))).await?, 0);
        epoch.fall_due();
        assert_eq!(epoch.replacements(counted_stamp(&reads, Some(2))).await?, 1);
        Ok(())
    }

    #[tokio::test]
    async fn a_failed_stamp_read_is_reported_and_defers_the_next_check() {
        let (epoch, reads) = (SchemaEpoch::new(), AtomicUsize::new(0));
        epoch.fall_due();
        let failed = epoch.replacements(async { Err::<Option<i64>, _>(sqlx::Error::PoolTimedOut) }).await;
        assert!(matches!(failed, Err(sqlx::Error::PoolTimedOut)), "{failed:?}");
        assert!(epoch.replacements(counted_stamp(&reads, Some(1))).await.is_ok_and(|replaced| replaced == 0));
        assert_eq!(reads.load(Ordering::Relaxed), 0);
    }
}
