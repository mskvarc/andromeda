//! Running one tenant's periodic notification evaluations beside its sweeps.
//!
//! A sweep pass selects the Subscriptions owed a grid point, hands each
//! evaluation (matching read, payload, delivery, outcome) to the tenant's
//! evaluation slots, and returns without waiting for them. A slow endpoint or
//! a crowded pass therefore delays only the Subscriptions involved, and the
//! next pass runs at the next grid point while earlier deliveries are still in
//! flight (clause 5.8.6 notifies each Subscription at its own grid points). A
//! Subscription whose evaluation is still in flight is not started again: its
//! grid point stays owed, and the sweep is woken once the evaluation ends so
//! the next pass picks it up.
//!
//! An evaluation runs in three phases. Its two database phases, the
//! preparation (matching read, slot claim, stored context read, payload) and
//! the outcome record, each take the tenant's background turn, so a tenant
//! nobody uses reaches its database one transaction at a time however many
//! evaluations run. The send between them takes no turn: an endpoint that
//! answers slowly holds back its own Subscription, never the tenant's other
//! background work.

use crate::tenant_factory::{
    background_pacer::BackgroundPacer,
    error::TenantAssemblyError,
    obligation_source::Obligation,
    tasks::tenant_slots::register_tenant_slots,
};
use andromeda_context_commit::subscription_key::SubscriptionKey;
use andromeda_notification::{
    csource_interval::CsourceIntervalNotificationOperation,
    delivered_notification::DeliveredNotification,
    error::NotificationError,
    interval::IntervalNotificationOperation,
    prepared_notification::PreparedNotification,
};
use andromeda_subscription::stored_subscription::StoredSubscription;
use andromeda_task_runtime::{keyed_slots::KeyedSlots, supervisor::TaskSupervisor};
use chrono::{DateTime, Utc};
use std::{num::NonZeroUsize, sync::Arc};

/// How many periodic evaluations of one tenant run at once, entity and
/// context source Subscriptions together.
const PERIODIC_EVALUATION_WIDTH: NonZeroUsize = NonZeroUsize::MIN.saturating_add(19);

/// One periodic sweep's Subscriptions: which are due, how one is evaluated,
/// and when the next falls due.
pub(super) trait PeriodicEvaluation: Send + Sync + 'static {
    /// One Subscription found due.
    type Due: Send + 'static;

    /// One notification prepared to send.
    type Prepared: Send + 'static;

    /// The outcome of one sent notification, not yet recorded.
    type Delivered: Send + 'static;

    /// The key `due` holds its evaluation slot under.
    fn key(due: &Self::Due) -> SubscriptionKey;

    /// Every Subscription owed a grid point at `cutoff`.
    fn due(&self, cutoff: DateTime<Utc>) -> impl Future<Output = Result<Vec<Self::Due>, NotificationError>> + Send;

    /// The database phase before the send: read what `due`, found due at
    /// `cutoff`, matches and prepare its notification, or answer `None` when
    /// nothing is to be sent.
    fn prepare(&self, due: Self::Due, cutoff: DateTime<Utc>) -> impl Future<Output = Option<Self::Prepared>> + Send;

    /// Send `prepared` to its endpoint, reaching no database.
    fn send(&self, prepared: Self::Prepared) -> impl Future<Output = Self::Delivered> + Send;

    /// The database phase after the send: record `delivered` on its
    /// Subscription.
    fn record(&self, delivered: Self::Delivered) -> impl Future<Output = ()> + Send;

    /// The earliest grid point of any Subscription after `cutoff`, or `None`
    /// when the sweep has none.
    fn next_due(&self, cutoff: DateTime<Utc>) -> impl Future<Output = Result<Option<DateTime<Utc>>, NotificationError>> + Send;
}

impl PeriodicEvaluation for IntervalNotificationOperation {
    type Due = StoredSubscription;
    type Prepared = PreparedNotification;
    type Delivered = DeliveredNotification;

    fn key(due: &StoredSubscription) -> SubscriptionKey {
        due.key
    }

    fn due(&self, cutoff: DateTime<Utc>) -> impl Future<Output = Result<Vec<StoredSubscription>, NotificationError>> + Send {
        IntervalNotificationOperation::due(self, cutoff)
    }

    fn prepare(&self, due: StoredSubscription, cutoff: DateTime<Utc>) -> impl Future<Output = Option<PreparedNotification>> + Send {
        IntervalNotificationOperation::prepare(self, due, cutoff)
    }

    fn send(&self, prepared: PreparedNotification) -> impl Future<Output = DeliveredNotification> + Send {
        IntervalNotificationOperation::send(self, prepared)
    }

    fn record(&self, delivered: DeliveredNotification) -> impl Future<Output = ()> + Send {
        IntervalNotificationOperation::record(self, delivered)
    }

    fn next_due(&self, cutoff: DateTime<Utc>) -> impl Future<Output = Result<Option<DateTime<Utc>>, NotificationError>> + Send {
        IntervalNotificationOperation::next_due(self, cutoff)
    }
}

impl PeriodicEvaluation for CsourceIntervalNotificationOperation {
    type Due = StoredSubscription;
    type Prepared = PreparedNotification;
    type Delivered = DeliveredNotification;

    fn key(due: &StoredSubscription) -> SubscriptionKey {
        due.key
    }

    fn due(&self, cutoff: DateTime<Utc>) -> impl Future<Output = Result<Vec<StoredSubscription>, NotificationError>> + Send {
        CsourceIntervalNotificationOperation::due(self, cutoff)
    }

    // The slot a context source notification claims is stamped with the
    // instant it is generated at, not the cutoff it was found due at.
    fn prepare(&self, due: StoredSubscription, _cutoff: DateTime<Utc>) -> impl Future<Output = Option<PreparedNotification>> + Send {
        CsourceIntervalNotificationOperation::prepare(self, due)
    }

    fn send(&self, prepared: PreparedNotification) -> impl Future<Output = DeliveredNotification> + Send {
        CsourceIntervalNotificationOperation::send(self, prepared)
    }

    fn record(&self, delivered: DeliveredNotification) -> impl Future<Output = ()> + Send {
        CsourceIntervalNotificationOperation::record(self, delivered)
    }

    fn next_due(&self, cutoff: DateTime<Utc>) -> impl Future<Output = Result<Option<DateTime<Utc>>, NotificationError>> + Send {
        CsourceIntervalNotificationOperation::next_due(self, cutoff)
    }
}

/// One sweep pass at `cutoff`: start the evaluation of every Subscription due
/// whose earlier evaluation has ended, and report when the sweep is next due.
///
/// `rerun` is called once an evaluation this pass found still in flight has
/// ended, so the Subscription's owed grid point is not left waiting for the
/// next grid point of the whole sweep. Each evaluation this pass started takes
/// the turns of `pacer` for its database phases, and reports its end to
/// `pacer` once it has recorded the grid point it answered.
///
/// # Errors
///
/// Returns [`NotificationError`] when the due Subscriptions or the next due
/// instant cannot be read.
pub(super) async fn periodic_pass<E, R>(
    evaluation: &Arc<E>,
    slots: &KeyedSlots<SubscriptionKey>,
    rerun: &R,
    pacer: &Arc<BackgroundPacer>,
    cutoff: DateTime<Utc>,
) -> Result<Option<DateTime<Utc>>, NotificationError>
where
    E: PeriodicEvaluation,
    R: Fn() + Clone + Send + Sync + 'static,
{
    for due in evaluation.due(cutoff).await? {
        let key = E::key(&due);
        let evaluating = Arc::clone(evaluation);
        let pacer = Arc::clone(pacer);
        let rerun = rerun.clone();
        // A Subscription still in flight is refused here; its own evaluation
        // calls `rerun` once it ends.
        let _admission = slots.offer(key, async move { evaluate(evaluating.as_ref(), &pacer, due, cutoff).await }, rerun);
    }
    evaluation.next_due(cutoff).await
}

/// Evaluate `due`, found due at `cutoff`, to its end: prepare and record in
/// turns of `pacer`, send between them outside any turn, then report the end.
///
/// The report comes after the record, so a verdict `pacer` read before the
/// record, which still holds the grid point due, does not outlive it.
async fn evaluate<E: PeriodicEvaluation>(evaluation: &E, pacer: &BackgroundPacer, due: E::Due, cutoff: DateTime<Utc>) {
    if let Some(prepared) = pacer.run_serial(evaluation.prepare(due, cutoff)).await {
        let delivered = evaluation.send(prepared).await;
        pacer.run_serial(evaluation.record(delivered)).await;
    }
    pacer.record_handed_off(Obligation::PeriodicNotification);
}

/// Create the tenant's periodic evaluation slots, and register the task that
/// stops them, and waits for every evaluation to end, when the tenant shuts
/// down.
///
/// # Errors
///
/// Returns [`TenantAssemblyError`] when the task name is rejected or the
/// supervisor refuses the registration.
pub(super) fn register_periodic_evaluations(supervisor: &TaskSupervisor) -> Result<KeyedSlots<SubscriptionKey>, TenantAssemblyError> {
    register_tenant_slots(supervisor, "notification-periodic-evaluations", PERIODIC_EVALUATION_WIDTH)
}

#[cfg(test)]
mod tests {
    use crate::tenant_factory::{
        background_pacer::BackgroundPacer,
        obligation_source::NothingOwed,
        pacer_verdict::Owed,
        tasks::periodic_evaluation::{PeriodicEvaluation, periodic_pass, register_periodic_evaluations},
    };
    use andromeda_context_commit::subscription_key::SubscriptionKey;
    use andromeda_notification::error::NotificationError;
    use andromeda_task_runtime::{keyed_slots::KeyedSlots, supervisor::TaskSupervisor};
    use chrono::{DateTime, TimeDelta, Utc};
    use std::{
        future::ready,
        num::NonZeroUsize,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };
    use tokio::{
        runtime::Handle,
        sync::{Notify, mpsc},
        task::{JoinHandle, yield_now},
        time::timeout,
    };
    use tokio_util::sync::CancellationToken;

    /// How long a test waits before concluding that work blocked on a held
    /// turn has not run.
    const BLOCKED: Duration = Duration::from_millis(200);

    /// How many reports of each kind [`TwoDue`] holds unread, more than any
    /// test produces.
    const LOG_CAPACITY: usize = 16;

    /// The Subscriptions every pass of [`TwoDue`] finds due.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Due {
        First,
        Second,
    }

    impl Due {
        const fn index(self) -> usize {
            match self {
                Due::First => 0,
                Due::Second => 1,
            }
        }
    }

    /// Two Subscriptions, both due at every pass; each evaluation counts
    /// itself and reports that it started as it prepares, waits on its
    /// Subscription's gate as it sends when it has one, and reports that it
    /// recorded.
    struct TwoDue {
        /// How many evaluations of each Subscription started.
        started: [AtomicUsize; 2],
        /// What each Subscription's sends wait on before they end.
        gates: [Option<Arc<Notify>>; 2],
        /// Reports each evaluation that started.
        log: mpsc::Sender<Due>,
        /// Reports each evaluation that recorded its outcome.
        records: mpsc::Sender<Due>,
    }

    impl TwoDue {
        fn new(gates: [Option<Arc<Notify>>; 2]) -> (Arc<TwoDue>, mpsc::Receiver<Due>, mpsc::Receiver<Due>) {
            let (log, started) = mpsc::channel(LOG_CAPACITY);
            let (records, recorded) = mpsc::channel(LOG_CAPACITY);
            let evaluation = TwoDue {
                started: [AtomicUsize::new(0), AtomicUsize::new(0)],
                gates,
                log,
                records,
            };
            (Arc::new(evaluation), started, recorded)
        }

        fn started(&self, due: Due) -> usize {
            self.started[due.index()].load(Ordering::Acquire)
        }
    }

    impl PeriodicEvaluation for TwoDue {
        type Due = Due;
        type Prepared = Due;
        type Delivered = Due;

        fn key(due: &Due) -> SubscriptionKey {
            key(*due)
        }

        fn due(&self, _cutoff: DateTime<Utc>) -> impl Future<Output = Result<Vec<Due>, NotificationError>> + Send {
            ready(Ok(vec![Due::First, Due::Second]))
        }

        async fn prepare(&self, due: Due, _cutoff: DateTime<Utc>) -> Option<Due> {
            self.started[due.index()].fetch_add(1, Ordering::AcqRel);
            self.log.send(due).await.expect("the test reads the log");
            Some(due)
        }

        async fn send(&self, prepared: Due) -> Due {
            if let Some(gate) = &self.gates[prepared.index()] {
                gate.notified().await;
            }
            prepared
        }

        async fn record(&self, delivered: Due) {
            self.records.send(delivered).await.expect("the test reads the records");
        }

        fn next_due(&self, cutoff: DateTime<Utc>) -> impl Future<Output = Result<Option<DateTime<Utc>>, NotificationError>> + Send {
            ready(Ok(Some(cutoff + TimeDelta::seconds(1))))
        }
    }

    /// A turn of a pacer's lane, held by a task of its own until released.
    struct HeldTurn {
        /// Ends the work holding the turn.
        release: Arc<Notify>,
        /// The task holding the turn.
        holder: JoinHandle<()>,
    }

    impl HeldTurn {
        /// Take a turn of the lane of `pacer`, an unused tenant's, returning
        /// once it is held.
        async fn take(pacer: &Arc<BackgroundPacer>) -> HeldTurn {
            let held = Arc::new(Notify::new());
            let release = Arc::new(Notify::new());
            let holder = tokio::spawn({
                let pacer = Arc::clone(pacer);
                let held = Arc::clone(&held);
                let release = Arc::clone(&release);
                async move {
                    pacer
                        .run_serial(async {
                            held.notify_one();
                            release.notified().await;
                        })
                        .await;
                }
            });
            timeout(Duration::from_secs(5), held.notified())
                .await
                .expect("the turn is taken within the timeout");
            HeldTurn { release, holder }
        }

        /// Let the turn go and wait for its holder to end.
        async fn release(self) {
            self.release.notify_one();
            timeout(Duration::from_secs(5), self.holder)
                .await
                .expect("the holder ends within the timeout")
                .expect("the holder does not panic");
        }
    }

    /// Whether the verdict a pacer last read still decides.
    #[derive(Debug, Eq, PartialEq)]
    enum VerdictState {
        /// The verdict stands, so asking what is owed reads nothing.
        Standing,
        /// A change voided the verdict, so asking what is owed reads afresh.
        Voided,
    }

    /// Whether the last verdict of `pacer` stands: a voided one is read again,
    /// and that read waits for a turn held meanwhile.
    async fn verdict_state(pacer: &Arc<BackgroundPacer>) -> VerdictState {
        let held = HeldTurn::take(pacer).await;
        let state = match timeout(BLOCKED, pacer.owed_now()).await {
            Ok(_) => VerdictState::Standing,
            Err(_) => VerdictState::Voided,
        };
        held.release().await;
        state
    }

    fn key(due: Due) -> SubscriptionKey {
        let raw = match due {
            Due::First => 1,
            Due::Second => 2,
        };
        SubscriptionKey::try_from(raw).expect("a positive key")
    }

    fn slots() -> KeyedSlots<SubscriptionKey> {
        KeyedSlots::new(NonZeroUsize::new(20).expect("a positive width"), CancellationToken::new())
    }

    /// A pacer of a tenant nobody uses, owing nothing.
    fn pacer() -> Arc<BackgroundPacer> {
        Arc::new(BackgroundPacer::new(Duration::from_secs(30), Arc::new(NothingOwed)))
    }

    async fn next_started(log: &mut mpsc::Receiver<Due>) -> Due {
        timeout(Duration::from_secs(5), log.recv())
            .await
            .expect("an evaluation starts within the timeout")
            .expect("the evaluation still logs")
    }

    async fn next_recorded(records: &mut mpsc::Receiver<Due>) -> Due {
        timeout(Duration::from_secs(5), records.recv())
            .await
            .expect("an evaluation records within the timeout")
            .expect("the evaluation still reports")
    }

    async fn until_free(slots: &KeyedSlots<SubscriptionKey>, due: Due) {
        timeout(Duration::from_secs(5), async {
            while slots.is_in_flight(&key(due)) {
                yield_now().await;
            }
        })
        .await
        .expect("the evaluation ends within the timeout");
    }

    #[tokio::test]
    async fn a_pass_returns_its_next_due_instant_while_one_evaluation_never_ends_and_the_next_pass_evaluates_the_other() {
        let (evaluation, mut log, _recorded) = TwoDue::new([Some(Arc::new(Notify::new())), None]);
        let slots = slots();
        let pacer = pacer();
        let cutoff = Utc::now();

        let next = timeout(Duration::from_secs(5), periodic_pass(&evaluation, &slots, &|| {}, &pacer, cutoff))
            .await
            .expect("the pass does not wait for its evaluations")
            .expect("the pass reads what is due");
        pretty_assertions::assert_eq!(next, Some(cutoff + TimeDelta::seconds(1)));
        let mut first = [next_started(&mut log).await, next_started(&mut log).await];
        first.sort_by_key(|due| due.index());
        pretty_assertions::assert_eq!(first, [Due::First, Due::Second]);
        until_free(&slots, Due::Second).await;

        periodic_pass(&evaluation, &slots, &|| {}, &pacer, cutoff + TimeDelta::seconds(1))
            .await
            .expect("the pass reads what is due");

        pretty_assertions::assert_eq!(next_started(&mut log).await, Due::Second);
        pretty_assertions::assert_eq!(evaluation.started(Due::First), 1);
    }

    #[tokio::test]
    async fn a_subscription_in_flight_is_not_started_by_a_second_pass_and_is_started_by_the_first_pass_after_it_ends() {
        let gate = Arc::new(Notify::new());
        let (evaluation, mut log, _recorded) = TwoDue::new([Some(Arc::clone(&gate)), None]);
        let slots = slots();
        let pacer = pacer();
        let (rerun_sender, mut rerun) = mpsc::unbounded_channel();
        let wake = move || rerun_sender.send(()).expect("the test reads the wakes");
        let cutoff = Utc::now();

        periodic_pass(&evaluation, &slots, &wake, &pacer, cutoff)
            .await
            .expect("the pass reads what is due");
        let _ = [next_started(&mut log).await, next_started(&mut log).await];
        until_free(&slots, Due::Second).await;
        periodic_pass(&evaluation, &slots, &wake, &pacer, cutoff + TimeDelta::seconds(1))
            .await
            .expect("the pass reads what is due");
        pretty_assertions::assert_eq!(next_started(&mut log).await, Due::Second);
        pretty_assertions::assert_eq!(evaluation.started(Due::First), 1);

        gate.notify_one();
        timeout(Duration::from_secs(5), rerun.recv())
            .await
            .expect("the sweep is woken once the evaluation ends")
            .expect("the wake still reports");
        assert!(!slots.is_in_flight(&key(Due::First)), "the key is free before the sweep is woken");
        until_free(&slots, Due::Second).await;
        periodic_pass(&evaluation, &slots, &wake, &pacer, cutoff + TimeDelta::seconds(2))
            .await
            .expect("the pass reads what is due");

        let mut third = [next_started(&mut log).await, next_started(&mut log).await];
        third.sort_by_key(|due| due.index());
        pretty_assertions::assert_eq!(third, [Due::First, Due::Second]);
        gate.notify_one();
    }

    /// A verdict read before an evaluation recorded its grid point holds the
    /// point due, so every evaluation reports its end only once it is over.
    #[tokio::test]
    async fn each_evaluation_the_pass_started_reports_its_end_once_it_has_ended() {
        let gate = Arc::new(Notify::new());
        let (evaluation, mut log, _recorded) = TwoDue::new([Some(Arc::clone(&gate)), None]);
        let slots = slots();
        let pacer = pacer();

        periodic_pass(&evaluation, &slots, &|| {}, &pacer, Utc::now())
            .await
            .expect("the pass reads what is due");
        let _ = [next_started(&mut log).await, next_started(&mut log).await];
        until_free(&slots, Due::Second).await;
        pretty_assertions::assert_eq!(pacer.owed_now().await, Owed::NothingDue, "a verdict read after the ungated evaluation ended");
        pretty_assertions::assert_eq!(verdict_state(&pacer).await, VerdictState::Standing, "the gated evaluation has not ended");

        gate.notify_one();
        until_free(&slots, Due::First).await;

        pretty_assertions::assert_eq!(
            verdict_state(&pacer).await,
            VerdictState::Voided,
            "the gated evaluation reports its end once released"
        );
    }

    /// The turn is the tenant's one connection while nobody uses it, so an
    /// endpoint that never answers must not take it from the other
    /// evaluations.
    #[tokio::test]
    async fn a_send_that_never_ends_leaves_the_turn_to_the_prepare_and_record_of_another_evaluation() {
        let (evaluation, mut log, mut recorded) = TwoDue::new([Some(Arc::new(Notify::new())), None]);
        let slots = slots();
        let pacer = pacer();
        let cutoff = Utc::now();

        periodic_pass(&evaluation, &slots, &|| {}, &pacer, cutoff)
            .await
            .expect("the pass reads what is due");
        let _ = [next_started(&mut log).await, next_started(&mut log).await];
        pretty_assertions::assert_eq!(next_recorded(&mut recorded).await, Due::Second);
        until_free(&slots, Due::Second).await;
        periodic_pass(&evaluation, &slots, &|| {}, &pacer, cutoff + TimeDelta::seconds(1))
            .await
            .expect("the pass reads what is due");

        pretty_assertions::assert_eq!(next_started(&mut log).await, Due::Second);
        pretty_assertions::assert_eq!(next_recorded(&mut recorded).await, Due::Second);
        assert!(slots.is_in_flight(&key(Due::First)), "the gated evaluation is still sending");
    }

    #[tokio::test]
    async fn an_evaluation_prepares_and_records_only_in_its_turn_of_the_lane() {
        let gate = Arc::new(Notify::new());
        let (evaluation, mut log, mut recorded) = TwoDue::new([Some(Arc::clone(&gate)), None]);
        let slots = slots();
        let pacer = pacer();

        let held = HeldTurn::take(&pacer).await;
        periodic_pass(&evaluation, &slots, &|| {}, &pacer, Utc::now())
            .await
            .expect("the pass reads what is due");
        assert!(timeout(BLOCKED, log.recv()).await.is_err(), "no evaluation prepares while the turn is held");
        held.release().await;
        let _ = [next_started(&mut log).await, next_started(&mut log).await];
        pretty_assertions::assert_eq!(next_recorded(&mut recorded).await, Due::Second);

        let held = HeldTurn::take(&pacer).await;
        gate.notify_one();
        assert!(timeout(BLOCKED, recorded.recv()).await.is_err(), "no evaluation records while the turn is held");
        held.release().await;

        pretty_assertions::assert_eq!(next_recorded(&mut recorded).await, Due::First);
    }

    #[tokio::test]
    async fn shutting_the_tenant_down_stops_every_evaluation_in_flight() {
        // The process scope is held: dropping it cancels every tenant under it.
        let process = TaskSupervisor::process(Handle::current());
        let supervisor = process.tenant(0);
        let slots = register_periodic_evaluations(&supervisor).expect("the task registers");
        let (evaluation, mut log, _recorded) = TwoDue::new([Some(Arc::new(Notify::new())), Some(Arc::new(Notify::new()))]);
        periodic_pass(&evaluation, &slots, &|| {}, &pacer(), Utc::now())
            .await
            .expect("the pass reads what is due");
        let _ = [next_started(&mut log).await, next_started(&mut log).await];
        assert!(
            slots.is_in_flight(&key(Due::First)) && slots.is_in_flight(&key(Due::Second)),
            "both evaluations wait on their gates"
        );

        timeout(Duration::from_secs(5), supervisor.shutdown()).await.expect("the tenant shuts down");

        assert!(
            !slots.is_in_flight(&key(Due::First)) && !slots.is_in_flight(&key(Due::Second)),
            "nothing the evaluations started outlives the tenant"
        );
    }
}
