//! Correlating an outgoing MQTT publish with the event that completes it.
//!
//! `rumqttc`'s `publish` returns once the publish is queued for the event
//! loop, before the packet is written or even assigned an identifier, so a
//! caller cannot key on the packet id to await its acknowledgement. The event
//! loop is the only place that sees both the `Outgoing::Publish(pkid)` when a
//! publish is written and the `PubAck` (`QoS` 1) or `PubComp` (`QoS` 2) that
//! later completes it. Publishes are registered here in send order (the
//! delivery path holds a lock across register-and-publish, so the registration
//! order matches the wire order). A `QoS` 0 publish is resolved when it is
//! written, since nothing acknowledges it; a `QoS` 1 or 2 publish is assigned
//! its id then, and resolved when the matching acknowledgement arrives.
//!
//! Once its connection is down or abandoned the tracker is closed for good:
//! the event loop may still report a packet it took before it stopped, and a
//! closed tracker resolves nothing on it, so no publish is reported complete
//! on another one's acknowledgement.

use std::collections::{HashMap, VecDeque};
use tokio::sync::oneshot;

/// What completes a publish at its `QoS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AckKind {
    /// `QoS` 0 completes once the client has written it: a packet the client
    /// refuses to write, or a connection lost first, fails it instead.
    Written,
    /// `QoS` 1 completes on `PUBACK`.
    PubAck,
    /// `QoS` 2 completes on `PUBCOMP`, after the `PUBREC`/`PUBREL` handshake.
    PubComp,
}

/// One publish awaiting its broker acknowledgement.
#[derive(Debug)]
struct PendingPublish {
    /// What completes this publish.
    completes_on: AckKind,
    /// Resolved once that happens; dropped if the connection fails first,
    /// which the delivery path reads as a retryable failure.
    sender: oneshot::Sender<()>,
}

/// The publishes of a connection that is up, from registration to completion.
#[derive(Debug, Default)]
pub struct PendingPublishes {
    /// Publishes registered but not yet seen on the wire, in send order.
    unassigned: VecDeque<PendingPublish>,
    /// `QoS` 1 and 2 publishes on the wire, keyed by the packet id the event
    /// loop assigned.
    in_flight: HashMap<u16, PendingPublish>,
}

/// Correlates outgoing publishes with their acknowledgements for one connection.
#[derive(Debug)]
pub enum AckTracker {
    /// The connection carries publishes, and each is resolved as its packet
    /// is written or acknowledged.
    Open(PendingPublishes),
    /// The connection is down or abandoned: every publish on it has failed,
    /// one registered later fails at once, and nothing the event loop still
    /// reports resolves a publish.
    Closed,
}

impl AckTracker {
    /// A tracker for a connection that has just come up.
    #[must_use]
    pub fn open() -> AckTracker {
        AckTracker::Open(PendingPublishes::default())
    }

    /// The publishes being tracked, while the connection is up.
    const fn pending(&mut self) -> Option<&mut PendingPublishes> {
        match self {
            AckTracker::Open(pending) => Some(pending),
            AckTracker::Closed => None,
        }
    }

    /// Register a publish about to be sent, returning the receiver that resolves
    /// when it completes. On a closed tracker the receiver is already failed.
    pub fn register(&mut self, completes_on: AckKind) -> oneshot::Receiver<()> {
        let (sender, receiver) = oneshot::channel();
        if let Some(pending) = self.pending() {
            pending.unassigned.push_back(PendingPublish { completes_on, sender });
        }
        receiver
    }

    /// Drop the most recently registered publish, for a `publish` call that
    /// failed before its packet reached the wire.
    ///
    /// Sound only under the delivery path's publish lock, which is what makes
    /// "most recent" the publish that just failed rather than a concurrent one.
    pub fn cancel_last_registered(&mut self) {
        if let Some(pending) = self.pending() {
            pending.unassigned.pop_back();
        }
    }

    /// Take the next unsent publish off the queue once the event loop reports
    /// its `Outgoing::Publish`: a `QoS` 0 publish is complete, and a `QoS` 1 or
    /// 2 publish is now in flight under the packet id the event loop assigned.
    ///
    /// A `QoS` 0 publish carries no packet identifier, and the client reports
    /// it as 0 (MQTT 3.1.1 section 2.3.1, MQTT 5.0 section 2.2.1).
    pub fn on_outgoing_publish(&mut self, pkid: u16) {
        let Some(pending) = self.pending() else {
            return;
        };
        let Some(publish) = pending.unassigned.pop_front() else {
            return;
        };
        match publish.completes_on {
            // A dropped receiver means the delivery path already timed out.
            AckKind::Written => {
                let _ = publish.sender.send(());
            }
            AckKind::PubAck | AckKind::PubComp => {
                pending.in_flight.insert(pkid, publish);
            }
        }
    }

    /// Complete the publish a `PUBACK` acknowledges (`QoS` 1).
    pub fn on_puback(&mut self, pkid: u16) {
        self.complete(pkid, AckKind::PubAck);
    }

    /// Complete the publish a `PUBCOMP` acknowledges (`QoS` 2).
    pub fn on_pubcomp(&mut self, pkid: u16) {
        self.complete(pkid, AckKind::PubComp);
    }

    /// Resolve the in-flight publish for `pkid`, but only when `kind` is the
    /// acknowledgement it waits on: a `PUBACK` for a `QoS` 2 publish still
    /// mid-handshake leaves it in flight for its real `PUBCOMP`.
    fn complete(&mut self, pkid: u16, kind: AckKind) {
        let Some(pending) = self.pending() else {
            return;
        };
        let awaits_this = pending.in_flight.get(&pkid).is_some_and(|publish| publish.completes_on == kind);
        if awaits_this && let Some(publish) = pending.in_flight.remove(&pkid) {
            // A dropped receiver means the delivery path already timed out; the
            // acknowledgement is simply late, and there is nothing to resolve.
            let _ = publish.sender.send(());
        }
    }

    /// Fail every waiting publish and every one registered later, for a
    /// connection that has gone down or been abandoned.
    ///
    /// Dropping the senders resolves each receiver to a cancellation, which the
    /// delivery path turns into a retryable failure so the delivery queue retransmits.
    pub fn close(&mut self) {
        *self = AckTracker::Closed;
    }
}

#[cfg(test)]
mod tests {
    use crate::mqtt::ack::{AckKind, AckTracker};
    use pretty_assertions::assert_eq;
    use tokio::sync::oneshot::error::TryRecvError;

    #[test]
    fn a_qos1_publish_resolves_on_its_puback() {
        let mut tracker = AckTracker::open();
        let mut receiver = tracker.register(AckKind::PubAck);
        tracker.on_outgoing_publish(7);
        tracker.on_puback(7);
        assert_eq!(receiver.try_recv(), Ok(()), "the publish is acknowledged");
    }

    #[test]
    fn a_qos2_publish_resolves_on_pubcomp_not_puback() {
        let mut tracker = AckTracker::open();
        let mut receiver = tracker.register(AckKind::PubComp);
        tracker.on_outgoing_publish(3);
        // A stray PUBACK for the same id must not complete a QoS 2 publish.
        tracker.on_puback(3);
        assert!(receiver.try_recv().is_err(), "PUBACK does not complete a QoS 2 publish");
        tracker.on_pubcomp(3);
        assert_eq!(receiver.try_recv(), Ok(()), "PUBCOMP completes it");
    }

    #[test]
    fn publishes_are_assigned_ids_in_send_order() {
        let mut tracker = AckTracker::open();
        let mut first = tracker.register(AckKind::PubAck);
        let mut second = tracker.register(AckKind::PubAck);
        // The event loop reports the outgoing packets in the order they were sent.
        tracker.on_outgoing_publish(10);
        tracker.on_outgoing_publish(11);
        tracker.on_puback(11);
        tracker.on_puback(10);
        assert_eq!(first.try_recv(), Ok(()));
        assert_eq!(second.try_recv(), Ok(()));
    }

    #[test]
    fn a_qos0_publish_resolves_once_it_is_written() {
        let mut tracker = AckTracker::open();
        let mut receiver = tracker.register(AckKind::Written);
        assert!(receiver.try_recv().is_err(), "a queued publish is not yet delivered");
        tracker.on_outgoing_publish(0);
        assert_eq!(receiver.try_recv(), Ok(()), "the written publish is delivered");
    }

    #[test]
    fn qos0_publishes_beside_a_qos1_publish_resolve_in_send_order() {
        let mut tracker = AckTracker::open();
        let mut first = tracker.register(AckKind::Written);
        let mut acknowledged = tracker.register(AckKind::PubAck);
        let mut last = tracker.register(AckKind::Written);
        tracker.on_outgoing_publish(0);
        tracker.on_outgoing_publish(4);
        assert_eq!(first.try_recv(), Ok(()), "the first QoS 0 publish is written");
        assert!(last.try_recv().is_err(), "the last QoS 0 publish is still queued");
        tracker.on_outgoing_publish(0);
        assert_eq!(last.try_recv(), Ok(()), "the last QoS 0 publish is written");
        assert!(acknowledged.try_recv().is_err(), "the QoS 1 publish waits for its PUBACK");
        tracker.on_puback(4);
        assert_eq!(acknowledged.try_recv(), Ok(()), "the QoS 1 publish is acknowledged by its own PUBACK");
    }

    #[test]
    fn a_qos0_publish_the_connection_lost_before_writing_it_fails() {
        let mut tracker = AckTracker::open();
        let mut receiver = tracker.register(AckKind::Written);
        tracker.close();
        assert!(receiver.try_recv().is_err(), "an unwritten QoS 0 publish is not delivered");
    }

    #[test]
    fn a_failed_connection_cancels_every_waiter() {
        let mut tracker = AckTracker::open();
        let mut still_unsent = tracker.register(AckKind::PubAck);
        let mut on_the_wire = tracker.register(AckKind::PubComp);
        // The first registered publish reaches the wire; the second has not yet.
        tracker.on_outgoing_publish(1);
        tracker.close();
        assert!(still_unsent.try_recv().is_err(), "a waiter cancels whether or not it reached the wire");
        assert!(on_the_wire.try_recv().is_err(), "the in-flight waiter cancels too");
    }

    #[test]
    fn a_publish_that_never_reached_the_wire_is_cancelled() {
        let mut tracker = AckTracker::open();
        let mut receiver = tracker.register(AckKind::PubAck);
        tracker.cancel_last_registered();
        assert!(receiver.try_recv().is_err(), "the cancelled waiter never resolves");
    }

    /// The event loop of an abandoned connection may still report a packet it
    /// took before it stopped, which is not the packet of a publish
    /// registered since.
    #[test]
    fn a_closed_tracker_fails_a_later_publish_at_once_and_resolves_nothing_the_event_loop_still_reports() {
        let mut tracker = AckTracker::open();
        tracker.close();
        let mut written = tracker.register(AckKind::Written);
        let mut acknowledged = tracker.register(AckKind::PubAck);
        tracker.on_outgoing_publish(0);
        tracker.on_outgoing_publish(5);
        tracker.on_puback(5);
        assert_eq!(written.try_recv(), Err(TryRecvError::Closed), "a QoS 0 publish on a closed connection fails");
        assert_eq!(
            acknowledged.try_recv(),
            Err(TryRecvError::Closed),
            "a QoS 1 publish on a closed connection fails"
        );
    }
}
