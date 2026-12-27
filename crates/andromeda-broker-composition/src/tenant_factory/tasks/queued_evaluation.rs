//! Evaluating one queued notification as an operation of its own.
//!
//! The drain claims deliveries and hands each to its transport, which evaluates the
//! change once more and may read Linked Entities from Context Sources for it. What
//! it reads is held until the notification is sent, and counts against the budget
//! of answers until then, as it does for a change evaluated on commit.

use andromeda_federation::operation_answers::holding_answers;
use andromeda_notification::{
    delivery_entry::DeliveryEntry,
    delivery_transport::{DeliveryDisposition, NotificationDeliveryTransport},
};
use futures::future::BoxFuture;
use std::sync::Arc;

/// The transport of the drain, each delivery of which is one operation.
pub(super) struct QueuedEvaluation<T>(
    /// What evaluates and sends a delivery.
    pub(super) Arc<T>,
);

impl<T: NotificationDeliveryTransport> NotificationDeliveryTransport for QueuedEvaluation<T> {
    fn deliver<'a>(&'a self, entry: &'a DeliveryEntry) -> BoxFuture<'a, DeliveryDisposition> {
        Box::pin(holding_answers(self.0.deliver(entry)))
    }
}

#[cfg(test)]
mod tests {
    use crate::tenant_factory::tasks::queued_evaluation::QueuedEvaluation;
    use andromeda_context_commit::{store_instant::StoreInstant, write_id::WriteId, write_ordinal::WriteOrdinal};
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_federation::operation_answers::is_within_operation;
    use andromeda_ngsi_ld_model::entity_change::{EntityChange, EntityLifecycle};
    use andromeda_notification::{
        delivery_entry::{DeliveryEntry, DeliveryKey, NewerDelivery},
        delivery_transport::{DeliveryDisposition, NotificationDeliveryTransport},
        notification_event::{NotificationEvent, NotificationEventKey},
    };
    use chrono::Utc;
    use futures::future::BoxFuture;
    use std::sync::Arc;
    use uuid::Uuid;

    /// Delivers within an operation alone.
    struct WithinAnOperation;

    impl NotificationDeliveryTransport for WithinAnOperation {
        fn deliver<'a>(&'a self, _entry: &'a DeliveryEntry) -> BoxFuture<'a, DeliveryDisposition> {
            Box::pin(async {
                assert!(is_within_operation());
                DeliveryDisposition::Delivered
            })
        }
    }

    #[tokio::test]
    async fn each_queued_delivery_is_an_operation() {
        let now = Utc::now();
        let event = NotificationEvent::builder()
            .key(NotificationEventKey::from(1_i64))
            .write_id(WriteId::from_uuid(Uuid::nil()))
            .event_ordinal(WriteOrdinal::at(0))
            .change(EntityChange::new(EntityLifecycle::Modified, Vec::new()))
            .entity_id("urn:ngsi-ld:Building:1".parse().expect("a valid identifier"))
            .created_at(now)
            .committed_at(StoreInstant::new(now))
            .build();
        let entry = DeliveryEntry {
            target: ContextTarget::Live,
            key: DeliveryKey::from(1_i64),
            subscription_id: "urn:ngsi-ld:Subscription:1".parse().expect("a valid identifier"),
            attempt_count: 0,
            next_attempt_at: now,
            event: Arc::new(event),
            newer: NewerDelivery::Absent,
        };
        let delivered = QueuedEvaluation(Arc::new(WithinAnOperation)).deliver(&entry).await;
        assert!(matches!(delivered, DeliveryDisposition::Delivered));
    }
}
