//! Construction of one tenant's request-facing service graph.

use crate::{
    creation_admission::{batch_execution, entity_write_admission, registration_admission, temporal_write_admission},
    linked_forwarding::LinkedForwarding,
    local_entity_type::EntityStoreTypeResolver,
    query_admission::{geo_query_admission, near_distance_band, subscription_filter_admission},
    tenant_factory::{
        TenantFactoryConfig,
        assembly_invariant::AssemblyInvariant,
        error::TenantAssemblyError,
        snapshot_services::compose_snapshot_services,
        storage::TenantStorage,
        subscription_services::{DistributedSubscriptionEdge, ExpiringSubscriptions, compose_expiring_subscriptions, compose_subscription_services},
        subscription_steps::{StepTiming, SubscriptionSteps},
        tasks::TenantSignals,
        temporal_history::TemporalPorts,
    },
    tenant_services::TenantServices,
};
use andromeda_context_commit::committer::ContextCommitter;
use andromeda_context_registry::{
    service::ContextRegistryService,
    store::{context_entries::ContextEntries, context_entry_upkeep::ContextEntryUpkeep},
};
use andromeda_delivery::dispatch::TransportDispatcher;
use andromeda_entity::{
    EntityService,
    NotificationWriteConfig,
    change_notifier::{ChangeNotifier, SubscriptionMatching},
    change_sink::EntityChangeSink,
    configured_policy::filter_complexity_limits,
    discovery::EntityDiscoveryService,
    port::{attribute_history::AttributeDatasetHistory, registry_types::RegistryTypeSource, service_ports::EntityServicePorts},
    query::{EntityQueryService, remote_linked::RemoteLinkedEntitySource},
};
use andromeda_entity_map::service::EntityMapService;
use andromeda_extensions::enabled::EnabledExtensions;
use andromeda_federation::{FederationService, local_source::LocalSource};
use andromeda_http_context_registry::tenant_context_hosting::TenantContextHosting;
use andromeda_linked_retrieval::admission::TemporalJoin;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::filter::compilation::FilterAdmission;
use andromeda_posted_query::{retention::PostedQueryRetention, service::PostedQueryService};
use andromeda_registration::{
    RegistrationService,
    removal_hook::RegistrationRemovalHook,
    store::{registration_directory::RegistrationDirectory, registration_records::RegistrationRecords, registration_routing::RegistrationRouting},
};
use andromeda_retry::tokio_retry_delay::TokioRetryDelay;
use andromeda_snapshot::{
    executor::{capture_sources::SnapshotCaptureSources, preparation::SnapshotPreparation},
    status_delivery_signal::StatusDeliverySignal,
};
use andromeda_subscription_forwarding::{mapping::ForwardedSubscriptionRouter, service::SubscriptionForwardingService};
use andromeda_task_runtime::keyed_slots::KeyedSlots;
use andromeda_temporal::{
    instance_limits::TemporalInstanceLimits,
    port::{captured_history::CapturedHistory, held_version_reader::HeldVersionReader, mutator::TemporalMutator, service_ports::TemporalServicePorts},
    remote_linked::RemoteTemporalLinkedSource,
    service::TemporalService,
    service_limits::TemporalServiceLimits,
};
use andromeda_tenancy::context_source_alias::ContextSourceAliases;
use std::sync::Arc;

/// Request-facing services and the scheduled operations composed with them.
pub(super) struct ConstructedServices {
    /// The services every route of the tenant reaches.
    pub(super) tenant_services: TenantServices,
    /// The preparation the scheduled sweep drives; the Snapshot service starts
    /// the same one at create time.
    pub(super) snapshot_preparation: Arc<SnapshotPreparation>,
    /// The subscription services the expiry sweeps delete through, over the
    /// background stores.
    pub(super) expiring_subscriptions: ExpiringSubscriptions,
    /// The steps that reach the context sources with subscription copies, which
    /// the runtime ends after its tasks stop.
    pub(super) subscription_steps: SubscriptionSteps,
}

/// Broker-level collaborators handed down to every tenant's services: the atomic
/// commit implementation each write path reaches, the router outgoing forwarded
/// subscriptions traverse, the wake signal that keeps create-time and updated
/// Snapshot notifications prompt, and the slots a created Snapshot's
/// preparation starts on.
pub(super) struct TenantServiceCollaborators<'a> {
    /// The complete atomic commit implementation every write path reaches.
    pub(super) writes: &'a Arc<dyn ContextCommitter>,
    /// The router outgoing forwarded subscriptions traverse.
    pub(super) subscription_router: &'a Arc<dyn ForwardedSubscriptionRouter>,
    /// Wakes the Snapshot status-delivery drain after a create-time preparation
    /// or a metadata update enqueues notifications outside the scheduled sweep.
    pub(super) snapshot_delivery_signal: Arc<dyn StatusDeliverySignal>,
    /// The tenant's slots a created or cloned Snapshot's preparation runs on,
    /// stopped with the tenant's tasks.
    pub(super) snapshot_preparation_slots: KeyedSlots<Arc<Identifier>>,
}

/// Construct all request-facing services for one tenant.
pub(super) fn construct_services(
    config: &TenantFactoryConfig,
    storage: &TenantStorage,
    signals: &TenantSignals,
    dispatcher: &Arc<TransportDispatcher>,
    temporal_ports: &TemporalPorts,
    collaborators: TenantServiceCollaborators<'_>,
) -> Result<ConstructedServices, TenantAssemblyError> {
    let TenantServiceCollaborators {
        writes,
        subscription_router,
        snapshot_delivery_signal,
        snapshot_preparation_slots,
    } = collaborators;
    let notifier = compose_change_notifier(config, storage, signals);
    let entities = compose_entity_service(config, storage, &notifier, writes);
    // Table 5.2.40-1: the alias this tenant writes into the outgoing `Via`
    // chain identifies the tenant within this context source, so a request that
    // has traversed one tenant is not mistaken for a loop at another (clause
    // 4.3.6.4 considers each Tenant of a registered Context Source separately).
    let aliases = ContextSourceAliases::new(config.source_alias.clone());
    // Forwarding is constructed ahead of the services that join through it:
    // both the entity and the temporal join resolve an `objectType`-annotated
    // Linked Entity this broker does not hold through the same registrations.
    let forwarding = Arc::new(
        FederationService::new(
            Arc::clone(&storage.serving.registrations) as Arc<dyn RegistrationDirectory>,
            Arc::clone(&storage.serving.registrations) as Arc<dyn RegistrationRouting>,
            storage.registration_census.clone(),
            Arc::new(EntityStoreTypeResolver::new(Arc::clone(&storage.serving.entity_ports.entity_types))),
            storage.serving.engine.clone(),
            LocalSource::new(aliases, storage.tenant.clone()),
            &config.federation,
        )
        .map_err(|error| AssemblyInvariant::Federation(Box::new(error)))?,
    );
    let temporal = compose_temporal_service(config, storage, temporal_ports, &notifier, writes, &forwarding);
    let entity_query = compose_entity_query_service(config, storage, &forwarding);
    let contexts = Arc::new(ContextRegistryService::new(
        Arc::clone(&storage.serving.contexts) as Arc<dyn ContextEntries>,
        Arc::clone(&storage.serving.contexts) as Arc<dyn ContextEntryUpkeep>,
        storage.serving.engine.clone(),
    ));
    let context_hosting = TenantContextHosting::new(contexts);
    let (snapshot_preparation, snapshots) = compose_snapshot_services(
        config,
        storage,
        writes,
        SnapshotCaptureSources {
            live_target: storage.live_target.clone(),
            entity_query: Arc::clone(&entity_query),
            temporal: Arc::clone(&temporal),
            forwarding: Arc::clone(&forwarding),
        },
        snapshot_preparation_slots,
        snapshot_delivery_signal,
    );
    let edge = DistributedSubscriptionEdge::resolve(config.placement_terms.as_ref(), subscription_router, &forwarding, &storage.tenant);
    let subscription_admission = subscription_filter_admission(&config.request_limits, &config.extensions);
    let subscription_steps = SubscriptionSteps::new(StepTiming::new(
        config.request_limits.timeout.duration(),
        config.federation.config.forwarding.request_timeout(),
    ));
    let subscriptions = compose_subscription_services(storage, signals, dispatcher, edge, &entity_query, subscription_admission, &subscription_steps);
    let expiring_subscriptions = compose_expiring_subscriptions(storage, signals, subscription_admission, subscriptions.forwarding.as_ref());
    let tenant_services = TenantServices {
        live_target: storage.live_target.clone(),
        entities,
        entity_query,
        entity_discovery: Arc::new(EntityDiscoveryService::new(
            Arc::clone(&storage.serving.entity_ports.discovery),
            Arc::clone(&storage.serving.registrations) as Arc<dyn RegistryTypeSource>,
            storage.serving.engine.clone(),
        )),
        temporal,
        subscriptions: subscriptions.entity,
        context_hosting,
        csr: compose_registration_service(
            config,
            storage,
            signals,
            subscriptions.forwarding.as_ref(),
            FilterAdmission {
                complexity: filter_complexity_limits(&config.request_limits),
                language_targeting: EnabledExtensions::from(&config.extensions).language_targeting(),
            },
        ),
        csr_subscriptions: subscriptions.csource,
        forwarding,
        entity_maps: Arc::new(EntityMapService::new(Arc::clone(&storage.serving.entity_map_ports.records))),
        posted_queries: Arc::new(PostedQueryService::new(
            Arc::clone(&storage.serving.posted_query_store),
            PostedQueryRetention::from(&config.posted_query),
        )),
        subscription_forwarding: subscriptions.forwarding,
        snapshots,
    };
    Ok(ConstructedServices {
        tenant_services,
        snapshot_preparation,
        expiring_subscriptions,
        subscription_steps,
    })
}

/// Compose the one notifier every policy that changes current state raises its
/// notifications through, so a change is notified the same way whichever API
/// made it (clause 5.8.6).
///
/// A durable notification write is configured only when delivery is durable,
/// and then nothing is published: no worker reads the live queue, which would
/// otherwise fill and hold every write. With live delivery the notification
/// worker evaluates every published change itself.
fn compose_change_notifier(config: &TenantFactoryConfig, storage: &TenantStorage, signals: &TenantSignals) -> Arc<ChangeNotifier> {
    let subscription_cache = Arc::clone(&storage.subscription_cache);
    if config.notifications.delivery.is_durable() {
        return Arc::new(ChangeNotifier::new(
            None,
            SubscriptionMatching::AtCommit(NotificationWriteConfig { subscription_cache }),
        ));
    }
    let entity_change_sink = Arc::new(signals.entity.clone()) as Arc<dyn EntityChangeSink>;
    Arc::new(ChangeNotifier::new(
        Some(entity_change_sink),
        SubscriptionMatching::AtDelivery(subscription_cache),
    ))
}

/// Compose the entity policy service every write and read request enters.
///
/// The batch activity tracker is created here because the entity policy is its
/// only observer: the batch paths record on it and entity expiry consults it
/// through the same service.
fn compose_entity_service(
    config: &TenantFactoryConfig,
    storage: &TenantStorage,
    notifier: &Arc<ChangeNotifier>,
    writes: &Arc<dyn ContextCommitter>,
) -> Arc<EntityService> {
    let attribute_history = Arc::clone(&storage.serving.temporal_repo) as Arc<dyn AttributeDatasetHistory>;
    Arc::new(EntityService::new(
        EntityServicePorts {
            states: Arc::clone(&storage.serving.entity_ports.states),
            snapshots: Arc::clone(&storage.serving.entity_ports.snapshots),
            retry_delay: Arc::new(TokioRetryDelay),
            attribute_history,
            writes: Arc::clone(writes),
            deletion_outline: Arc::clone(&storage.serving.entity_ports.deletion_outline),
        },
        entity_write_admission(storage.serving.engine.clone(), &config.request_limits, &config.entity.batch),
        Arc::clone(notifier),
        batch_execution(&config.entity.batch),
    ))
}

/// Compose the temporal service the temporal API is answered from.
fn compose_temporal_service(
    config: &TenantFactoryConfig,
    storage: &TenantStorage,
    ports: &TemporalPorts,
    notifier: &Arc<ChangeNotifier>,
    writes: &Arc<dyn ContextCommitter>,
    forwarding: &Arc<FederationService>,
) -> Arc<TemporalService> {
    Arc::new(TemporalService::new(
        TemporalServicePorts {
            entity_snapshots: Arc::clone(&storage.serving.entity_ports.snapshots),
            reader: Arc::clone(&ports.reader),
            version_reader: Arc::clone(&storage.serving.temporal_repo) as Arc<dyn HeldVersionReader>,
            mutation_barrier: Arc::clone(&ports.mutation_barrier),
            mutator: Arc::clone(&storage.serving.temporal_repo) as Arc<dyn TemporalMutator>,
            captured_history: Arc::clone(&storage.serving.temporal_repo) as Arc<dyn CapturedHistory>,
            writes: Arc::clone(writes),
            retry_delay: Arc::new(TokioRetryDelay),
        },
        temporal_write_admission(storage.serving.engine.clone(), &config.request_limits),
        Arc::clone(notifier),
        TemporalServiceLimits {
            instance_limits: TemporalInstanceLimits::from(&config.temporal.query),
            // The delete-by-query extension's `TooManyResults` bound; inert
            // unless the extension is routed, which composition gates
            // separately.
            delete_by_query_max_matches: config.extensions.temporal_delete_by_query.max_matches.get(),
            // The grouped-aggregation extension's `TooManyResults` bound;
            // likewise inert unless the extension is routed.
            aggregation_grouping_max_groups: config.extensions.temporal_aggregation_grouping.max_groups.get(),
            near_band: near_distance_band(EnabledExtensions::from(&config.extensions)),
            language_targeting: EnabledExtensions::from(&config.extensions).language_targeting(),
            filter_complexity: filter_complexity_limits(&config.request_limits),
        },
        // Clause 4.5.23.1 applied to the temporal API: an annotated Linked
        // Entity whose history this broker does not record is fetched from the
        // context sources registered for it.
        Some(Arc::new(LinkedForwarding::new(Arc::clone(forwarding), storage.live_target.clone())) as Arc<dyn RemoteTemporalLinkedSource>),
        temporal_linked_retrieval(EnabledExtensions::from(&config.extensions)),
    ))
}

/// Whether the temporal operations retrieve Linked Entities: only with the
/// `temporal_linked_retrieval` extension, which conformance mode forces off.
fn temporal_linked_retrieval(enabled: EnabledExtensions) -> TemporalJoin {
    if enabled.temporal_linked_retrieval_enabled() {
        TemporalJoin::Extended
    } else {
        TemporalJoin::Spec
    }
}

/// Compose the entity query service every entity read is answered from.
fn compose_entity_query_service(config: &TenantFactoryConfig, storage: &TenantStorage, forwarding: &Arc<FederationService>) -> Arc<EntityQueryService> {
    Arc::new(
        EntityQueryService::builder()
            .retrieved_entities(Arc::clone(&storage.serving.entity_ports.retrieved_entities))
            .query_store(Arc::clone(&storage.serving.entity_ports.query))
            .engine(storage.serving.engine.clone())
            .spatial(storage.spatial.clone())
            .tenant(storage.tenant.clone())
            // Clause 4.5.23.1: an `objectType`-annotated Linked Entity this broker
            // does not store is fetched from the context sources registered for it.
            .remote_linked(Some(
                Arc::new(LinkedForwarding::new(Arc::clone(forwarding), storage.live_target.clone())) as Arc<dyn RemoteLinkedEntitySource>
            ))
            .geo_admission(geo_query_admission(&config.request_limits, &config.extensions))
            .language_targeting(EnabledExtensions::from(&config.extensions).language_targeting())
            .filter_complexity(filter_complexity_limits(&config.request_limits))
            .build(),
    )
}

/// Compose registration policy and, when subscriptions are forwarded, the
/// teardown of the copies a removed registration's source holds.
fn compose_registration_service(
    config: &TenantFactoryConfig,
    storage: &TenantStorage,
    signals: &TenantSignals,
    forwarding: Option<&Arc<SubscriptionForwardingService>>,
    filter_admission: FilterAdmission,
) -> Arc<RegistrationService> {
    let service = RegistrationService::new(
        Arc::clone(&storage.serving.registrations) as Arc<dyn RegistrationRecords>,
        Arc::clone(&storage.serving.registrations) as Arc<dyn RegistrationDirectory>,
        storage.registration_census.clone(),
        registration_admission(storage.serving.engine.clone(), &config.request_limits),
        Some(Arc::new(signals.registration.clone())),
        geo_query_admission(&config.request_limits, &config.extensions),
        filter_admission,
    );
    Arc::new(match forwarding {
        Some(forwarding) => service.with_removal_hook(Arc::clone(forwarding) as Arc<dyn RegistrationRemovalHook>),
        None => service,
    })
}
