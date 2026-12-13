//! Focused tenant-state resolution for subscription routes.

use andromeda_context_space::context_target::ContextTarget;
use andromeda_http_context_registry::tenant_context_hosting::TenantContextHosting;
use andromeda_http_extraction::{
    context_target::{ContextTargetProvider, ExistingTargetedTenantState, SnapshotTargetResolver},
    creating_targeted_tenant::CreatingTargetedTenantState,
    creating_tenant::{CreatingTenantState, CreationAdmission},
    tenant_state::ExistingTenantState,
};
use andromeda_jsonld::engine::processor::JsonLdEngine;
use andromeda_subscription::{
    csource::CsrSubscriptionVariant,
    entity::EntitySubscriptionVariant,
    lifecycle::SubscriptionService,
    subscription_admission::SubscriptionAdmission,
};
use andromeda_tenancy::runtime::lease::RuntimeLease;
use std::sync::Arc;
use typed_builder::TypedBuilder;

/// The complete subscription capability set exposed by one tenant.
#[derive(TypedBuilder)]
pub struct SubscriptionRouteServices {
    /// Keeps the tenant runtime resident for the life of the request holding
    /// this capability set, so eviction never closes its pools mid-request.
    pub runtime_lease: RuntimeLease,
    /// Tenant's ordinary live context branch.
    pub live_target: ContextTarget,
    /// Snapshot URI to durable branch resolution.
    pub snapshot_targets: Arc<dyn SnapshotTargetResolver>,
    /// Entity-subscription lifecycle policy.
    pub subscriptions: Arc<SubscriptionService<EntitySubscriptionVariant>>,
    /// Context-source-subscription lifecycle policy.
    pub csource_subscriptions: Arc<SubscriptionService<CsrSubscriptionVariant>>,
    /// The validation both lifecycles run on a create body before they read
    /// or write the store.
    pub admission: SubscriptionRouteAdmission,
    /// The tenant's JSON-LD processor, which resolves the `@context` a
    /// subscription response names (clause 5.2.3).
    pub engine: JsonLdEngine,
    /// The tenant's host of the contexts its responses and subscriptions name
    /// when no single URL names them (Annex C.8, clause 5.8.1.4).
    pub context_hosting: TenantContextHosting,
}

/// What the subscription binding's creating routes judge a create body with
/// before they read or write the store.
pub struct SubscriptionRouteAdmission {
    /// Entity subscriptions (clause 5.8.1).
    pub subscriptions: Arc<SubscriptionAdmission<EntitySubscriptionVariant>>,
    /// Context Source Registration Subscriptions (clause 5.11.2).
    pub csource_subscriptions: Arc<SubscriptionAdmission<CsrSubscriptionVariant>>,
}

/// Existing-tenant extraction specialized to subscription capabilities.
pub(crate) type SubscriptionTenantState = ExistingTargetedTenantState<Arc<SubscriptionRouteServices>>;
/// Creating-tenant extraction specialized to subscription capabilities.
pub(crate) type SubscriptionTenantStateOrCreate = CreatingTargetedTenantState<SubscriptionRouteServices>;
/// Existing live tenant state for context-source subscription routes.
pub(crate) type CsourceSubscriptionTenantState = ExistingTenantState<Arc<SubscriptionRouteServices>>;
/// Creating live tenant state for context-source subscription routes.
pub(crate) type CsourceSubscriptionTenantStateOrCreate = CreatingTenantState<SubscriptionRouteServices>;

impl CreationAdmission for SubscriptionRouteServices {
    type Admission = SubscriptionRouteAdmission;

    fn admission(&self) -> &SubscriptionRouteAdmission {
        &self.admission
    }
}

impl ContextTargetProvider for SubscriptionRouteServices {
    fn live_target(&self) -> &ContextTarget {
        &self.live_target
    }

    fn snapshot_target_resolver(&self) -> &dyn SnapshotTargetResolver {
        self.snapshot_targets.as_ref()
    }
}
