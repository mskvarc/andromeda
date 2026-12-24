//! The comparison of the companions with the registrations that may have started to
//! match them.
//!
//! A registration that starts to match is announced to the companion (clause
//! 5.11.7), and the copy it calls for is placed for that notification. Nothing
//! names the copy before, so a broker that stops, or can't deliver to its own
//! address, would never place it. The write of a registration therefore asks for a
//! comparison in its own transaction, and the background pass goes through the
//! companions once and claims each copy that is missing.
//!
//! One walk serves every registration written before it began, however many there
//! are. What is written during a walk is for the next one. The walk outlives the
//! process, since the ledger holds how far it has come.

use crate::error::SubscriptionForwardingError;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use chrono::{DateTime, Utc};
use futures::future::BoxFuture;

/// Where a page of a walk begins, as the ledger names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComparisonStart {
    /// The `modifiedAt` of the first registration the walk compares.
    pub since: DateTime<Utc>,
    /// The key of the local subscription before the page.
    pub after: i64,
}

/// A page of the walk under way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComparisonPage {
    /// Where the page begins.
    pub start: ComparisonStart,
    /// The key of its last local subscription, `None` when it holds none, which
    /// ends the walk.
    pub end: Option<i64>,
    /// The local subscriptions whose companions are to be compared.
    pub companions: Vec<Identifier>,
}

/// The ledger of the comparison.
pub trait CompanionComparison: Send + Sync + 'static {
    /// The next page of up to `limit` companions of the walk under way, beginning
    /// one when a registration was written since the last and the notification of
    /// it had its time. `None` when there is nothing to compare.
    fn next_page<'life0, 'async_trait>(&'life0 self, limit: u32) -> BoxFuture<'async_trait, Result<Option<ComparisonPage>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait;

    /// Record that every companion of `page` was compared. A walk that is not where
    /// the page began is left as it is.
    fn compared<'life0, 'life1, 'async_trait>(&'life0 self, page: &'life1 ComparisonPage) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;
}
