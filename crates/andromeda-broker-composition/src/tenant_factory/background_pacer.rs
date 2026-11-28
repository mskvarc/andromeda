//! Pacing a resident tenant's timer-driven background work by what is due.
//!
//! A resident tenant runs a family of background tasks against its own
//! database, namely the `expiresAt` sweeps, Snapshot preparation recovery, the
//! durable drains (notification deliveries, side effects, temporal append
//! intents, Snapshot status notifications), the clause-5.8.6 periodic
//! notification sweeps, the clause-5.13.1 cached-`@context` invalidation, the
//! resumption of abandoned clause-5.8.1.4 subscription copy placements and the
//! updates of the companions and copies owed the current receiver, the history
//! conversion and retention sweeps, the spatial index's background catch-up,
//! the discovery census fold and the table-size gauges. Each runs on its own
//! clock (a fixed cadence, or a drain's fallback timer backing off to a
//! ceiling), and every tick touches the tenant's pool. Through a transaction
//! pooler, a touched pool keeps its server connection for the pooler's
//! `server_idle_timeout` after the tick, and a server held idle for one
//! database is not handed to another until that timeout closes it. A handful of
//! independent clocks per tenant therefore keep a server attached to every
//! cached tenant, a few hundred cached tenants pin the pooler's global cap, and
//! a tenant loaded next queues behind them until its acquire deadline sheds it.
//! That is the opposite of the intent that the fleet's backend count tracks
//! active tenants, not cached ones. A tenant loaded only to run its due work
//! would also run every pass at once, each on a connection of its own.
//!
//! The pacer lets a timer tick of a tenant nobody is using run only when the
//! obligation its pass serves is due. The tenant's obligations are read once
//! (the same read the wake loop uses to decide when a dormant tenant is next
//! owed work, which covers every durable-queue item and its retry, every
//! preparing Snapshot, every `expiresAt`, every periodic notification and the
//! history due for its sweeps), answering when each falls due, and that one
//! verdict decides for every clock of the tenant until the tenant changes or
//! the read ceiling passes: any request may have created an obligation the read
//! did not see, so a use voids the verdict, and so does every background pass
//! that ran. A tick whose obligation is due runs; any other rests until its
//! obligation falls due, and a drain resting on its fallback timer sleeps
//! exactly until then instead of polling toward it. A tenant woken for one
//! obligation therefore runs the pass that serves it and nothing else. A tenant
//! with nothing outstanding issues one read per [`QUIET_CEILING_CADENCES`]
//! cadences and nothing else.
//!
//! A tenant a request used within the last cadence already holds a
//! connection, so its ticks run without reading: a read would cost what it
//! saves. The first tick after a cadence without a use reads afresh.
//!
//! The read is single-flight. Ticks that need a read while one is in flight
//! wait for it and share its verdict, so the clocks of a tenant never queue to
//! read one after another, and no tick holds the verdict across the read: a
//! tick a recent use decides is never delayed by a slow read. The runtime
//! cache's question whether a woken tenant's work has run is answered from the
//! same verdict.
//!
//! While no request uses the tenant, its background work reaches the database
//! one transaction at a time on the [`BackgroundLane`]: the read, every pass,
//! and the work a pass hands off that [`BackgroundPacer::run_serial`] runs. A
//! tenant loaded for its due work therefore holds one connection, through a
//! transaction pooler one server, where its tasks starting together would
//! hold one each. A pass of such a tenant waits for its turn, behind a read in
//! flight too.
//!
//! Work a producer asks for is never paced: a drain pass started by a
//! commit's wake, or continuing a pass that found more work, always runs. Nor
//! is a pass that ends the sleep its own predecessor computed: a periodic
//! sweep that reported its next grid point is known to be due when that point
//! comes. Only the timers are paced, and every obligation they serve is in the
//! read ([`Obligation`] names the passes each is served by).
//!
//! The table-size gauges, the discovery census fold, the notification-delivery
//! cleanup and the spatial catch-up's fallback serve no obligation: the gauges
//! report sizes, the fold sums ledger rows, the cleanup reaps finished queue
//! rows, and the catch-up takes in what changed, and all of them move only
//! when something writes (a geo query takes in what changed itself and wakes
//! the catch-up when it finds more). They run when the tenant has been used or
//! a background pass that may write its data has run since they last ran, and
//! rest otherwise. A periodic sweep pass is not such a pass: it only selects
//! the Subscriptions due, and their evaluations record only when each was
//! notified. A freshly loaded tenant has not changed since its last runtime
//! let it go, so they wait for its first change too. The history sweeps run
//! when their chunks are due or the tenant was written since they last ran,
//! since a write leaves rows beside the chunks that age out with them.

use crate::tenant_factory::{
    background_lane::{BackgroundLane, LaneTurn},
    obligation_source::{DueObligations, Obligation, ObligationSource},
    pacer_activity::TenantActivity,
    pacer_verdict::{Owed, PassAdmission, ReadObligations, Standing, Verdict},
};
use andromeda_task_runtime::{control::DrainCause, drain_task::DrainPassOutcome, failure::TaskFailure};
use andromeda_tenancy::{pending_work::PendingWork, state_factory::RuntimeActivity};
use std::{
    future::Future,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};
use tokio::{sync::Mutex, time::Instant};

/// How many cadences a tenant with nothing outstanding rests before it reads
/// its obligations again.
///
/// A safety bound only: every obligation a timer serves is visible to the read,
/// and every write that creates one reaches the tenant through a request or a
/// background pass that voids the verdict. The bound caps what an obligation
/// created by any other path could wait.
pub(crate) const QUIET_CEILING_CADENCES: u32 = 16;

/// Decides, tick by tick, whether a resident tenant's timer-driven background
/// work runs.
pub(crate) struct BackgroundPacer {
    /// The longest a verdict stands without a change: [`QUIET_CEILING_CADENCES`]
    /// of the sweeps' cadence.
    ceiling: Duration,
    /// Where the obligations are read from.
    obligations: Arc<dyn ObligationSource>,
    /// The tenant's uses, changes and writes. A verdict remembers the change
    /// count it was read under, so any change since, however close in time,
    /// voids it; the work only a write can create runs only after a write.
    activity: TenantActivity,
    /// How many obligation reads have finished; the latest is the sequence
    /// number of the standing verdict.
    reads_finished: AtomicU64,
    /// The last decision, shared by every timer of the tenant so one read
    /// serves them all. Held only to read or replace it, never across a read.
    verdict: Mutex<Verdict>,
    /// Held by the one tick reading obligations; the others needing a read
    /// wait on it and then share that read's verdict.
    read_in_flight: Mutex<()>,
    /// The turn the background work of the tenant takes while nobody uses it.
    lane: BackgroundLane,
}

impl BackgroundPacer {
    /// A pacer whose recent-use window and read ceiling are measured in
    /// `cadence`, reading obligations from `obligations`.
    pub(crate) fn new(cadence: Duration, obligations: Arc<dyn ObligationSource>) -> BackgroundPacer {
        BackgroundPacer {
            ceiling: cadence.saturating_mul(QUIET_CEILING_CADENCES),
            obligations,
            activity: TenantActivity::new(cadence),
            reads_finished: AtomicU64::new(0),
            verdict: Mutex::new(Verdict::Unread),
            read_in_flight: Mutex::new(()),
            lane: BackgroundLane::new(),
        }
    }

    /// This pacer with the verdict of a read of `obligations` that finished at
    /// `read_at`, wall-clock `read_at_wall`, already in force, as if it had
    /// taken that read itself as it started.
    pub(crate) fn seeded(self, obligations: DueObligations, read_at: Instant, read_at_wall: SystemTime) -> BackgroundPacer {
        let verdict = Verdict::Read {
            read: 1,
            seen_changes: 0,
            due: ReadObligations::new(obligations, read_at, read_at_wall),
            until: read_at + self.ceiling,
        };
        BackgroundPacer {
            reads_finished: AtomicU64::new(1),
            verdict: Mutex::new(verdict),
            ..self
        }
    }

    /// The turn background work takes to reach the database now: the lane
    /// while nobody uses the tenant, none while a request used it within the
    /// cadence.
    async fn turn(&self) -> LaneTurn {
        if self.activity.used_within_cadence(Instant::now()) {
            return LaneTurn::open();
        }
        self.lane.serial().await
    }

    /// Run `work`, which reaches the tenant's database outside any pass (a
    /// cache a task loads as it starts, the database part of work a pass handed
    /// off), in its turn.
    pub(crate) async fn run_serial<T>(&self, work: impl Future<Output = T>) -> T {
        let _turn = self.turn().await;
        work.await
    }

    /// An observation for work only a write can create, taken now: work that
    /// runs under it through [`BackgroundPacer::run_when_written`] first runs
    /// after the tenant's next change.
    pub(crate) fn written_observation(&self) -> AtomicU64 {
        self.activity.written_observation()
    }

    /// Run one pass of work only a write can create (a sample of the tenant's
    /// table sizes, a fold of its census, a reap of finished queue rows) if
    /// the tenant may have changed since that work last ran, and do nothing
    /// otherwise.
    ///
    /// `observed` is the change count the work last ran under, owned by the
    /// work and taken from [`BackgroundPacer::written_observation`]. A pass is
    /// not itself a change: it either only reads or only removes what no
    /// obligation depends on, so counting it would have it run again on every
    /// tick.
    pub(crate) async fn run_when_written<E>(
        &self,
        observed: &AtomicU64,
        sample: impl Future<Output = Result<(), TaskFailure<E>>>,
    ) -> Result<(), TaskFailure<E>> {
        if !self.activity.written_since(observed) {
            return Ok(());
        }
        self.run_serial(sample).await
    }

    /// Run one drain pass of work only a write can create: a pass a
    /// producer's wake started, or one continuing a pass that found more work,
    /// always runs; a pass the fallback timer started runs only if the tenant
    /// may have changed since the drain's last pass under `observed`, and is
    /// otherwise reported idle without starting.
    pub(crate) async fn run_drain_pass_when_written<E>(
        &self,
        observed: &AtomicU64,
        cause: DrainCause,
        pass: impl Future<Output = Result<DrainPassOutcome, TaskFailure<E>>>,
    ) -> Result<DrainPassOutcome, TaskFailure<E>> {
        match cause {
            DrainCause::Wake | DrainCause::Continuation | DrainCause::Due => {
                self.activity.observe(observed);
                self.run_serial(pass).await
            }
            DrainCause::Fallback if self.activity.written_since(observed) => self.run_serial(pass).await,
            DrainCause::Fallback => Ok(DrainPassOutcome::Idle),
        }
    }

    /// Run `pass`, serving `obligation`, and record the change it may have made
    /// once it has finished, so a verdict read while it ran, which cannot have
    /// seen what it wrote, does not outlive it.
    async fn run_changing<T>(&self, obligation: Obligation, pass: impl Future<Output = T>) -> T {
        let outcome = self.run_serial(pass).await;
        self.activity.record_change(obligation.reach());
        outcome
    }

    /// Note that work a pass serving `obligation` handed off, and which serves
    /// that obligation after the pass returned, has ended.
    ///
    /// A periodic sweep hands each due Subscription's evaluation off, and the
    /// evaluation records the grid point it answered; a verdict read between
    /// the sweep's return and that record still holds the grid point due, and
    /// must not outlive the record.
    pub(crate) fn record_handed_off(&self, obligation: Obligation) {
        self.activity.record_change(obligation.reach());
    }

    /// Whether a tick of a pass serving `obligation` does its work.
    ///
    /// A tenant used within the cadence sweeps without reading. Otherwise the
    /// standing verdict decides, and when it has lapsed the tick reads, or
    /// waits for the read already in flight and takes its verdict.
    pub(crate) async fn admit(&self, obligation: Obligation) -> PassAdmission {
        if self.activity.used_within_cadence(Instant::now()) {
            return PassAdmission::Sweep;
        }
        self.standing().await.admission(obligation)
    }

    /// Whether anything the tenant owes is due now, by the standing verdict or
    /// a fresh read.
    pub(crate) async fn owed_now(&self) -> Owed {
        self.standing().await.owed()
    }

    /// What the tenant owes next by the verdict in force, from memory: `None`
    /// when no read stands, so only a fresh read can say.
    pub(crate) fn settled_work(&self) -> Option<PendingWork> {
        let verdict = self.verdict.try_lock().ok()?;
        verdict
            .standing_for(Instant::now(), self.activity.changes(), self.reads_finished.load(Ordering::SeqCst))?
            .pending_work()
    }

    /// What the tenant owes next, by the verdict in force or a fresh read;
    /// `None` when the read fails.
    pub(crate) async fn pending_work(&self) -> Option<PendingWork> {
        self.standing().await.pending_work()
    }

    /// The verdict in force, reading the obligations when none is.
    async fn standing(&self) -> Standing {
        let now = Instant::now();
        let reads_finished = self.reads_finished.load(Ordering::SeqCst);
        let changes = self.activity.changes();
        if let Some(standing) = self.verdict.lock().await.standing_for(now, changes, reads_finished) {
            return standing;
        }
        let _reading = self.read_in_flight.lock().await;
        if let Some(standing) = self.verdict.lock().await.standing_for(now, changes, reads_finished) {
            return standing;
        }
        self.read().await
    }

    /// Read the tenant's obligations and record the verdict.
    async fn read(&self) -> Standing {
        let seen_changes = self.activity.changes();
        let now = Instant::now();
        let due = self.run_serial(self.obligations.due_obligations()).await;
        // Taken once the read is done: an obligation it found due now carries
        // the database's clock at its statement, later than any instant taken
        // before the read.
        let (read_at, read_at_wall) = (Instant::now(), SystemTime::now());
        let mut verdict = self.verdict.lock().await;
        let read = self.reads_finished.fetch_add(1, Ordering::SeqCst) + 1;
        let (read_verdict, standing) = match due {
            Ok(obligations) => {
                let until = now + self.ceiling;
                let due = ReadObligations::new(obligations, read_at, read_at_wall);
                (
                    Verdict::Read {
                        read,
                        seen_changes,
                        due: due.clone(),
                        until,
                    },
                    Standing::Read { due, until },
                )
            }
            Err(error) => {
                tracing::warn!(%error, event = "background_pacer_obligation_read_failed");
                (Verdict::Failed { read, seen_changes }, Standing::Failed)
            }
        };
        *verdict = read_verdict;
        standing
    }

    /// Run one tick of a scheduled sweep serving `obligation` if it is
    /// admitted or the tenant may have changed since the sweep last ran under
    /// `observed`, and do nothing otherwise.
    ///
    /// For a sweep that also acts on what ages without its obligation falling
    /// due, as the history sweeps act on rows a write left beside the chunks
    /// they age out: a tenant written to sweeps on its cadence, and one nobody
    /// writes to only when its obligation is due.
    pub(crate) async fn run_when_due_or_written<E>(
        &self,
        obligation: Obligation,
        observed: &AtomicU64,
        sweep: impl Future<Output = Result<(), TaskFailure<E>>>,
    ) -> Result<(), TaskFailure<E>> {
        if !self.activity.written_since(observed) && matches!(self.admit(obligation).await, PassAdmission::Rest { .. }) {
            return Ok(());
        }
        let outcome = self.run_changing(obligation, sweep).await;
        self.activity.observe(observed);
        outcome
    }

    /// Run one tick of a scheduled sweep serving `obligation` if it is
    /// admitted, and do nothing otherwise.
    ///
    /// `sweep` is a future, so a resting tick never starts it and never touches
    /// the database; the sweep's own schedule brings the next tick.
    pub(crate) async fn run<E>(&self, obligation: Obligation, sweep: impl Future<Output = Result<(), TaskFailure<E>>>) -> Result<(), TaskFailure<E>> {
        match self.admit(obligation).await {
            PassAdmission::Sweep => self.run_changing(obligation, sweep).await,
            PassAdmission::Rest { .. } => Ok(()),
        }
    }

    /// Run one pass of a durable drain serving `obligation`.
    ///
    /// A pass a producer's wake started, one that continues a pass that found
    /// more work, and one that ends the sleep until the due instant its
    /// predecessor reported always run. A pass the fallback timer started runs
    /// only when admitted; otherwise it reports the drain rested until the rest
    /// ends, so the drain sleeps exactly until its obligation falls due rather
    /// than polling toward it.
    pub(crate) async fn run_drain_pass<E>(
        &self,
        obligation: Obligation,
        cause: DrainCause,
        pass: impl Future<Output = Result<DrainPassOutcome, TaskFailure<E>>>,
    ) -> Result<DrainPassOutcome, TaskFailure<E>> {
        match cause {
            DrainCause::Wake | DrainCause::Continuation | DrainCause::Due => self.run_changing(obligation, pass).await,
            DrainCause::Fallback => match self.admit(obligation).await {
                PassAdmission::Sweep => self.run_changing(obligation, pass).await,
                PassAdmission::Rest { until } => Ok(DrainPassOutcome::RestUntil(SystemTime::now() + until.saturating_duration_since(Instant::now()))),
            },
        }
    }
}

impl RuntimeActivity for BackgroundPacer {
    /// A request reached for or let go of the runtime: the tenant holds a
    /// connection, and what it committed may be an obligation the current
    /// verdict never saw.
    fn record_activity(&self) {
        self.activity.record_use();
    }
}

#[cfg(test)]
mod tests {
    use crate::tenant_factory::{
        background_pacer::{BackgroundPacer, QUIET_CEILING_CADENCES},
        obligation_source::{DueObligations, Obligation, ObligationReadError, ObligationSource},
        pacer_verdict::{Owed, PassAdmission},
    };
    use andromeda_task_runtime::{control::DrainCause, drain_task::DrainPassOutcome, failure::TaskFailure};
    use andromeda_tenancy::state_factory::RuntimeActivity;
    use async_trait::async_trait;
    use futures::future::join_all;
    use std::{
        convert::Infallible,
        sync::{
            Arc,
            Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        time::{Duration, SystemTime},
    };
    use strum::IntoEnumIterator;
    use tokio::{
        task::yield_now,
        time::{Instant, advance, sleep},
    };

    const CADENCE: Duration = Duration::from_secs(30);

    /// The obligation the scripted source answers for.
    const SCRIPTED: Obligation = Obligation::PeriodicNotification;

    /// An obligation source answering a scripted due offset for [`SCRIPTED`]
    /// and counting reads.
    struct ScriptedObligations {
        /// The next answer: `None` nothing due, `Some(offset)` due that long
        /// from the read, `Some(ZERO)` due now.
        due_in: Mutex<Option<Duration>>,
        /// Whether reads fail.
        failing: bool,
        /// How long each read takes.
        latency: Duration,
        /// Reads taken.
        reads: AtomicUsize,
    }

    impl ScriptedObligations {
        fn answering(due_in: Option<Duration>) -> Arc<ScriptedObligations> {
            ScriptedObligations::answering_after(due_in, Duration::ZERO)
        }

        fn answering_after(due_in: Option<Duration>, latency: Duration) -> Arc<ScriptedObligations> {
            Arc::new(ScriptedObligations {
                due_in: Mutex::new(due_in),
                failing: false,
                latency,
                reads: AtomicUsize::new(0),
            })
        }

        fn reads(&self) -> usize {
            self.reads.load(Ordering::Relaxed)
        }

        fn answer(&self, due_in: Option<Duration>) {
            *self.due_in.lock().expect("script lock") = due_in;
        }
    }

    #[async_trait]
    impl ObligationSource for ScriptedObligations {
        async fn due_obligations(&self) -> Result<DueObligations, ObligationReadError> {
            self.reads.fetch_add(1, Ordering::Relaxed);
            sleep(self.latency).await;
            if self.failing {
                return Err(ObligationReadError::History(sqlx::Error::RowNotFound));
            }
            let due_in = *self.due_in.lock().expect("script lock");
            Ok(due_in.map_or_else(DueObligations::default, |offset| DueObligations::only(SCRIPTED, SystemTime::now() + offset)))
        }
    }

    fn pacer_over(obligations: &Arc<ScriptedObligations>) -> BackgroundPacer {
        BackgroundPacer::new(CADENCE, Arc::clone(obligations) as Arc<dyn ObligationSource>)
    }

    #[tokio::test(start_paused = true)]
    async fn a_tenant_with_nothing_outstanding_rests_every_timer_on_one_read_until_the_ceiling() {
        let obligations = ScriptedObligations::answering(None);
        let pacer = pacer_over(&obligations);
        for _ in 0..QUIET_CEILING_CADENCES {
            for _ in 0..6 {
                assert!(matches!(pacer.admit(SCRIPTED).await, PassAdmission::Rest { .. }));
            }
            advance(CADENCE).await;
        }
        pretty_assertions::assert_eq!(obligations.reads(), 1, "one read serves every timer up to the ceiling");
        assert!(matches!(pacer.admit(SCRIPTED).await, PassAdmission::Rest { .. }));
        pretty_assertions::assert_eq!(obligations.reads(), 2, "the ceiling triggers the next read");
    }

    #[tokio::test(start_paused = true)]
    async fn a_tenant_rests_until_its_earliest_obligation_then_sweeps() {
        let obligations = ScriptedObligations::answering(Some(CADENCE * 3));
        let pacer = pacer_over(&obligations);
        assert!(matches!(pacer.admit(SCRIPTED).await, PassAdmission::Rest { .. }));
        advance(CADENCE * 2).await;
        assert!(matches!(pacer.admit(SCRIPTED).await, PassAdmission::Rest { .. }));
        pretty_assertions::assert_eq!(obligations.reads(), 1);
        obligations.answer(Some(Duration::ZERO));
        advance(CADENCE).await;
        pretty_assertions::assert_eq!(pacer.admit(SCRIPTED).await, PassAdmission::Sweep, "the obligation fell due");
    }

    /// Every timer of the tenant ticks on its own clock; one read decides for
    /// all of them rather than each reading for itself.
    #[tokio::test(start_paused = true)]
    async fn one_read_admits_every_timer_while_an_obligation_is_due() {
        let obligations = ScriptedObligations::answering(Some(Duration::ZERO));
        let pacer = pacer_over(&obligations);
        for _ in 0..6 {
            pretty_assertions::assert_eq!(pacer.admit(SCRIPTED).await, PassAdmission::Sweep);
        }
        pretty_assertions::assert_eq!(obligations.reads(), 1);
    }

    /// A request can create an obligation the last read never saw, so a use
    /// voids the verdict: the tenant sweeps without reading while the use is
    /// recent, and the first tick a cadence after it reads afresh.
    #[tokio::test(start_paused = true)]
    async fn a_use_voids_the_verdict_so_the_first_tick_a_cadence_later_reads_afresh() {
        let obligations = ScriptedObligations::answering(None);
        let pacer = pacer_over(&obligations);
        assert!(matches!(pacer.admit(SCRIPTED).await, PassAdmission::Rest { .. }));
        obligations.answer(Some(Duration::ZERO));
        pacer.record_activity();
        pretty_assertions::assert_eq!(pacer.admit(SCRIPTED).await, PassAdmission::Sweep, "a used tenant sweeps");
        pretty_assertions::assert_eq!(obligations.reads(), 1, "a used tenant does not read");
        advance(CADENCE).await;
        pretty_assertions::assert_eq!(pacer.admit(SCRIPTED).await, PassAdmission::Sweep);
        pretty_assertions::assert_eq!(obligations.reads(), 2);
    }

    /// A tick taken while a long request holds the runtime reads before the
    /// request commits; the request's release must void that reading, so the
    /// first read after it sees what the request committed (clause 5.8.6: a
    /// periodic subscription the request created is notified when its
    /// interval is reached, not at the read ceiling).
    #[tokio::test(start_paused = true)]
    async fn a_verdict_read_during_a_request_does_not_survive_the_request() {
        let obligations = ScriptedObligations::answering(None);
        let pacer = pacer_over(&obligations);
        pacer.record_activity(); // the request takes its lease
        advance(CADENCE).await;
        assert!(
            matches!(pacer.admit(SCRIPTED).await, PassAdmission::Rest { .. }),
            "the tick reads before the commit"
        );
        obligations.answer(Some(Duration::ZERO)); // the request commits a due obligation
        pacer.record_activity(); // the request lets its lease go
        advance(CADENCE).await;
        pretty_assertions::assert_eq!(pacer.admit(SCRIPTED).await, PassAdmission::Sweep, "the next read sees the commit");
        pretty_assertions::assert_eq!(obligations.reads(), 2);
    }

    /// A tenant a request just used holds a connection already, so no tick of
    /// any of its timers reads its obligations.
    #[tokio::test(start_paused = true)]
    async fn ten_concurrent_fallback_ticks_on_a_tenant_used_within_the_cadence_make_no_obligation_read() {
        let obligations = ScriptedObligations::answering(None);
        let pacer = pacer_over(&obligations);
        pacer.record_activity();
        let outcomes = join_all((0..10).map(|_| {
            pacer.run_drain_pass(SCRIPTED, DrainCause::Fallback, async {
                Ok::<_, TaskFailure<Infallible>>(DrainPassOutcome::Idle)
            })
        }))
        .await;
        for outcome in outcomes {
            assert!(matches!(outcome, Ok(DrainPassOutcome::Idle)), "every tick runs its pass: {outcome:?}");
        }
        pretty_assertions::assert_eq!(obligations.reads(), 0);
    }

    /// The ticks of an idle tenant that need a read while one is in flight
    /// wait for it and take its verdict instead of reading in turn.
    #[tokio::test(start_paused = true)]
    async fn ten_concurrent_fallback_ticks_on_an_idle_tenant_make_one_read_and_share_its_verdict() {
        let obligations = ScriptedObligations::answering_after(Some(CADENCE * 3), Duration::from_secs(2));
        let pacer = pacer_over(&obligations);
        let admissions = join_all((0..10).map(|_| pacer.admit(SCRIPTED))).await;
        pretty_assertions::assert_eq!(obligations.reads(), 1);
        let first = admissions.first().copied().expect("ten admissions");
        assert!(matches!(first, PassAdmission::Rest { .. }), "{first:?}");
        for admission in admissions {
            pretty_assertions::assert_eq!(admission, first, "every tick takes the one read's verdict");
        }
    }

    /// A slow read holds back no tick of a tenant a request uses: its ticks
    /// are decided by the use, and its passes, a periodic sweep's at the grid
    /// point its predecessor computed among them, run beside the read.
    #[tokio::test(start_paused = true)]
    async fn a_read_that_takes_two_seconds_delays_no_tick_of_a_used_tenant() {
        let obligations = ScriptedObligations::answering_after(None, Duration::from_secs(2));
        let pacer = Arc::new(pacer_over(&obligations));
        let reading = tokio::spawn({
            let pacer = Arc::clone(&pacer);
            async move { pacer.admit(SCRIPTED).await }
        });
        yield_now().await;
        pretty_assertions::assert_eq!(obligations.reads(), 1, "a read is in flight");
        pacer.record_activity();
        let started = Instant::now();
        let due = pacer
            .run_drain_pass(SCRIPTED, DrainCause::Due, async { Ok::<_, TaskFailure<Infallible>>(DrainPassOutcome::Idle) })
            .await;
        assert!(matches!(due, Ok(DrainPassOutcome::Idle)), "the due pass runs: {due:?}");
        pretty_assertions::assert_eq!(pacer.admit(SCRIPTED).await, PassAdmission::Sweep, "a used tenant sweeps");
        pretty_assertions::assert_eq!(Instant::now(), started, "neither tick waited for the read");
        let read = reading.await.expect("the reading tick finishes");
        assert!(matches!(read, PassAdmission::Rest { .. }), "{read:?}");
        pretty_assertions::assert_eq!(obligations.reads(), 1);
    }

    /// A pass may itself write an obligation (a delivery that failed and
    /// scheduled its retry) that a verdict read while it ran never saw. Only
    /// a pass of a tenant in use runs beside a read: it started without a
    /// turn, and the read comes once the use is a cadence old.
    #[tokio::test(start_paused = true)]
    async fn a_verdict_read_while_a_pass_ran_does_not_survive_the_pass() {
        let obligations = ScriptedObligations::answering(None);
        let pacer = pacer_over(&obligations);
        pacer.record_activity();
        let outcome = pacer
            .run_drain_pass(SCRIPTED, DrainCause::Wake, async {
                advance(CADENCE).await;
                assert!(
                    matches!(pacer.admit(SCRIPTED).await, PassAdmission::Rest { .. }),
                    "another timer reads mid-pass"
                );
                obligations.answer(Some(Duration::ZERO)); // the pass schedules a retry
                Ok::<_, TaskFailure<Infallible>>(DrainPassOutcome::Idle)
            })
            .await;
        assert!(matches!(outcome, Ok(DrainPassOutcome::Idle)), "{outcome:?}");
        pretty_assertions::assert_eq!(pacer.admit(SCRIPTED).await, PassAdmission::Sweep, "the retry is seen after the pass");
    }

    /// Work a producer asked for is never paced, even while the timers rest.
    #[tokio::test(start_paused = true)]
    async fn a_woken_or_continuing_drain_pass_runs_without_reading_obligations() {
        let obligations = ScriptedObligations::answering(None);
        let pacer = pacer_over(&obligations);
        for cause in [DrainCause::Wake, DrainCause::Continuation] {
            let outcome = pacer
                .run_drain_pass(SCRIPTED, cause, async { Ok::<_, TaskFailure<Infallible>>(DrainPassOutcome::WorkMayRemain) })
                .await;
            assert!(matches!(outcome, Ok(DrainPassOutcome::WorkMayRemain)), "{cause:?}: {outcome:?}");
        }
        pretty_assertions::assert_eq!(obligations.reads(), 0);
    }

    /// A resting drain sleeps exactly until the obligation falls due instead
    /// of polling toward it, and its pass never starts.
    #[tokio::test(start_paused = true)]
    async fn a_resting_fallback_pass_sleeps_until_the_earliest_obligation_without_running() {
        let obligations = ScriptedObligations::answering(Some(CADENCE * 3));
        let pacer = pacer_over(&obligations);
        let ran = AtomicUsize::new(0);
        let before = SystemTime::now();
        let outcome = pacer
            .run_drain_pass(SCRIPTED, DrainCause::Fallback, async {
                ran.fetch_add(1, Ordering::Relaxed);
                Ok::<_, TaskFailure<Infallible>>(DrainPassOutcome::Idle)
            })
            .await
            .expect("a resting pass cannot fail");
        let after = SystemTime::now();
        pretty_assertions::assert_eq!(ran.load(Ordering::Relaxed), 0, "a resting pass never starts");
        match outcome {
            DrainPassOutcome::RestUntil(resume) => assert!(
                resume >= before + CADENCE * 3 - Duration::from_secs(1) && resume <= after + CADENCE * 3 + Duration::from_secs(1),
                "the drain resumes when the obligation falls due"
            ),
            DrainPassOutcome::Idle | DrainPassOutcome::WorkMayRemain | DrainPassOutcome::IdleUntil(_) => {
                panic!("a resting drain reports when it resumes, got {outcome:?}")
            }
        }
    }

    /// Sizes move only when something writes, so a gauge samples only after a
    /// use or a background pass, the first sample of a freshly loaded tenant
    /// included.
    #[tokio::test(start_paused = true)]
    async fn an_observation_samples_only_after_something_may_have_written() {
        let obligations = ScriptedObligations::answering(Some(Duration::ZERO));
        let pacer = pacer_over(&obligations);
        let observed = pacer.written_observation();
        let samples = AtomicUsize::new(0);
        let sample = || async {
            samples.fetch_add(1, Ordering::Relaxed);
            Ok::<(), TaskFailure<Infallible>>(())
        };
        pacer.run_when_written(&observed, sample()).await.expect("sample");
        pretty_assertions::assert_eq!(samples.load(Ordering::Relaxed), 0, "nothing wrote since the tenant was loaded");
        pacer.record_activity();
        pacer.run_when_written(&observed, sample()).await.expect("sample");
        pacer.run_when_written(&observed, sample()).await.expect("sample");
        pretty_assertions::assert_eq!(samples.load(Ordering::Relaxed), 1, "a use may have written, once");
        pacer
            .run_drain_pass(Obligation::NotificationDelivery, DrainCause::Wake, async {
                Ok::<_, TaskFailure<Infallible>>(DrainPassOutcome::Idle)
            })
            .await
            .expect("a woken delivery pass");
        pacer.run_when_written(&observed, sample()).await.expect("sample");
        pretty_assertions::assert_eq!(samples.load(Ordering::Relaxed), 2, "a background pass may have written");
        pacer.run_when_written(&observed, sample()).await.expect("sample");
        pretty_assertions::assert_eq!(samples.load(Ordering::Relaxed), 2);
    }

    /// A periodic sweep pass only selects the Subscriptions due, and their
    /// evaluations only record when each was notified: the work a write
    /// creates does not run after them, yet the verdict they may have changed
    /// is read again.
    #[tokio::test(start_paused = true)]
    async fn a_periodic_sweep_and_its_evaluations_void_the_verdict_and_write_nothing() {
        let obligations = ScriptedObligations::answering(Some(Duration::ZERO));
        let pacer = pacer_over(&obligations);
        let observed = pacer.written_observation();
        let samples = AtomicUsize::new(0);
        let sample = || async {
            samples.fetch_add(1, Ordering::Relaxed);
            Ok::<(), TaskFailure<Infallible>>(())
        };
        pretty_assertions::assert_eq!(pacer.owed_now().await, Owed::DueNow);
        pacer
            .run_drain_pass(Obligation::PeriodicNotification, DrainCause::Wake, async {
                Ok::<_, TaskFailure<Infallible>>(DrainPassOutcome::Idle)
            })
            .await
            .expect("a woken periodic pass");
        pretty_assertions::assert_eq!(pacer.owed_now().await, Owed::DueNow, "the evaluation has not recorded its grid point");
        obligations.answer(Some(CADENCE));
        pacer.record_handed_off(Obligation::PeriodicNotification);
        pretty_assertions::assert_eq!(pacer.owed_now().await, Owed::NothingDue, "the evaluation's record is read");
        pretty_assertions::assert_eq!(obligations.reads(), 3);
        pacer.run_when_written(&observed, sample()).await.expect("sample");
        pretty_assertions::assert_eq!(samples.load(Ordering::Relaxed), 0, "nothing was written");
    }

    /// A drain serving no obligation runs a fallback pass only once something
    /// may have written, and a woken pass always.
    #[tokio::test(start_paused = true)]
    async fn a_drain_of_written_work_runs_a_fallback_pass_only_after_a_change() {
        let obligations = ScriptedObligations::answering(None);
        let pacer = pacer_over(&obligations);
        let observed = pacer.written_observation();
        let ran = AtomicUsize::new(0);
        let pass = || async {
            ran.fetch_add(1, Ordering::Relaxed);
            Ok::<_, TaskFailure<Infallible>>(DrainPassOutcome::Idle)
        };
        let rested = pacer
            .run_drain_pass_when_written(&observed, DrainCause::Fallback, pass())
            .await
            .expect("a resting pass cannot fail");
        assert!(matches!(rested, DrainPassOutcome::Idle), "{rested:?}");
        pretty_assertions::assert_eq!(ran.load(Ordering::Relaxed), 0, "nothing changed since the tenant was loaded");
        pacer
            .run_drain_pass_when_written(&observed, DrainCause::Wake, pass())
            .await
            .expect("a woken pass");
        pacer
            .run_drain_pass_when_written(&observed, DrainCause::Fallback, pass())
            .await
            .expect("a resting pass");
        pretty_assertions::assert_eq!(ran.load(Ordering::Relaxed), 1, "the woken pass ran, and nothing changed since");
        pacer.record_activity();
        pacer
            .run_drain_pass_when_written(&observed, DrainCause::Fallback, pass())
            .await
            .expect("a pass after a change");
        pretty_assertions::assert_eq!(ran.load(Ordering::Relaxed), 2, "a use may have written");
        pretty_assertions::assert_eq!(obligations.reads(), 0, "written work reads no obligation");
    }

    /// A tenant loaded for one obligation runs the passes serving it, and every
    /// other timer rests on the same read until its own obligation falls due.
    #[tokio::test(start_paused = true)]
    async fn a_timer_whose_obligation_is_not_due_rests_while_another_is_due() {
        let obligations = ScriptedObligations::answering(Some(Duration::ZERO));
        let pacer = pacer_over(&obligations);
        pretty_assertions::assert_eq!(pacer.admit(SCRIPTED).await, PassAdmission::Sweep);
        for other in Obligation::iter().filter(|obligation| *obligation != SCRIPTED) {
            assert!(matches!(pacer.admit(other).await, PassAdmission::Rest { .. }), "{other:?} rests");
        }
        pretty_assertions::assert_eq!(obligations.reads(), 1, "one read decides for every timer");
    }

    /// The cache's question whether a woken tenant's work has run is answered
    /// from the verdict the timers read, and read afresh once a pass ran.
    #[tokio::test(start_paused = true)]
    async fn whether_anything_is_owed_is_answered_from_the_standing_verdict() {
        let obligations = ScriptedObligations::answering(Some(Duration::ZERO));
        let pacer = pacer_over(&obligations);
        pretty_assertions::assert_eq!(pacer.admit(SCRIPTED).await, PassAdmission::Sweep);
        pretty_assertions::assert_eq!(pacer.owed_now().await, Owed::DueNow);
        pretty_assertions::assert_eq!(obligations.reads(), 1, "the timers' read answers");
        obligations.answer(Some(CADENCE));
        pacer
            .run(SCRIPTED, async { Ok::<(), TaskFailure<Infallible>>(()) })
            .await
            .expect("the due pass");
        pretty_assertions::assert_eq!(pacer.owed_now().await, Owed::NothingDue, "the pass served what was due");
        pretty_assertions::assert_eq!(obligations.reads(), 2);
    }

    /// The passes of a tenant nobody uses reach its database one at a time,
    /// so a tenant loaded for its due work holds one connection.
    #[tokio::test(start_paused = true)]
    async fn the_passes_of_an_unused_tenant_take_turns_and_those_of_a_used_one_run_together() {
        let obligations = ScriptedObligations::answering(None);
        let pacer = pacer_over(&obligations);
        let in_flight = AtomicUsize::new(0);
        let most = AtomicUsize::new(0);
        let pass = || async {
            most.fetch_max(in_flight.fetch_add(1, Ordering::AcqRel) + 1, Ordering::AcqRel);
            sleep(Duration::from_millis(10)).await;
            in_flight.fetch_sub(1, Ordering::AcqRel);
            Ok::<_, TaskFailure<Infallible>>(DrainPassOutcome::Idle)
        };
        join_all((0..4).map(|_| pacer.run_drain_pass(SCRIPTED, DrainCause::Wake, pass()))).await;
        pretty_assertions::assert_eq!(most.load(Ordering::Acquire), 1, "an unused tenant's passes take turns");

        pacer.record_activity();
        join_all((0..4).map(|_| pacer.run_drain_pass(SCRIPTED, DrainCause::Wake, pass()))).await;
        pretty_assertions::assert_eq!(most.load(Ordering::Acquire), 4, "a used tenant's passes run together");
    }

    /// The obligation read is database work like a pass, so on a tenant nobody
    /// uses a pass waits for a read in flight.
    #[tokio::test(start_paused = true)]
    async fn a_pass_of_an_unused_tenant_waits_for_the_read_in_flight() {
        let obligations = ScriptedObligations::answering_after(None, Duration::from_secs(2));
        let pacer = Arc::new(pacer_over(&obligations));
        let reading = tokio::spawn({
            let pacer = Arc::clone(&pacer);
            async move { pacer.admit(SCRIPTED).await }
        });
        yield_now().await;
        let started = Instant::now();
        pacer
            .run_drain_pass(SCRIPTED, DrainCause::Due, async { Ok::<_, TaskFailure<Infallible>>(DrainPassOutcome::Idle) })
            .await
            .expect("the due pass runs");
        pretty_assertions::assert_eq!(Instant::now() - started, Duration::from_secs(2));
        assert!(matches!(reading.await.expect("the reading tick finishes"), PassAdmission::Rest { .. }));
    }

    #[tokio::test(start_paused = true)]
    async fn an_unreadable_obligation_falls_back_to_sweeping() {
        let obligations = Arc::new(ScriptedObligations {
            due_in: Mutex::new(None),
            failing: true,
            latency: Duration::ZERO,
            reads: AtomicUsize::new(0),
        });
        let pacer = pacer_over(&obligations);
        pretty_assertions::assert_eq!(pacer.admit(SCRIPTED).await, PassAdmission::Sweep);
        pretty_assertions::assert_eq!(pacer.admit(SCRIPTED).await, PassAdmission::Sweep);
        pretty_assertions::assert_eq!(obligations.reads(), 2, "a failed read is retried on the next tick");
    }
}
