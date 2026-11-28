//! A notification whose slot is claimed and whose request is written, held
//! until it is sent.
//!
//! A sender reaches the subscription store before the send (the slot claim)
//! and after it (the outcome), and the send itself waits on a remote
//! endpoint. Holding the claimed notification as a value lets a caller run
//! the store phases under one discipline and the send under another.

use crate::{delivered_notification::DeliveredNotification, notification_outcome::notification_outcome};
use andromeda_delivery::{dispatch::TransportDispatcher, endpoint::transport::EndpointTransport, request::DeliveryRequest};
use andromeda_subscription::{notification_slot::OutcomeRecord, outcome_tally::OutcomeTally};

/// One notification ready to send: its slot is claimed, its `@context`
/// resolved and its request written.
///
/// A subscription found due prepares at most one, and the outcome of sending
/// it is recorded with what its claim left to record.
#[derive(Debug)]
pub struct PreparedNotification {
    /// The binding the subscription's endpoint is reached over.
    pub(crate) transport: EndpointTransport,
    /// The written notification and its addressing; its subscription is the
    /// one the outcome is recorded on.
    pub(crate) request: DeliveryRequest,
    /// What the outcome write adds to the outcome, as the slot claim left it.
    pub(crate) record: OutcomeRecord,
}

impl PreparedNotification {
    /// Send the notification over `dispatcher`, answering the outcome to
    /// record on its subscription.
    ///
    /// Reaches only the endpoint, never the subscription store.
    pub(crate) async fn send(self, dispatcher: &TransportDispatcher) -> DeliveredNotification {
        let delivery = dispatcher.deliver(&self.transport, &self.request).await;
        DeliveredNotification {
            tally: OutcomeTally::new(notification_outcome(&delivery), self.record),
            subscription_id: self.request.subscription_id,
        }
    }
}
