//! The service tying the distributed subscription side together.

use crate::{
    mapping::{ForwardedSubscriptionRouter, SubscriptionForwardingStore},
    receiver::ReceiverEndpoint,
    redirect_ledger::RedirectLedger,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_delivery::dispatch::TransportDispatcher;
use andromeda_entity::query::EntityQueryService;
use andromeda_federation::FederationService;
use andromeda_jsonld::engine::processor::JsonLdEngine;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_registration::store::registration_directory::RegistrationDirectory;
use andromeda_subscription::{
    csource::CsrSubscriptionVariant,
    lifecycle::SubscriptionService,
    store::{notification_accounting::NotificationAccounting, subscription_lookup::SubscriptionLookup},
};
use andromeda_tenancy::tenant_ref::TenantRef;
use lockable::LockPool;
use std::{sync::Arc, time::Duration};
use typed_builder::TypedBuilder;

/// The capabilities one tenant's distributed subscription side is built from.
#[derive(TypedBuilder)]
pub struct SubscriptionForwardingService {
    /// Live context branch used by this federation-only service.
    pub(crate) live_target: ContextTarget,
    /// The endpoint context sources notify this broker at.
    pub(crate) receiver: ReceiverEndpoint,
    /// The tenant the service belongs to.
    pub(crate) tenant: TenantRef,
    /// The entity subscriptions being mirrored, read back by identifier.
    pub(crate) lookup: Arc<dyn SubscriptionLookup>,
    /// Where each re-assembled notification claims its subscription's slot and
    /// records its outcome.
    pub(crate) accounting: Arc<dyn NotificationAccounting>,
    /// The context source registration subscriptions the companions live in.
    pub(crate) csource_subscriptions: Arc<SubscriptionService<CsrSubscriptionVariant>>,
    /// The tenant-scoped identifier mappings.
    pub(crate) mappings: Arc<dyn SubscriptionForwardingStore>,
    /// The companions and copies owed the current receiver.
    pub(crate) redirects: Arc<dyn RedirectLedger>,
    /// The platform-wide route from minted identifiers to tenants.
    pub(crate) router: Arc<dyn ForwardedSubscriptionRouter>,
    /// The registrations copies are placed at: one read back by identifier,
    /// or every active one a companion selects.
    pub(crate) directory: Arc<dyn RegistrationDirectory>,
    /// Forwarding to context sources.
    pub(crate) federation: Arc<FederationService>,
    /// Local entity reads for re-assembly.
    pub(crate) entity_query: Arc<EntityQueryService>,
    /// Delivery to the local subscriber's endpoint.
    pub(crate) transport: Arc<TransportDispatcher>,
    /// JSON-LD processing for the entities re-assembled.
    pub(crate) engine: JsonLdEngine,
    /// How long a copy placement holds its claim before the claim counts as
    /// abandoned and is taken over. It outlasts every placement still under
    /// way, so a claim is never taken from a placement that may yet send.
    pub(crate) placement_lease: Duration,
    /// One lock per local subscription whose lifecycle step is in flight.
    ///
    /// The steps of one subscription (creation, update, expiry, deletion) read
    /// the companion and copy mappings and then act on them at the sources, so
    /// two of them running at once act on what the other is changing. A pool
    /// entry exists only while a step holds or awaits it. One broker serves a
    /// tenant database, so the lock is per process.
    #[builder(default = LockPool::new(), setter(skip))]
    pub(crate) lifecycle_steps: LockPool<Identifier>,
}
