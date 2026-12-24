//! Construction of one tenant's subscription services, local and distributed.

use crate::{
    creation_admission::{csource_subscription_admission, entity_subscription_admission},
    event::subscription_change_sink::{BroadcastSubscriptionChangeSink, CoherentSubscriptionChangeSink},
    tenant_factory::{storage::TenantStorage, subscription_steps::SubscriptionSteps, tasks::TenantSignals, tenant_stores::TenantStores},
};
use andromeda_configuration::schema::{federation::query::FederatedQueryConfig, server::ServerConfig};
use andromeda_delivery::dispatch::TransportDispatcher;
use andromeda_entity::query::EntityQueryService;
use andromeda_federation::{FederationService, split_entities::resolve_split_entities};
use andromeda_jsonld::engine::processor::JsonLdEngine;
use andromeda_postgresql_context_store::{subscription::repo::SubscriptionRepository, subscription_forwarding::repo::SubscriptionForwardingRepository};
use andromeda_registration::store::{registration_directory::RegistrationDirectory, registration_routing::RegistrationRouting};
use andromeda_subscription::{
    csource::CsrSubscriptionVariant,
    entity::EntitySubscriptionVariant,
    filter_admission::SubscriptionFilterAdmission,
    forwarding_hook::SubscriptionForwardingHook,
    lifecycle::SubscriptionService,
    store::{notification_accounting::NotificationAccounting, subscription_lookup::SubscriptionLookup, subscription_records::SubscriptionRecords},
};
use andromeda_subscription_forwarding::{
    companion_comparison::CompanionComparison,
    mapping::{ForwardedSubscriptionRouter, SubscriptionForwardingStore},
    placement_terms::PlacementTerms,
    receiver::ReceiverEndpoint,
    redirect_ledger::RedirectLedger,
    reduced_copy::FilterCarriage,
    service::SubscriptionForwardingService,
    source_worklist::SourceWorklist,
    step_runner::StepRunner,
    withdrawal_ledger::WithdrawalLedger,
};
use andromeda_tenancy::tenant_ref::TenantRef;
use std::sync::Arc;

/// The subscription services one tenant answers requests with.
pub(super) struct SubscriptionServices {
    /// Entity subscriptions (clause 5.8).
    pub(super) entity: Arc<SubscriptionService<EntitySubscriptionVariant>>,
    /// Context Source Registration subscriptions (clause 5.11).
    pub(super) csource: Arc<SubscriptionService<CsrSubscriptionVariant>>,
    /// The distributed side of subscriptions, absent when nothing advertises
    /// an origin peers could deliver notifications back to.
    pub(super) forwarding: Option<Arc<SubscriptionForwardingService>>,
}

/// The subscription services a tenant's expiry sweeps delete through, over the
/// background stores.
///
/// Each deletes as the request-facing one does: the same change sinks keep the
/// notification workers' sets current, and the entity one withdraws an expired
/// subscription's copies through the tenant's one forwarding service.
pub(super) struct ExpiringSubscriptions {
    /// Entity subscriptions (clause 5.8).
    pub(super) entity: Arc<SubscriptionService<EntitySubscriptionVariant>>,
    /// Context Source Registration subscriptions (clause 5.11).
    pub(super) csource: Arc<SubscriptionService<CsrSubscriptionVariant>>,
}

/// The distributed edge one tenant's subscription forwarding is defined over.
///
/// The three belong together because each is required for the same thing to
/// exist: clauses 5.8.1.4 and 5.8.6 need an origin peers can reach, a
/// notification arriving there is routed back by the minted identifier, and the
/// subscriptions it was forwarded to are the registrations federation resolved.
pub(super) struct DistributedSubscriptionEdge<'edge> {
    /// The origin below which peers deliver notifications back to this broker.
    receiver: ReceiverEndpoint,
    /// The platform route from a minted subscription identifier to its tenant.
    router: &'edge Arc<dyn ForwardedSubscriptionRouter>,
    /// The forwarding service registered context sources are reached through.
    federation: &'edge Arc<FederationService>,
}

impl<'edge> DistributedSubscriptionEdge<'edge> {
    /// Resolve the edge from the terms the configured `apiRoot` gives.
    ///
    /// Without one the distributed side stays off, and the broker says so
    /// once per tenant.
    pub(super) fn resolve(
        terms: Option<&PlacementTerms>,
        router: &'edge Arc<dyn ForwardedSubscriptionRouter>,
        federation: &'edge Arc<FederationService>,
        tenant: &TenantRef,
    ) -> Option<DistributedSubscriptionEdge<'edge>> {
        let Some(terms) = terms else {
            tracing::info!(tenant = ?tenant, "subscription forwarding disabled: server.public_url is not set");
            return None;
        };
        Some(DistributedSubscriptionEdge {
            receiver: terms.receiver.clone(),
            router,
            federation,
        })
    }
}

/// The terms the companions and copies of every tenant are placed under: the
/// receiver below the `apiRoot` `server.public_url` configures and the carriage
/// the `splitEntities` default of `query` prescribes. `None` when no `apiRoot`
/// peers could reach is configured, which leaves the distributed side of
/// subscriptions off.
pub(crate) fn placement_terms(server: &ServerConfig, query: &FederatedQueryConfig) -> Option<PlacementTerms> {
    let receiver = server.public_url.as_ref().and_then(ReceiverEndpoint::from_advertised)?;
    Some(PlacementTerms {
        receiver,
        default_carriage: FilterCarriage::for_split(resolve_split_entities(query.split_entities, None)),
    })
}

/// Compose both subscription services and the distributed side joining them,
/// whose steps `steps` runs.
pub(super) fn compose_subscription_services(
    storage: &TenantStorage,
    signals: &TenantSignals,
    dispatcher: &Arc<TransportDispatcher>,
    edge: Option<DistributedSubscriptionEdge<'_>>,
    entity_query: &Arc<EntityQueryService>,
    filter_admission: SubscriptionFilterAdmission,
    steps: &SubscriptionSteps,
) -> SubscriptionServices {
    let csource = csource_subscription_service(&storage.serving, signals, filter_admission);
    let repository = Arc::new(storage.serving.subscription_repository());
    let forwarding = edge.map(|edge| compose_subscription_forwarding(edge, storage, dispatcher, entity_query, &csource, &repository, steps));
    SubscriptionServices {
        entity: entity_subscription_service(storage, &repository, &storage.serving.engine, signals, filter_admission, forwarding.as_ref()),
        csource,
        forwarding,
    }
}

/// Compose the subscription services the expiry sweeps delete through, over
/// the background stores, the entity one withdrawing copies through
/// `forwarding`.
pub(super) fn compose_expiring_subscriptions(
    storage: &TenantStorage,
    signals: &TenantSignals,
    filter_admission: SubscriptionFilterAdmission,
    forwarding: Option<&Arc<SubscriptionForwardingService>>,
) -> ExpiringSubscriptions {
    let repository = Arc::new(storage.background.subscription_repository());
    ExpiringSubscriptions {
        entity: entity_subscription_service(storage, &repository, &storage.background.engine, signals, filter_admission, forwarding),
        csource: csource_subscription_service(&storage.background, signals, filter_admission),
    }
}

/// The Context Source Registration subscription service over `stores`, one
/// of the tenant's two store sets.
fn csource_subscription_service(
    stores: &TenantStores,
    signals: &TenantSignals,
    filter_admission: SubscriptionFilterAdmission,
) -> Arc<SubscriptionService<CsrSubscriptionVariant>> {
    let repository = Arc::new(stores.csource_subscription_repository());
    Arc::new(SubscriptionService::new(
        Arc::clone(&repository) as Arc<dyn SubscriptionLookup>,
        repository,
        Arc::new(csource_subscription_admission(stores.engine.clone(), filter_admission)),
        Some(Arc::new(BroadcastSubscriptionChangeSink::new(signals.csource_subscription.clone()))),
    ))
}

/// The entity subscription service over `repository`, processing JSON-LD with
/// `engine`, whose changes keep the tenant's one subscription cache current,
/// with the distributed side of its lifecycle run by `forwarding`.
fn entity_subscription_service(
    storage: &TenantStorage,
    repository: &Arc<SubscriptionRepository>,
    engine: &JsonLdEngine,
    signals: &TenantSignals,
    filter_admission: SubscriptionFilterAdmission,
    forwarding: Option<&Arc<SubscriptionForwardingService>>,
) -> Arc<SubscriptionService<EntitySubscriptionVariant>> {
    let service = SubscriptionService::new(
        Arc::clone(repository) as Arc<dyn SubscriptionLookup>,
        Arc::clone(repository) as Arc<dyn SubscriptionRecords>,
        Arc::new(entity_subscription_admission(engine.clone(), filter_admission)),
        Some(Arc::new(CoherentSubscriptionChangeSink::new(
            signals.subscription.clone(),
            Arc::clone(&storage.subscription_cache),
            Arc::clone(repository) as Arc<dyn SubscriptionLookup>,
        ))),
    );
    Arc::new(match forwarding {
        Some(forwarding) => service.with_forwarding_hook(Arc::clone(forwarding) as Arc<dyn SubscriptionForwardingHook>),
        None => service,
    })
}

/// Compose the distributed side of subscriptions for one tenant, whose steps
/// `steps` runs.
fn compose_subscription_forwarding(
    edge: DistributedSubscriptionEdge<'_>,
    storage: &TenantStorage,
    dispatcher: &Arc<TransportDispatcher>,
    entity_query: &Arc<EntityQueryService>,
    csource_subscriptions: &Arc<SubscriptionService<CsrSubscriptionVariant>>,
    subscriptions: &Arc<SubscriptionRepository>,
    steps: &SubscriptionSteps,
) -> Arc<SubscriptionForwardingService> {
    Arc::new(
        SubscriptionForwardingService::builder()
            .live_target(storage.live_target.clone())
            .receiver(edge.receiver)
            .tenant(storage.tenant.clone())
            .lookup(Arc::clone(subscriptions) as Arc<dyn SubscriptionLookup>)
            .accounting(Arc::clone(subscriptions) as Arc<dyn NotificationAccounting>)
            .csource_subscriptions(Arc::clone(csource_subscriptions))
            .mappings(Arc::new(SubscriptionForwardingRepository::new(&storage.serving.pool)) as Arc<dyn SubscriptionForwardingStore>)
            .redirects(Arc::new(SubscriptionForwardingRepository::new(&storage.serving.pool)) as Arc<dyn RedirectLedger>)
            .withdrawals(Arc::new(SubscriptionForwardingRepository::new(&storage.serving.pool)) as Arc<dyn WithdrawalLedger>)
            .worklist(Arc::new(SubscriptionForwardingRepository::new(&storage.serving.pool)) as Arc<dyn SourceWorklist>)
            .comparisons(Arc::new(SubscriptionForwardingRepository::new(&storage.serving.pool)) as Arc<dyn CompanionComparison>)
            .router(Arc::clone(edge.router))
            .directory(Arc::clone(&storage.serving.registrations) as Arc<dyn RegistrationDirectory>)
            .routing(Arc::clone(&storage.serving.registrations) as Arc<dyn RegistrationRouting>)
            .federation(Arc::clone(edge.federation))
            .entity_query(Arc::clone(entity_query))
            .transport(Arc::clone(dispatcher))
            .engine(storage.serving.engine.clone())
            .placement_lease(steps.placement_lease())
            .steps(Arc::new(steps.clone()) as Arc<dyn StepRunner>)
            .build(),
    )
}
