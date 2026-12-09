//! The tickets detached tenancy work is offered to its slots under.
//!
//! Provisioning a tenant, building its runtime, tearing an evicted runtime
//! down and scheduling the wake that follows run detached in keyed slots that
//! only bound how many run at once. Each piece of work is offered under a
//! ticket of its own, so no slot ever refuses one as busy.

use andromeda_task_runtime::keyed_slots::{Admission, KeyedSlots, SlotReservation};
use std::sync::atomic::{AtomicU64, Ordering};

/// The ticket the next piece of work is offered under, unique across every
/// set of slots in the process.
static NEXT_TICKET: AtomicU64 = AtomicU64::new(0);

/// The key one piece of detached tenancy work is offered to its slots under.
///
/// Work for one tenant that must not overlap is kept apart by its owner, not
/// by the slots: the flights join every request for a tenant to the work under
/// way, while two runtimes of one tenant, built one after the other, may be
/// torn down at once.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SlotTicket(u64);

impl SlotTicket {
    /// A ticket no work has held yet.
    fn next() -> SlotTicket {
        SlotTicket(NEXT_TICKET.fetch_add(1, Ordering::Relaxed))
    }
}

/// Hand `work` to `slots` under a ticket of its own, to run once a slot frees.
pub(super) fn offer_ticketed<W: Future<Output = ()> + Send + 'static>(slots: &KeyedSlots<SlotTicket>, work: W) {
    // A ticket no work has held is never in flight, so the offer is never
    // refused and no owner waits on a `freed` callback.
    match slots.offer(SlotTicket::next(), work, || {}) {
        Admission::Started | Admission::Busy => {}
    }
}

/// Run `work` in the slot `reservation` holds, under a ticket of its own.
pub(super) fn offer_reserved<W: Future<Output = ()> + Send + 'static>(reservation: SlotReservation<SlotTicket>, work: W) {
    // A ticket no work has held is never in flight, so the offer is never
    // refused and the reserved slot always runs the work.
    match reservation.offer(SlotTicket::next(), work, || {}) {
        Admission::Started | Admission::Busy => {}
    }
}

#[cfg(test)]
mod tests {
    use crate::runtime::slot_ticket::{SlotTicket, offer_reserved, offer_ticketed};
    use andromeda_task_runtime::keyed_slots::{KeyedSlots, Unreserved};
    use std::{num::NonZeroUsize, time::Duration};
    use tokio::{
        sync::{mpsc, oneshot},
        time::timeout,
    };
    use tokio_util::sync::CancellationToken;

    fn slots(width: usize) -> KeyedSlots<SlotTicket> {
        KeyedSlots::new(NonZeroUsize::new(width).expect("a positive width"), CancellationToken::new())
    }

    #[test]
    fn every_ticket_differs_from_every_earlier_one() {
        let first = SlotTicket::next();
        let second = SlotTicket::next();
        assert_ne!(first, second);
    }

    #[tokio::test]
    async fn ticketed_work_runs_side_by_side_up_to_the_width() {
        let slots = slots(2);
        let (ran_tx, mut ran) = mpsc::unbounded_channel();
        let (open, gate) = oneshot::channel::<()>();
        let first = ran_tx.clone();
        offer_ticketed(&slots, async move {
            first.send(1).expect("the test reads the log");
            gate.await.expect("the test opens the gate");
        });
        offer_ticketed(&slots, async move {
            ran_tx.send(2).expect("the test reads the log");
        });

        let mut seen = [
            timeout(Duration::from_secs(5), ran.recv()).await.expect("the first item runs"),
            timeout(Duration::from_secs(5), ran.recv()).await.expect("the second item runs"),
        ];
        seen.sort_unstable();

        pretty_assertions::assert_eq!(seen, [Some(1), Some(2)], "neither item is refused while the other runs");
        open.send(()).expect("the first item waits on its gate");
    }

    #[tokio::test]
    async fn reserved_work_holds_its_slot_until_it_ends() {
        let slots = slots(1);
        let reservation = slots.try_reserve().expect("the only slot is free");
        let (open, gate) = oneshot::channel::<()>();
        let (started_tx, started) = oneshot::channel();

        offer_reserved(reservation, async move {
            started_tx.send(()).expect("the test waits for the work");
            gate.await.expect("the test opens the gate");
        });

        timeout(Duration::from_secs(5), started)
            .await
            .expect("the work starts")
            .expect("the work reports");
        pretty_assertions::assert_eq!(slots.try_reserve().err(), Some(Unreserved::Full));
        open.send(()).expect("the work waits on its gate");
        timeout(Duration::from_secs(5), slots.settled()).await.expect("the work ends");
        assert!(slots.try_reserve().is_ok(), "the ended work freed its slot");
    }
}
