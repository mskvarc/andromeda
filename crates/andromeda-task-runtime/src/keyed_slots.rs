//! Bounded concurrent execution of work that runs at most once per key at a
//! time, detached from whoever offered it.
//!
//! Offering work returns at once: the work waits for one of a fixed number of
//! slots, runs, and frees its key. An offer for a key whose work is still
//! queued or running is refused, and the refusal is remembered, so the running
//! work's `freed` callback tells its owner once the key is free and the work
//! can be offered anew. An owner that must not commit to its work before a
//! slot is free reserves one first and offers the work into it, where it runs
//! without waiting again. Cancelling the slots stops every queued and running
//! work item at its next await point.

use dashmap::{DashMap, mapref::entry::Entry};
use std::{hash::Hash, num::NonZeroUsize, sync::Arc};
use thiserror::Error;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, TryAcquireError};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

/// Whether an offered work item was taken.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Admission {
    /// The work was handed to a task and waits for a slot or runs.
    Started,
    /// Work of the same key is still queued or running, so this one was
    /// dropped; the running work's `freed` callback runs once the key is free.
    Busy,
}

/// The slots were finished, so they reserve no slot and run no work.
#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
#[error("the keyed slots are finished")]
pub struct SlotsFinished;

/// Why no slot could be reserved at once.
#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum Unreserved {
    /// Every slot is held by a reservation or by running work.
    #[error("every keyed slot is held")]
    Full,
    /// The slots were finished.
    #[error("the keyed slots are finished")]
    Finished,
}

/// Whether an offer for a key was refused while its work was in flight.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Contention {
    /// No offer for the key was refused.
    Uncontended,
    /// An offer for the key was refused, so its owner is told when it frees.
    Refused,
}

/// A fixed number of slots shared by work items keyed by `K`.
///
/// Cloning yields another handle to the same slots.
#[derive(Clone, Debug)]
pub struct KeyedSlots<K: Eq + Hash> {
    /// The state every handle and every spawned work item shares.
    inner: Arc<SlotsInner<K>>,
}

/// The state behind [`KeyedSlots`].
#[derive(Debug)]
struct SlotsInner<K: Eq + Hash> {
    /// The keys whose work is queued or running, with whether an offer for
    /// them was refused meanwhile.
    in_flight: DashMap<K, Contention>,
    /// One permit per slot, held by a reservation or by a running work item;
    /// closed once the slots finish.
    slots: Arc<Semaphore>,
    /// The spawned work items. Closed from the start, so waiting on it waits
    /// until no work item is queued or running, however often it is waited on.
    tasks: TaskTracker,
    /// Stops every queued and running work item.
    cancellation: CancellationToken,
}

impl<K: Eq + Hash + Clone + Send + Sync + 'static> KeyedSlots<K> {
    /// `width` slots, whose work stops when `cancellation` is cancelled.
    #[must_use]
    pub fn new(width: NonZeroUsize, cancellation: CancellationToken) -> KeyedSlots<K> {
        let tasks = TaskTracker::new();
        tasks.close();
        KeyedSlots {
            inner: Arc::new(SlotsInner {
                in_flight: DashMap::new(),
                slots: Arc::new(Semaphore::new(width.get())),
                tasks,
                cancellation,
            }),
        }
    }

    /// Hand `work` for `key` to a task of its own, unless work of `key` is
    /// still in flight.
    ///
    /// `freed` runs once `work` has ended, after `key` is free again, but only
    /// when an offer for `key` was refused while `work` was in flight. It is
    /// not run when `work` is cancelled.
    ///
    /// The task is spawned on the Tokio runtime the caller runs on.
    pub fn offer<W, F>(&self, key: K, work: W, freed: F) -> Admission
    where
        W: Future<Output = ()> + Send + 'static,
        F: FnOnce() + Send + 'static,
    {
        launch(&self.inner, key, Slot::Awaited, work, freed)
    }

    /// Wait for a free slot and hold it for work offered later through the
    /// reservation.
    ///
    /// # Errors
    ///
    /// Returns [`SlotsFinished`] when the slots finish before a slot frees.
    pub async fn reserve(&self) -> Result<SlotReservation<K>, SlotsFinished> {
        let slot = Arc::clone(&self.inner.slots).acquire_owned().await.map_err(|_closed| SlotsFinished)?;
        Ok(self.reservation(slot))
    }

    /// Hold a free slot for work offered later through the reservation,
    /// without waiting for one.
    ///
    /// # Errors
    ///
    /// Returns [`Unreserved::Full`] when every slot is held, and
    /// [`Unreserved::Finished`] when the slots are finished.
    pub fn try_reserve(&self) -> Result<SlotReservation<K>, Unreserved> {
        match Arc::clone(&self.inner.slots).try_acquire_owned() {
            Ok(slot) => Ok(self.reservation(slot)),
            Err(TryAcquireError::NoPermits) => Err(Unreserved::Full),
            Err(TryAcquireError::Closed) => Err(Unreserved::Finished),
        }
    }

    /// Wait until no work item is queued or running, without stopping any.
    ///
    /// Work offered while this waits is waited for too.
    pub async fn settled(&self) {
        self.inner.tasks.wait().await;
    }

    /// Stop every queued and running work item and wait until each has ended,
    /// returning how many were queued or running when they were stopped.
    ///
    /// Finished slots reserve no slot, and work offered to them never starts.
    pub async fn finish(&self) -> usize {
        let stopped = self.inner.tasks.len();
        self.inner.cancellation.cancel();
        self.inner.slots.close();
        self.inner.tasks.wait().await;
        stopped
    }

    /// Whether work of `key` is queued or running.
    #[must_use]
    pub fn is_in_flight(&self, key: &K) -> bool {
        self.inner.in_flight.contains_key(key)
    }

    /// A reservation holding `slot` of these slots.
    fn reservation(&self, slot: OwnedSemaphorePermit) -> SlotReservation<K> {
        SlotReservation {
            inner: Arc::clone(&self.inner),
            slot,
        }
    }
}

/// One slot held for work not offered yet.
///
/// Dropping the reservation without offering work frees the slot.
#[derive(Debug)]
pub struct SlotReservation<K: Eq + Hash> {
    /// The slots the held one belongs to.
    inner: Arc<SlotsInner<K>>,
    /// The held slot's permit.
    slot: OwnedSemaphorePermit,
}

impl<K: Eq + Hash + Clone + Send + Sync + 'static> SlotReservation<K> {
    /// Hand `work` for `key` to a task of its own that runs it in the held
    /// slot without waiting for another, unless work of `key` is still in
    /// flight.
    ///
    /// The slot is held until `work` ends. An offer refused as busy frees it,
    /// and `freed` runs as for [`KeyedSlots::offer`].
    pub fn offer<W, F>(self, key: K, work: W, freed: F) -> Admission
    where
        W: Future<Output = ()> + Send + 'static,
        F: FnOnce() + Send + 'static,
    {
        let SlotReservation { inner, slot } = self;
        launch(&inner, key, Slot::Reserved(slot), work, freed)
    }
}

/// Hand `work` for `key` to a task of its own that runs it in `slot`, unless
/// work of `key` is still in flight.
fn launch<K, W, F>(inner: &Arc<SlotsInner<K>>, key: K, slot: Slot, work: W, freed: F) -> Admission
where
    K: Eq + Hash + Clone + Send + Sync + 'static,
    W: Future<Output = ()> + Send + 'static,
    F: FnOnce() + Send + 'static,
{
    let key = match inner.in_flight.entry(key) {
        Entry::Occupied(mut running) => {
            *running.get_mut() = Contention::Refused;
            return Admission::Busy;
        }
        // clone: the map and the work's task each hold the key.
        Entry::Vacant(free) => free.insert(Contention::Uncontended).key().clone(),
    };
    let task_inner = Arc::clone(inner);
    inner.tasks.spawn(async move {
        let release = Release {
            inner: &task_inner,
            key,
            freed: Some(freed),
        };
        // Cancellation is polled first, so work offered to finished slots
        // never starts, not even in a slot reserved before they finished.
        tokio::select! {
            biased;
            () = task_inner.cancellation.cancelled() => release.cancelled(),
            ran = slot.run(&task_inner.slots, work) => match ran {
                Ok(()) => drop(release),
                Err(SlotsFinished) => release.cancelled(),
            },
        }
    });
    Admission::Started
}

/// The slot an offered work item runs in.
enum Slot {
    /// A slot the work item waits for once its task runs.
    Awaited,
    /// A slot reserved before the work item was offered.
    Reserved(OwnedSemaphorePermit),
}

impl Slot {
    /// Run `work` in this slot, holding it until `work` ends.
    ///
    /// Returns [`SlotsFinished`] without running `work` when the slots finish
    /// before an awaited slot frees.
    async fn run<W: Future<Output = ()>>(self, slots: &Arc<Semaphore>, work: W) -> Result<(), SlotsFinished> {
        let held = match self {
            Slot::Reserved(held) => held,
            Slot::Awaited => Arc::clone(slots).acquire_owned().await.map_err(|_closed| SlotsFinished)?,
        };
        work.await;
        drop(held);
        Ok(())
    }
}

/// Frees one work item's key however its task ends: run out, cancelled, or
/// unwound.
struct Release<'a, K: Eq + Hash, F: FnOnce()> {
    /// The slots the key is freed in.
    inner: &'a SlotsInner<K>,
    /// The key the work item holds.
    key: K,
    /// The owner's callback, taken when the work was cancelled.
    freed: Option<F>,
}

impl<K: Eq + Hash, F: FnOnce()> Release<'_, K, F> {
    /// Free the key without telling the owner: the slots are shutting down.
    fn cancelled(mut self) {
        self.freed = None;
    }
}

impl<K: Eq + Hash, F: FnOnce()> Drop for Release<'_, K, F> {
    // Freeing the key is cleanup that must run however the task ends, which
    // no derive expresses.
    fn drop(&mut self) {
        let refused = self
            .inner
            .in_flight
            .remove(&self.key)
            .is_some_and(|(_, contention)| contention == Contention::Refused);
        if refused && let Some(freed) = self.freed.take() {
            freed();
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::keyed_slots::{Admission, KeyedSlots, SlotsFinished, Unreserved};
    use std::{future, num::NonZeroUsize, pin::pin, time::Duration};
    use tokio::{
        sync::{mpsc, oneshot},
        task::yield_now,
        time::{sleep, timeout},
    };
    use tokio_util::sync::CancellationToken;

    fn slots(width: usize) -> KeyedSlots<u32> {
        KeyedSlots::new(NonZeroUsize::new(width).expect("a positive width"), CancellationToken::new())
    }

    async fn within<T>(what: impl Future<Output = T>) -> T {
        timeout(Duration::from_secs(5), what).await.expect("done within the timeout")
    }

    async fn until_free(slots: &KeyedSlots<u32>, key: u32) {
        within(async {
            while slots.is_in_flight(&key) {
                yield_now().await;
            }
        })
        .await;
    }

    #[tokio::test]
    async fn work_offered_for_a_key_in_flight_is_refused_and_its_owner_is_told_when_the_key_frees() {
        let slots = slots(4);
        let (open, gate) = oneshot::channel::<()>();
        let (freed_tx, mut freed) = mpsc::unbounded_channel();
        let first = slots.offer(
            1,
            async move {
                gate.await.expect("the test opens the gate");
            },
            move || freed_tx.send(()).expect("the test reads the callbacks"),
        );
        pretty_assertions::assert_eq!(first, Admission::Started);
        pretty_assertions::assert_eq!(slots.offer(1, async {}, || {}), Admission::Busy);

        open.send(()).expect("the work waits on its gate");
        within(freed.recv()).await.expect("the owner is told the key freed");
        assert!(!slots.is_in_flight(&1), "the key is free before its owner is told");
        pretty_assertions::assert_eq!(slots.offer(1, async {}, || {}), Admission::Started);
    }

    #[tokio::test]
    async fn work_whose_key_was_never_contended_frees_it_without_telling_its_owner() {
        let slots = slots(4);
        let (done_tx, done) = oneshot::channel();
        let (freed_tx, mut freed) = mpsc::unbounded_channel::<()>();
        slots.offer(
            1,
            async move {
                done_tx.send(()).expect("the test waits for the work");
            },
            move || freed_tx.send(()).expect("the test reads the callbacks"),
        );
        within(done).await.expect("the work ran");
        until_free(&slots, 1).await;
        assert!(freed.try_recv().is_err(), "nobody asked for the key while it was held");
    }

    #[tokio::test]
    async fn work_beyond_the_width_waits_for_a_free_slot_while_its_offer_returns_at_once() {
        let slots = slots(1);
        let (open, gate) = oneshot::channel::<()>();
        let (ran_tx, mut ran) = mpsc::unbounded_channel();
        let blocking = ran_tx.clone();
        slots.offer(
            1,
            async move {
                gate.await.expect("the test opens the gate");
                blocking.send(1).expect("the test reads the log");
            },
            || {},
        );
        slots.offer(
            2,
            async move {
                ran_tx.send(2).expect("the test reads the log");
            },
            || {},
        );
        sleep(Duration::from_millis(50)).await;
        assert!(ran.try_recv().is_err(), "the second item waits for the only slot");
        open.send(()).expect("the first item waits on its gate");
        pretty_assertions::assert_eq!(within(ran.recv()).await, Some(1));
        pretty_assertions::assert_eq!(within(ran.recv()).await, Some(2));
    }

    #[tokio::test]
    async fn finishing_stops_running_and_queued_work_and_frees_every_key_without_callbacks() {
        let slots = slots(1);
        let (freed_tx, mut freed) = mpsc::unbounded_channel::<()>();
        let refused = freed_tx.clone();
        slots.offer(1, future::pending(), move || refused.send(()).expect("the test reads the callbacks"));
        slots.offer(2, future::pending(), move || freed_tx.send(()).expect("the test reads the callbacks"));
        pretty_assertions::assert_eq!(slots.offer(1, async {}, || {}), Admission::Busy);

        pretty_assertions::assert_eq!(within(slots.finish()).await, 2, "one running and one queued item were stopped");

        assert!(!slots.is_in_flight(&1) && !slots.is_in_flight(&2), "cancelled work frees its key");
        assert!(freed.try_recv().is_err(), "cancelled work tells no owner to offer again");
    }

    #[tokio::test]
    async fn trying_to_reserve_takes_a_free_slot_and_is_refused_while_every_slot_is_held() {
        let slots = slots(1);

        let reservation = slots.try_reserve().expect("the only slot is free");

        pretty_assertions::assert_eq!(slots.try_reserve().err(), Some(Unreserved::Full));
        drop(reservation);
    }

    #[tokio::test]
    async fn a_reservation_dropped_unused_frees_its_slot() {
        let slots = slots(1);
        let reservation = slots.try_reserve().expect("the only slot is free");

        drop(reservation);

        assert!(slots.try_reserve().is_ok(), "the dropped reservation's slot is free again");
    }

    #[tokio::test]
    async fn reserving_waits_until_a_slot_frees() {
        let slots = slots(1);
        let held = within(slots.reserve()).await.expect("the only slot is free");
        let mut waiting = pin!(slots.reserve());

        assert!(
            timeout(Duration::from_millis(50), &mut waiting).await.is_err(),
            "no slot frees while the only one is held"
        );
        drop(held);

        assert!(within(waiting).await.is_ok(), "the freed slot is reserved");
    }

    #[tokio::test]
    async fn work_offered_on_a_reservation_runs_in_the_reserved_slot_ahead_of_queued_work() {
        let slots = slots(1);
        let reservation = slots.try_reserve().expect("the only slot is free");
        let (ran_tx, mut ran) = mpsc::unbounded_channel();
        let queued = ran_tx.clone();
        slots.offer(
            2,
            async move {
                queued.send(2).expect("the test reads the log");
            },
            || {},
        );
        let (open, gate) = oneshot::channel::<()>();

        let admission = reservation.offer(
            1,
            async move {
                ran_tx.send(1).expect("the test reads the log");
                gate.await.expect("the test opens the gate");
            },
            || {},
        );

        pretty_assertions::assert_eq!(admission, Admission::Started);
        pretty_assertions::assert_eq!(within(ran.recv()).await, Some(1));
        pretty_assertions::assert_eq!(
            slots.try_reserve().err(),
            Some(Unreserved::Full),
            "the reserved work holds its slot while it runs"
        );
        sleep(Duration::from_millis(50)).await;
        assert!(ran.try_recv().is_err(), "the queued item waits while the reserved work holds the only slot");
        open.send(()).expect("the reserved work waits on its gate");
        pretty_assertions::assert_eq!(within(ran.recv()).await, Some(2));
    }

    #[tokio::test]
    async fn an_offer_on_a_reservation_for_a_key_in_flight_is_refused_and_frees_the_slot() {
        let slots = slots(1);
        let reservation = slots.try_reserve().expect("the only slot is free");
        let (ran_tx, ran) = oneshot::channel();
        slots.offer(
            1,
            async move {
                ran_tx.send(()).expect("the test waits for the work");
            },
            || {},
        );

        pretty_assertions::assert_eq!(reservation.offer(1, async {}, || {}), Admission::Busy);

        within(ran).await.expect("the queued work runs in the slot the refused reservation freed");
    }

    #[tokio::test]
    async fn finished_slots_reserve_nothing_and_never_start_work_offered_on_an_earlier_reservation() {
        let slots = slots(2);
        let reservation = slots.try_reserve().expect("a slot is free");
        let (ran_tx, mut ran) = mpsc::unbounded_channel::<()>();

        pretty_assertions::assert_eq!(within(slots.finish()).await, 0, "nothing was queued or running");

        pretty_assertions::assert_eq!(slots.try_reserve().err(), Some(Unreserved::Finished));
        pretty_assertions::assert_eq!(within(slots.reserve()).await.err(), Some(SlotsFinished));
        reservation.offer(
            1,
            async move {
                ran_tx.send(()).expect("the test reads the log");
            },
            || {},
        );
        until_free(&slots, 1).await;
        assert!(ran.try_recv().is_err(), "work offered to finished slots never starts");
    }

    #[tokio::test]
    async fn a_reservation_waiting_when_the_slots_finish_is_refused() {
        let slots = slots(1);
        let held = slots.try_reserve().expect("the only slot is free");
        let waiting = tokio::spawn({
            let slots = slots.clone();
            async move { slots.reserve().await.err() }
        });
        sleep(Duration::from_millis(50)).await;

        within(slots.finish()).await;

        pretty_assertions::assert_eq!(within(waiting).await.expect("the waiting task ends"), Some(SlotsFinished));
        drop(held);
    }

    #[tokio::test]
    async fn settling_waits_for_running_work_without_stopping_it() {
        let slots = slots(1);
        within(slots.settled()).await;
        let (open, gate) = oneshot::channel::<()>();
        let (done_tx, mut done) = mpsc::unbounded_channel();
        slots.offer(
            1,
            async move {
                gate.await.expect("the test opens the gate");
                done_tx.send(()).expect("the test reads the log");
            },
            || {},
        );
        let mut settling = pin!(slots.settled());

        assert!(
            timeout(Duration::from_millis(50), &mut settling).await.is_err(),
            "the slots are unsettled while the work runs"
        );
        open.send(()).expect("the work waits on its gate");

        within(settling).await;
        assert!(done.try_recv().is_ok(), "the work ran out rather than being stopped");
        pretty_assertions::assert_eq!(slots.offer(1, async {}, || {}), Admission::Started, "settled slots still take work");
    }
}
