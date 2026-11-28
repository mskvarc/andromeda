//! The outcome of a sent notification, held until it is recorded on its
//! subscription.

use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_subscription::outcome_tally::OutcomeTally;

/// One sent notification's outcome, not yet recorded.
///
/// Clause 5.8.6 stamps `lastSuccess` or `lastFailure` once the endpoint
/// answers; the tally carries that outcome with what the slot claim left the
/// write to add.
#[derive(Debug)]
pub struct DeliveredNotification {
    /// The subscription the outcome is recorded on.
    pub(crate) subscription_id: Identifier,
    /// The outcome, with what the slot claim left to record.
    pub(crate) tally: OutcomeTally,
}
