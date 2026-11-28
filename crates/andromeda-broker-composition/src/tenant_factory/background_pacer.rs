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
//! tick the standing verdict or a recent use decides is never delayed by a
//! slow read. The runtime cache's question whether a woken tenant's work has
//! run is answered from the same verdict.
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
    obligation_source::{Obligation, ObligationSource, PassReach},
    pacer_verdict::{Owed, PassAdmission, ReadObligations, Standing, Verdict},
};
use andromeda_task_runtime::{control::DrainCause, drain_task::DrainPassOutcome, failure::TaskFailure};
use andromeda_tenancy::state_factory::RuntimeActivity;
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
    /// The sweeps' cadence: how recent a use lets a tick run without reading,
    /// and the read ceiling is [`QUIET_CEILING_CADENCES`] of it.
    cadence: Duration,
    /// The longest a verdict stands without a change.
    ceiling: Duration,
    /// Where the obligations are read from.
    obligations: Arc<dyn ObligationSource>,
    /// The instant [`BackgroundPacer::last_used`] is measured from.
    origin: Instant,
    /// When a request last reached for or let go of the runtime, as
    /// nanoseconds after `origin` plus one; zero before the first use.
    last_used: AtomicU64,
    /// How many times the tenant's obligations may have changed since the
    /// pacer started: each request reaching for or letting go of the runtime,
    /// each background pass that ran to completion, and each piece of work a
    /// pass handed off that ended. A verdict remembers the count it was read
    /// under, so any change since, however close in time, voids it.
    changes: AtomicU64,
    /// How many times the tenant's data may have been written since the pacer
    /// started: each request reaching for or letting go of the runtime, and
    /// each background pass that may write more than its own obligation's
    /// bookkeeping. The work only a write can create runs only after one.
    writes: AtomicU64,
    /// How many obligation reads have finished; the latest is the sequence
    /// number of the standing verdict.
    reads_finished: AtomicU64,
    /// The last decision, shared by every timer of the tenant so one read
    /// serves them all. Held only to read or replace it, never across a read.
    verdict: Mutex<Verdict>,
    /// Held by the one tick reading obligations; the others needing a read
    /// wait on it and then share that read's verdict.
    read_in_flight: Mutex<()>,
}

impl BackgroundPacer {
    /// A pacer whose recent-use window and read ceiling are measured in
    /// `cadence`, reading obligations from `obligations`.
    pub(crate) fn new(cadence: Duration, obligations: Arc<dyn ObligationSource>) -> BackgroundPacer {
        BackgroundPacer {
            cadence,
            ceiling: cadence.saturating_mul(QUIET_CEILING_CADENCES),
            obligations,
            origin: Instant::now(),
            last_used: AtomicU64::new(0),
            changes: AtomicU64::new(0),
            writes: AtomicU64::new(0),
            reads_finished: AtomicU64::new(0),
            verdict: Mutex::new(Verdict::Unread),
            read_in_flight: Mutex::new(()),
        }
    }

    /// Note that the tenant may have changed as far as `reach`, voiding the
    /// current verdict.
    fn record_change(&self, reach: PassReach) {
        self.changes.fetch_add(1, Ordering::SeqCst);
        match reach {
            PassReach::Obligations => {}
            PassReach::Data => {
                self.writes.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    /// Whether a request reached for or let go of the runtime within the last
    /// cadence before `now`.
    fn used_within_cadence(&self, now: Instant) -> bool {
        match self.last_used.load(Ordering::Acquire) {
            0 => false,
            stamp => now.saturating_duration_since(self.origin + Duration::from_nanos(stamp - 1)) < self.cadence,
        }
    }

    /// An observation for work only a write can create, taken now: work that
    /// runs under it through [`BackgroundPacer::run_when_written`] first runs
    /// after the tenant's next change.
    pub(crate) fn written_observation(&self) -> AtomicU64 {
        AtomicU64::new(self.writes.load(Ordering::SeqCst) + 1)
    }

    /// Whether the tenant may have changed since the work owning `observed`
    /// last ran, recording that it runs now.
    fn written_since(&self, observed: &AtomicU64) -> bool {
        // One more than the count, so an observation is never zero.
        let writes = self.writes.load(Ordering::SeqCst) + 1;
        observed.swap(writes, Ordering::AcqRel) != writes
    }

    /// Record that the work owning `observed` runs now, whatever changed.
    fn observe(&self, observed: &AtomicU64) {
        observed.store(self.writes.load(Ordering::SeqCst) + 1, Ordering::Release);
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
        if !self.written_since(observed) {
            return Ok(());
        }
        sample.await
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
                self.observe(observed);
                pass.await
            }
            DrainCause::Fallback if self.written_since(observed) => pass.await,
            DrainCause::Fallback => Ok(DrainPassOutcome::Idle),
        }
    }

    /// Run `pass`, serving `obligation`, and record the change it may have made
    /// once it has finished, so a verdict read while it ran, which cannot have
    /// seen what it wrote, does not outlive it.
    async fn run_changing<T>(&self, obligation: Obligation, pass: impl Future<Output = T>) -> T {
        let outcome = pass.await;
        self.record_change(obligation.reach());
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
        self.record_change(obligation.reach());
    }

    /// Whether a tick of a pass serving `obligation` does its work.
    ///
    /// A tenant used within the cadence sweeps without reading. Otherwise the
    /// standing verdict decides, and when it has lapsed the tick reads, or
    /// waits for the read already in flight and takes its verdict.
    pub(crate) async fn admit(&self, obligation: Obligation) -> PassAdmission {
        if self.used_within_cadence(Instant::now()) {
            return PassAdmission::Sweep;
        }
        self.standing().await.admission(obligation)
    }

    /// Whether anything the tenant owes is due now, by the standing verdict or
    /// a fresh read.
    pub(crate) async fn owed_now(&self) -> Owed {
        self.standing().await.owed()
    }

    /// The verdict in force, reading the obligations when none is.
    async fn standing(&self) -> Standing {
        let now = Instant::now();
        let reads_finished = self.reads_finished.load(Ordering::SeqCst);
        let changes = self.changes.load(Ordering::SeqCst);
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
        let seen_changes = self.changes.load(Ordering::SeqCst);
        let now = Instant::now();
        let due = self.obligations.due_obligations().await;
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
        if !self.written_since(observed) && matches!(self.admit(obligation).await, PassAdmission::Rest { .. }) {
            return Ok(());
        }
        let outcome = self.run_changing(obligation, sweep).await;
        self.observe(observed);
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
        let since_origin = Instant::now().saturating_duration_since(self.origin);
        let stamp = u64::try_from(since_origin.as_nanos()).unwrap_or(u64::MAX - 1).saturating_add(1);
        self.last_used.fetch_max(stamp, Ordering::AcqRel);
        self.record_change(PassReach::Data);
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

    /// A slow read holds back only the ticks that need it: a tick a recent use
    /// decides, and a periodic sweep's pass at the grid point its predecessor
    /// computed, run at once.
    #[tokio::test(start_paused = true)]
    async fn a_read_that_takes_two_seconds_delays_no_tick_that_does_not_need_it() {
        let obligations = ScriptedObligations::answering_after(None, Duration::from_secs(2));
        let pacer = Arc::new(pacer_over(&obligations));
        let reading = tokio::spawn({
            let pacer = Arc::clone(&pacer);
            async move { pacer.admit(SCRIPTED).await }
        });
        yield_now().await;
        pretty_assertions::assert_eq!(obligations.reads(), 1, "a read is in flight");
        let started = Instant::now();
        let due = pacer
            .run_drain_pass(SCRIPTED, DrainCause::Due, async { Ok::<_, TaskFailure<Infallible>>(DrainPassOutcome::Idle) })
            .await;
        assert!(matches!(due, Ok(DrainPassOutcome::Idle)), "the due pass runs: {due:?}");
        pacer.record_activity();
        pretty_assertions::assert_eq!(pacer.admit(SCRIPTED).await, PassAdmission::Sweep, "a used tenant sweeps");
        pretty_assertions::assert_eq!(Instant::now(), started, "neither tick waited for the read");
        let read = reading.await.expect("the reading tick finishes");
        assert!(matches!(read, PassAdmission::Rest { .. }), "{read:?}");
        pretty_assertions::assert_eq!(obligations.reads(), 1);
    }

    /// A pass may itself write an obligation (a delivery that failed and
    /// scheduled its retry) that a verdict read while it ran never saw.
    #[tokio::test(start_paused = true)]
    async fn a_verdict_read_while_a_pass_ran_does_not_survive_the_pass() {
        let obligations = ScriptedObligations::answering(None);
        let pacer = pacer_over(&obligations);
        let outcome = pacer
            .run_drain_pass(SCRIPTED, DrainCause::Wake, async {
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
