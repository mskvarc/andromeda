//! The connections of a tenant pool one class of requests may hold.
//!
//! A holder of a share takes a permit before its connection, so no more
//! holders hold connections at once than the share admits, and the rest of the
//! pool stays free of them. A tenant pool has two shares.
//!
//! - The read share admits what the [`WriteReserve`] leaves to read requests.
//!   A write takes its connection from the pool directly and so always finds
//!   the reserve. Reads that a write makes are the write's, and take the pool
//!   directly too.
//! - The reserve share admits what the [`WriteReserve`] keeps, for the writes
//!   that queue on one row lock, so however many of them wait on the lock they
//!   hold no more of the pool than the reserve.
//!
//! Waiting for the permit and for the connection share one acquire deadline,
//! the pool's own, so a saturated share is shed as the same
//! [`sqlx::Error::PoolTimedOut`] a saturated pool is. A holder whose first
//! connection was lost waits for a second one within what is left of the same
//! deadline. A share admits at least one holder, so no request waits on a
//! share that can never admit it.
//!
//! A planned read runs its statement as the statement's [`StatementPlanning`]
//! asks, so every store plans a gated or value-dependent statement the same
//! way. A statement whose planning the share's [`PlannedSessions`] serve runs
//! alone on one of them when one is idle; any other statement whose planning
//! sets anything runs in a transaction of its own on a connection of the pool.
//! The share's permits admit holders of both together, so the planned sessions
//! add connections to the tenant but no concurrent reads. A planned statement
//! that a write makes as well as a read request runs on the whole pool's
//! [`PoolLane`]: it takes no permit, so a write never waits on the read share,
//! and takes an idle planned session as a read does, so the sessions' own
//! bound still holds.
//!
//! Every holder takes an idle connection without the probe an acquire runs,
//! and waits for one the pool probes or opens only when none is idle. Its
//! first exchange is the probe: a read whose idle connection turns out lost
//! runs once more on a probed one, and a transaction whose `BEGIN` finds it
//! lost begins once more on a probed one.

use crate::{
    acquire_deadline::AcquireDeadline,
    connection_origin::ConnectionOrigin,
    idle_checkout::idle_or_probed,
    planned_connection::PlannedConnection,
    planned_sessions::PlannedSessions,
    rerun::Rerun,
};
use andromeda_configuration::schema::database::write_reserve::WriteReserve;
use andromeda_postgresql_seaquery::{committing_statement::CommittingStatement, statement_planning::StatementPlanning, transaction::TransactionStart};
use derive_more::{Deref, DerefMut};
use sqlx::{Decode, PgPool, Postgres, Transaction, Type, pool::PoolConnection};
use std::{future::Future, sync::Arc, time::Duration};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::timeout,
};

/// Which connections of a tenant pool a statement may run on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PoolLane {
    /// Any connection, for a write, every read a write makes, and every read
    /// that writes make as well as read requests.
    Whole,
    /// Only the connections the write reserve leaves to read requests.
    Reads,
}

/// One class of requests' share of a tenant pool.
///
/// Cloning shares the permits, so every store of a tenant draws one class of
/// requests from one share.
#[derive(Clone, Debug)]
pub struct PoolShare {
    /// The tenant pool the connections come from.
    pool: PgPool,
    /// One permit per connection the share's holders may hold at once.
    permits: Arc<Semaphore>,
    /// How many permits the share was opened with.
    admitted: usize,
    /// How long a holder waits for its permit and its connection together,
    /// the pool's own acquire deadline.
    pub(crate) acquire_timeout: Duration,
    /// The sessions one planning's statements run on alone; `None` when every
    /// planned statement sets its planning in a transaction of its own.
    planned: Option<PlannedSessions>,
}

/// A connection a holder of a share holds, where it came from, and the permit
/// it was admitted by.
///
/// Holders destructure it and drop the permit after the exchange future, which
/// owns the connection and drops it, so the connection is handed back to its
/// pool, which readies it for the next holder in a task of its own, before the
/// permit admits the next holder.
#[derive(Debug)]
pub(crate) struct SharedConnection {
    /// The pooled connection.
    pub(crate) connection: PoolConnection<Postgres>,
    /// Where the connection came from, which decides whether its holder's
    /// exchange runs again when it fails.
    pub(crate) origin: ConnectionOrigin,
    /// The permit, released once the connection has been returned.
    pub(crate) permit: OwnedSemaphorePermit,
}

/// A transaction a holder of a share runs, with the permit it was admitted by.
///
/// Statements run on it as on the connection it holds. The transaction is
/// declared first, so its connection is handed back to the pool before the
/// permit admits the next holder. Dropped without a commit, it rolls back as
/// any transaction does.
#[derive(Debug, Deref, DerefMut)]
pub struct SharedTransaction {
    /// The transaction, on a connection of the share's pool.
    #[deref(forward)]
    #[deref_mut(forward)]
    transaction: Transaction<'static, Postgres>,
    /// The permit, released once the transaction has ended.
    _permit: OwnedSemaphorePermit,
}

impl PoolShare {
    /// The share of `pool` that `reserve` leaves to read requests.
    #[must_use]
    pub fn of_reads(pool: &PgPool, reserve: WriteReserve) -> PoolShare {
        PoolShare::admitting(pool, reserve.read_connections(pool.options().get_max_connections()))
    }

    /// The share of `pool` that `reserve` keeps from read requests, for writes
    /// that queue on one row lock.
    #[must_use]
    pub fn of_reserve(pool: &PgPool, reserve: WriteReserve) -> PoolShare {
        PoolShare::admitting(pool, reserve.reserved_connections(pool.options().get_max_connections()))
    }

    /// The share of `pool` admitting `connections` holders, and at least one.
    fn admitting(pool: &PgPool, connections: u32) -> PoolShare {
        let admitted = permit_count(connections);
        PoolShare {
            pool: pool.clone(),
            permits: Arc::new(Semaphore::new(admitted)),
            admitted,
            acquire_timeout: pool.options().get_acquire_timeout(),
            planned: None,
        }
    }

    /// How many holders the share admits at once.
    #[must_use]
    pub fn admitted(&self) -> u32 {
        u32::try_from(self.admitted).unwrap_or(u32::MAX)
    }

    /// The same share, running every statement `sessions` serve on one of
    /// them.
    #[must_use]
    pub fn with_planned_sessions(self, sessions: PlannedSessions) -> PoolShare {
        PoolShare {
            planned: Some(sessions),
            ..self
        }
    }

    /// Run `read`, which only reads, once the share admits a holder, on an
    /// idle connection of the pool when one is, and once more on a probed
    /// connection when the idle one was lost.
    ///
    /// `read` owns the connection it is handed and returns the future that
    /// reads on it, as for [`read_idle`]. It may run several statements, a
    /// read transaction among them, and runs again as a whole, keeping its
    /// permit. The second connection is waited for within what is left of the
    /// acquire deadline counted from this call.
    ///
    /// # Errors
    ///
    /// Returns [`sqlx::Error::PoolTimedOut`] when no permit and connection are
    /// free within the acquire deadline, the pool's error when a connection
    /// cannot be opened, and `read`'s error otherwise. A failure that says the
    /// idle connection itself ended runs `read` again on a probed connection,
    /// and the error of that run is returned. When no probed connection is
    /// handed out in time, the lost connection's error is.
    ///
    /// [`read_idle`]: crate::idle_checkout::read_idle
    pub async fn read<T, Read, Answer>(&self, read: Read) -> Result<T, sqlx::Error>
    where
        Read: FnMut(PoolConnection<Postgres>) -> Answer,
        Answer: Future<Output = Result<T, sqlx::Error>>,
    {
        let deadline = AcquireDeadline::starting_now(self.acquire_timeout);
        let (answer, _permit) = self.exchange_admitted(deadline, read).await?;
        Ok(answer)
    }

    /// A connection for one statement planned `planning` on `lane`, once the
    /// share admits a holder on the read lane, and at once on the whole pool's:
    /// an idle planned session when the share's sessions serve that planning,
    /// and otherwise a connection of the pool, on which the statement sets its
    /// planning in a transaction of its own.
    ///
    /// A statement never waits for a planned session. When none is idle the
    /// sessions open another in the background and the statement takes the
    /// pool, so their bound and the time a session takes to open cost it the
    /// transaction's opening at most. An idle session or connection is taken
    /// without the probe an acquire runs, and only when the pool has none idle
    /// does the statement wait for one it probes or opens. A statement whose
    /// unprobed connection turns out lost runs once more on a probed one,
    /// waited for within what is left of the acquire deadline counted from
    /// this call ([`PlannedConnection::fetch`]).
    ///
    /// # Errors
    ///
    /// Returns [`sqlx::Error::PoolTimedOut`] when no permit and connection are
    /// free within the acquire deadline, and the pool's error when a
    /// connection cannot be opened.
    pub async fn acquire_planned(&self, lane: PoolLane, planning: StatementPlanning) -> Result<PlannedConnection, sqlx::Error> {
        let deadline = AcquireDeadline::starting_now(self.acquire_timeout);
        admitted_within(deadline, self.admit_planned(lane, planning, deadline)).await
    }

    /// Take `lane`'s permit, then a connection for a statement planned
    /// `planning` whose rerun waits within what is left of `deadline`.
    async fn admit_planned(&self, lane: PoolLane, planning: StatementPlanning, deadline: AcquireDeadline) -> Result<PlannedConnection, sqlx::Error> {
        let permit = self.lane_permit(lane).await?;
        let (connection, origin) = self.planned_or_idle(planning).await?;
        Ok(PlannedConnection::new(connection, origin, permit, planning, &self.pool, deadline))
    }

    /// The permit a holder on `lane` waits for: one of the share's on the read
    /// lane, none on the whole pool's, which no share admits.
    async fn lane_permit(&self, lane: PoolLane) -> Result<Option<OwnedSemaphorePermit>, sqlx::Error> {
        match lane {
            PoolLane::Reads => Ok(Some(self.permit().await?)),
            PoolLane::Whole => Ok(None),
        }
    }

    /// A connection for a statement planned `planning`: an idle planned
    /// session when the share's sessions serve the planning, else a
    /// connection of the pool as [`idle_or_probed`] takes it.
    async fn planned_or_idle(&self, planning: StatementPlanning) -> Result<(PoolConnection<Postgres>, ConnectionOrigin), sqlx::Error> {
        if let Some(sessions) = self.planned.as_ref().filter(|sessions| sessions.serves(planning)) {
            match sessions.idle() {
                Some(session) => return Ok((session, ConnectionOrigin::PlannedSession)),
                None => sessions.open_another(),
            }
        }
        idle_or_probed(&self.pool).await
    }

    /// A transaction begun as `start` sets out, once the share admits a
    /// holder, on an idle connection of the pool when one is, and once more
    /// on a probed connection when the `BEGIN` finds the idle one lost.
    ///
    /// Nothing has run on the server before the `BEGIN`, so beginning again
    /// is sound for a transaction that writes. The second connection is
    /// waited for within what is left of the acquire deadline counted from
    /// this call. The permit, the connection and the `BEGIN` with its one
    /// rerun are bounded by that deadline, so a `BEGIN` the server never
    /// answers is shed as a saturated pool is, unless the `BEGIN` takes a
    /// lock: a lock other writes hold says nothing about the pool, so it is
    /// waited for as a statement waits for one, within the statement timeout.
    ///
    /// # Errors
    ///
    /// Returns [`sqlx::Error::PoolTimedOut`] when no permit and connection are
    /// free, or a `BEGIN` taking no lock is not answered, within the acquire
    /// deadline, the pool's error when a connection cannot be opened, and the
    /// driver's error when the transaction cannot begin. A failure that says
    /// the idle connection itself ended begins again on a probed connection,
    /// and the error of that attempt is returned. When no probed connection is
    /// handed out in time, the lost connection's error is.
    pub async fn begin(&self, start: &TransactionStart) -> Result<SharedTransaction, sqlx::Error> {
        let deadline = AcquireDeadline::starting_now(self.acquire_timeout);
        let begin = self.exchange_admitted(deadline, move |connection| start.begin_holding(connection));
        let (transaction, permit) = match start.lock() {
            None => timeout(deadline.left(), begin).await.unwrap_or(Err(sqlx::Error::PoolTimedOut))?,
            Some(_lock) => begin.await?,
        };
        Ok(SharedTransaction { transaction, _permit: permit })
    }

    /// Run `exchange` once the share admits a holder, on an idle connection of
    /// the pool when one is and once more on a probed one when the idle one was
    /// lost, within what is left of `deadline`, and hand back its answer with
    /// the permit.
    ///
    /// The permit is held across the exchange and dropped after the exchange's
    /// future, which owns the connection, so the connection is returned to the
    /// pool before the permit admits the next holder.
    pub(crate) async fn exchange_admitted<T, Exchange, Answer>(
        &self,
        deadline: AcquireDeadline,
        mut exchange: Exchange,
    ) -> Result<(T, OwnedSemaphorePermit), sqlx::Error>
    where
        Exchange: FnMut(PoolConnection<Postgres>) -> Answer,
        Answer: Future<Output = Result<T, sqlx::Error>>,
    {
        let SharedConnection { connection, origin, permit } = admitted_within(deadline, self.admit_idle()).await?;
        let answer = Rerun::new(&self.pool, deadline)
            .run(connection, origin, |connection, _origin| exchange(connection))
            .await?;
        Ok((answer, permit))
    }

    /// Wait for a permit, then take a connection of the pool as
    /// [`idle_or_probed`] takes it.
    async fn admit_idle(&self) -> Result<SharedConnection, sqlx::Error> {
        let permit = self.permit().await?;
        let (connection, origin) = idle_or_probed(&self.pool).await?;
        Ok(SharedConnection { connection, origin, permit })
    }

    /// Wait for a permit of the share.
    async fn permit(&self) -> Result<OwnedSemaphorePermit, sqlx::Error> {
        Arc::clone(&self.permits).acquire_owned().await.map_err(|_closed| sqlx::Error::PoolClosed)
    }
}

/// The connection `admission` takes, a holder's or a planned statement's,
/// once it takes one within what is left of `deadline`.
///
/// # Errors
///
/// Returns [`sqlx::Error::PoolTimedOut`] when the deadline passes first, and
/// the admission's error otherwise.
async fn admitted_within<Admitted>(deadline: AcquireDeadline, admission: impl Future<Output = Result<Admitted, sqlx::Error>>) -> Result<Admitted, sqlx::Error> {
    timeout(deadline.left(), admission).await.unwrap_or(Err(sqlx::Error::PoolTimedOut))
}

impl SharedTransaction {
    /// Commit the transaction, then release the permit.
    ///
    /// # Errors
    ///
    /// Returns the driver's error when the commit fails.
    pub async fn commit(self) -> Result<(), sqlx::Error> {
        self.transaction.commit().await
    }

    /// Roll the transaction back, then release the permit.
    ///
    /// # Errors
    ///
    /// Returns the driver's error when the rollback fails.
    pub async fn rollback(self) -> Result<(), sqlx::Error> {
        self.transaction.rollback().await
    }

    /// Run `last` and commit in the one round trip that carries both, then
    /// release the permit, returning the first column of the first row `last`
    /// returns.
    ///
    /// # Errors
    ///
    /// Returns the driver's error when `last` or the commit fails, and
    /// [`sqlx::Error::RowNotFound`] when `last` returns no row.
    pub async fn commit_fetching<O>(self, last: &CommittingStatement) -> Result<O, sqlx::Error>
    where
        O: for<'row> Decode<'row, Postgres> + Type<Postgres>,
    {
        let SharedTransaction { mut transaction, _permit } = self;
        let value = last.fetch_ending(&mut transaction).await?;
        close_committed(transaction).await;
        Ok(value)
    }

    /// Run `last` and commit in the one round trip that carries both, then
    /// release the permit.
    ///
    /// # Errors
    ///
    /// Returns the driver's error when `last` or the commit fails.
    pub async fn commit_executing(self, last: &CommittingStatement) -> Result<(), sqlx::Error> {
        let SharedTransaction { mut transaction, _permit } = self;
        last.execute_ending(&mut transaction).await?;
        close_committed(transaction).await;
        Ok(())
    }
}

/// Close the empty transaction a [`CommittingStatement`] leaves open once it
/// has committed the write before it.
///
/// The write is durable by then, so a close that fails changes nothing about
/// it. Only the connection can fail it, and the pool's release of the returned
/// connection then finds it broken and closes it.
async fn close_committed(transaction: Transaction<'static, Postgres>) {
    if let Err(error) = transaction.commit().await {
        tracing::warn!(%error, "the empty transaction after a committed write could not be closed");
    }
}

/// The permits of a share of `connections`, at least one and at most as many
/// as a semaphore can count.
fn permit_count(connections: u32) -> usize {
    usize::try_from(connections).map_or(Semaphore::MAX_PERMITS, |count| count.clamp(1, Semaphore::MAX_PERMITS))
}

#[cfg(test)]
mod tests {
    use crate::{
        planned_sessions::PlannedSessions,
        pool_options::configure_pool_options,
        pool_share::{PoolLane, PoolShare},
    };
    use andromeda_configuration::schema::database::write_reserve::WriteReserve;
    use andromeda_postgresql_seaquery::{
        advisory_lock::{LockSharing, TransactionLock},
        statement_planning::StatementPlanning,
        transaction::TransactionStart,
    };
    use pretty_assertions::assert_eq;
    use std::{sync::Arc, time::Duration};
    use tokio::time::timeout;
    use url::Url;

    fn lazy_pool(max_connections: u32) -> sqlx::PgPool {
        configure_pool_options(max_connections, Duration::from_millis(50))
            .connect_lazy("postgres://unreachable.invalid/none")
            .expect("a lazy pool")
    }

    fn reserve(percent: u8) -> WriteReserve {
        WriteReserve::try_from(percent).expect("a reserve below 100 percent")
    }

    #[tokio::test]
    async fn a_read_share_admits_the_connections_the_reserve_leaves_to_reads() {
        assert_eq!(PoolShare::of_reads(&lazy_pool(32), WriteReserve::DEFAULT).permits.available_permits(), 24);
        assert_eq!(PoolShare::of_reads(&lazy_pool(2), WriteReserve::DEFAULT).permits.available_permits(), 2);
    }

    #[tokio::test]
    async fn a_reserve_share_admits_the_connections_the_reserve_keeps() {
        assert_eq!(PoolShare::of_reserve(&lazy_pool(32), WriteReserve::DEFAULT).permits.available_permits(), 8);
        assert_eq!(PoolShare::of_reserve(&lazy_pool(4), WriteReserve::DEFAULT).permits.available_permits(), 1);
    }

    #[tokio::test]
    async fn a_share_of_no_connections_still_admits_one_holder() {
        assert_eq!(PoolShare::of_reserve(&lazy_pool(2), WriteReserve::DEFAULT).permits.available_permits(), 1);
        assert_eq!(PoolShare::of_reserve(&lazy_pool(32), reserve(0)).permits.available_permits(), 1);
    }

    #[tokio::test]
    async fn a_clone_draws_on_the_same_permits() {
        let share = PoolShare::of_reads(&lazy_pool(4), WriteReserve::DEFAULT);
        let clone = share.clone();
        let held = Arc::clone(&share.permits).try_acquire_owned().expect("a free permit");
        assert_eq!(clone.permits.available_permits(), 2);
        drop(held);
        assert_eq!(clone.permits.available_permits(), 3);
    }

    #[tokio::test]
    async fn a_read_waiting_past_the_acquire_deadline_is_shed_as_a_saturated_pool() {
        let share = PoolShare::of_reads(&lazy_pool(1), WriteReserve::DEFAULT);
        let held = Arc::clone(&share.permits).try_acquire_owned().expect("the one permit");
        let refused = share.read(|_connection| async { Ok(()) }).await;
        assert!(matches!(refused, Err(sqlx::Error::PoolTimedOut)), "{refused:?}");
        drop(held);
        assert_eq!(share.permits.available_permits(), 1);
    }

    #[tokio::test]
    async fn a_planned_statement_waits_for_the_permits_the_whole_share_draws_on() {
        let share = PoolShare::of_reads(&lazy_pool(4), WriteReserve::DEFAULT);
        let sessions = PlannedSessions::generic_serial(
            &Url::parse("postgres://unreachable.invalid/none").expect("a connection URL"),
            share.admitted(),
            Duration::from_millis(50),
        )
        .expect("a lazily opened pool");
        let share = share.with_planned_sessions(sessions);
        let held: Vec<_> = (0..3).map(|_| Arc::clone(&share.permits).try_acquire_owned().expect("a free permit")).collect();
        let refused = share.acquire_planned(PoolLane::Reads, StatementPlanning::GenericSerial).await;
        assert!(matches!(refused, Err(sqlx::Error::PoolTimedOut)), "{refused:?}");
        drop(held);
        assert_eq!(share.permits.available_permits(), 3);
    }

    #[tokio::test]
    async fn only_a_holder_on_the_read_lane_waits_for_a_permit_of_the_share() {
        let share = PoolShare::of_reads(&lazy_pool(1), WriteReserve::DEFAULT);
        let held = Arc::clone(&share.permits).try_acquire_owned().expect("the one permit");
        assert!(share.lane_permit(PoolLane::Whole).await.expect("no permit to wait for").is_none());
        assert!(timeout(Duration::from_millis(50), share.lane_permit(PoolLane::Reads)).await.is_err());
        drop(held);
        let permit = share.lane_permit(PoolLane::Reads).await.expect("the freed permit");
        assert!(permit.is_some());
        assert_eq!(share.permits.available_permits(), 0);
    }

    #[tokio::test]
    async fn a_transaction_waiting_past_the_acquire_deadline_is_shed_as_a_saturated_pool() {
        let share = PoolShare::of_reserve(&lazy_pool(4), WriteReserve::DEFAULT);
        let held = Arc::clone(&share.permits).try_acquire_owned().expect("the one permit");
        let refused = share.begin(&TransactionStart::default()).await;
        assert!(matches!(refused, Err(sqlx::Error::PoolTimedOut)), "{refused:?}");
        drop(held);
        assert_eq!(share.permits.available_permits(), 1);
    }

    #[tokio::test]
    async fn a_transaction_taking_a_lock_waiting_past_the_acquire_deadline_for_its_permit_is_shed_as_a_saturated_pool() {
        let share = PoolShare::of_reserve(&lazy_pool(4), WriteReserve::DEFAULT);
        let held = Arc::clone(&share.permits).try_acquire_owned().expect("the one permit");
        let locked = TransactionStart::default().with_lock(TransactionLock::new("tenant.claims", LockSharing::Exclusive));
        let refused = timeout(Duration::from_secs(5), share.begin(&locked))
            .await
            .expect("an answer within the acquire deadline");
        assert!(matches!(refused, Err(sqlx::Error::PoolTimedOut)), "{refused:?}");
        drop(held);
        assert_eq!(share.permits.available_permits(), 1);
    }
}
