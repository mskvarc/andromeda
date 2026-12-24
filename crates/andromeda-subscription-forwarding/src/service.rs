//! The service tying the distributed subscription side together.

use crate::{
    companion_comparison::CompanionComparison,
    left_copies::LeftCopies,
    mapping::{ForwardedSubscriptionRouter, SubscriptionForwardingStore},
    receiver::ReceiverEndpoint,
    redirect_ledger::RedirectLedger,
    source_round::WalkPosition,
    source_worklist::SourceWorklist,
    step_runner::StepRunner,
    withdrawal_ledger::WithdrawalLedger,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_delivery::dispatch::TransportDispatcher;
use andromeda_entity::query::EntityQueryService;
use andromeda_federation::FederationService;
use andromeda_jsonld::engine::processor::JsonLdEngine;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_registration::store::{registration_directory::RegistrationDirectory, registration_routing::RegistrationRouting};
use andromeda_retry::{retry_delay::RetryDelay, tokio_retry_delay::TokioRetryDelay};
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
    /// The companions and copies owed an update.
    pub(crate) redirects: Arc<dyn RedirectLedger>,
    /// The copies owed their deletion at a source.
    pub(crate) withdrawals: Arc<dyn WithdrawalLedger>,
    /// What has fallen due at each source.
    pub(crate) worklist: Arc<dyn SourceWorklist>,
    /// How far the companions were compared with the registrations.
    pub(crate) comparisons: Arc<dyn CompanionComparison>,
    /// The platform-wide route from minted identifiers to tenants.
    pub(crate) router: Arc<dyn ForwardedSubscriptionRouter>,
    /// The registrations copies are placed at: one read back by identifier,
    /// or every active one.
    pub(crate) directory: Arc<dyn RegistrationDirectory>,
    /// The registrations of the entities a subscription selects.
    pub(crate) routing: Arc<dyn RegistrationRouting>,
    /// Forwarding to context sources.
    pub(crate) federation: Arc<FederationService>,
    /// Local entity reads for re-assembly.
    pub(crate) entity_query: Arc<EntityQueryService>,
    /// Delivery to the local subscriber's endpoint.
    pub(crate) transport: Arc<TransportDispatcher>,
    /// JSON-LD processing for the entities re-assembled.
    pub(crate) engine: JsonLdEngine,
    /// How long a copy placement holds its claim before the background pass
    /// takes it for abandoned and sends the copy again. A placement whose
    /// registration lets it take longer is held by its step, which the pass does
    /// not disturb.
    pub(crate) placement_lease: Duration,
    /// Runs the steps a request or a notification calls for apart from it.
    pub(crate) steps: Arc<dyn StepRunner>,
    /// Waits between the attempts at what the source a registration stopped naming
    /// still holds.
    #[builder(default = Arc::new(TokioRetryDelay))]
    pub(crate) left_copy_delay: Arc<dyn RetryDelay>,
    /// The copies those attempts are made for.
    #[builder(default = Arc::new(LeftCopies::default()), setter(skip))]
    pub(crate) left_copies: Arc<LeftCopies>,
    /// Where the last pass stopped on its way over the sources.
    #[builder(default = WalkPosition::default(), setter(skip))]
    pub(crate) walk_position: WalkPosition,
    /// One lock per local subscription whose companion a step is bringing up to
    /// date, or withdrawing. Such a step reads the mappings and then writes the
    /// companion, the claims and the debts, so two of them at once would act on
    /// what the other is changing. It reaches no context source.
    ///
    /// A pool entry exists only while a step holds or awaits it. One broker
    /// serves a tenant database. A tenant that is unloaded and loaded again has two
    /// runtimes for a moment, each with a lock of its own, and the store keeps
    /// their steps apart then: a copy has one record and a subscription one
    /// companion.
    #[builder(default = LockPool::new(), setter(skip))]
    pub(crate) lifecycle_steps: LockPool<Identifier>,
    /// One lock per copy, named by its local subscription and its registration,
    /// that a step is placing, updating, replacing or withdrawing.
    ///
    /// The deletion of a withdrawn copy takes none: the copy has left the
    /// mappings under an identifier nothing sends again.
    #[builder(default = LockPool::new(), setter(skip))]
    pub(crate) copy_steps: LockPool<(Identifier, Identifier)>,
}
