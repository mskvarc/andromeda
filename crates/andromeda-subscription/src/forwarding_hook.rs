//! The distributed side of a subscription's lifecycle, kept behind a port.
//!
//! Clause 5.8.1.4 has a created subscription provision a companion context
//! source registration subscription, clause 5.8.2.4 has an update follow it,
//! and clause 5.8.5.4 has a deletion tear down both the companion and every
//! copy forwarded to a context source. Subscription policy states those
//! moments here and stays ignorant of registrations, forwarding and transport.
//!
//! Each moment names the subscription alone. The hook reads it as the store
//! holds it when it acts, so of two updates that overtake each other the later
//! one is what every copy ends up holding. What a hook does not finish is no
//! matter of the moment it was told of: the store owes the companion and the
//! copies an update in the transaction that writes the subscription, and owes
//! the copies their deletion in the one that deletes it. The context sources the
//! creating request had passed through are stored with the subscription, so the
//! hook reads them there.
//!
//! A deletion is two moments, not one. The store removes a subscription's
//! forwarding mappings together with the subscription itself, so what the
//! deletion must tear down elsewhere is captured as a [`SubscriptionTeardown`]
//! before the local row goes, and handed back to the hook once it has.
//!
//! An expiry keeps the row, which an update with a future `expiresAt` makes
//! active again (clause 5.8.2.4), and its mappings with it. Clause 5.8.1.4
//! stops every notification once a subscription expires, so the hook withdraws
//! the companion and every forwarded copy then, leaving the context sources as
//! a deletion would; a revived subscription is provisioned afresh by its update.

use crate::error::SubscriptionError;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use futures::future::BoxFuture;
use std::sync::Arc;

/// A copy of a local subscription placed at one registration's context source
/// (clause 5.8.1.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardedCopy {
    /// The registration whose source holds the copy.
    pub registration: Identifier,
    /// The identifier the copy carries at the source.
    pub remote_subscription: Identifier,
}

/// What deleting a subscription must tear down beyond its own row
/// (clause 5.8.5.4), captured while the forwarding mappings still exist.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubscriptionTeardown {
    /// The companion context source registration subscription, if one was linked.
    pub companion: Option<Identifier>,
    /// Every copy forwarded to a context source.
    pub forwarded: Vec<ForwardedCopy>,
}

/// Observes committed entity-subscription lifecycle changes to drive their
/// distributed counterparts.
///
/// Each moment but the capture of a teardown is reported after it has
/// committed, and the hook answers for what becomes of it: whoever reports it is
/// told nothing, and waits for the context sources only as long as the hook has
/// it wait.
pub trait SubscriptionForwardingHook: Send + Sync + 'static {
    /// The subscription `id` was created or updated and stored (clauses 5.8.1.4
    /// and 5.8.2.4).
    fn written(self: Arc<Self>, id: Identifier) -> BoxFuture<'static, ()>;

    /// What deleting the subscription `id` must tear down, read before its row
    /// and the mappings that cascade with it are deleted.
    fn teardown_of<'life0, 'life1, 'async_trait>(
        &'life0 self,
        id: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<SubscriptionTeardown, SubscriptionError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// The subscription `id` was deleted, and `teardown` is what it left
    /// standing elsewhere.
    fn deleted(self: Arc<Self>, id: Identifier, teardown: SubscriptionTeardown) -> BoxFuture<'static, ()>;

    /// The subscription `id` expired; its row and forwarding mappings still
    /// exist, and everything it left standing elsewhere is withdrawn.
    fn expired(self: Arc<Self>, id: Identifier) -> BoxFuture<'static, ()>;
}
