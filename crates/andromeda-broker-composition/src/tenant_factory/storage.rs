//! Initialization of one tenant's database-backed storage graph.

use crate::{
    context_hit_flush::ContextHitFlush,
    tenant_factory::{
        TenantFactoryConfig,
        database_open::{TenantDatabaseAccess, open_checked_pool, reconcile_temporal_storage},
        error::TenantAssemblyError,
        name_dictionaries::name_dictionaries,
        open_record::TenantOpening,
        snapshot_subscriptions::load_snapshot_subscriptions,
        spatial::compose_spatial,
    },
};
use andromeda_context_registry::{cached_context_invalidation::CachedContextInvalidation, hit_store::ContextHitStore};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::{
    port::{
        deletion_outline::DeletionOutlineReader,
        discovery::EntityDiscoveryStore,
        entity_types::EntityTypeReader,
        expiry::EntityExpirySource,
        query::EntityQueryStore,
        reader::EntityReader,
        registry_types::RegistryTypeSource,
        spatial_catch_up_signal::SpatialCatchUpSignal,
        spatial_snapshot::EntitySpatialSnapshotSource,
    },
    spatial_acceleration::SpatialAcceleration,
};
use andromeda_entity_map::store::EntityMapStore;
use andromeda_extensions::enabled::EnabledExtensions;
use andromeda_http_context_registry::hosted_context_reference::TenantHostedContexts;
use andromeda_jsonld::{configured_engine::build_engine, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName};
use andromeda_posted_query::store::PostedQueryStore;
use andromeda_postgresql_context_store::{
    context_space::resolve_live_target,
    csource_registration::registration_store::PostgresRegistrationStore,
    csource_subscription::repo::CsourceSubscriptionRepository,
    entity::repo::EntityRepository,
    entity_map::repo::EntityMapRepository,
    jsonld_context::repo::JsonLdContextRepository,
    posted_query::repo::PostedQueryRepository,
    snapshot::repo::SnapshotRepository,
    subscription::repo::SubscriptionRepository,
};
use andromeda_postgresql_name_dictionary::name_lookup::NameLookup;
use andromeda_postgresql_pool::{planned_sessions::PlannedSessions, pool_share::PoolShare};
use andromeda_postgresql_temporal_store::repo::TemporalRepository;
use andromeda_registration::{registration_census::RegistrationCensus, store::RegistrationStore};
use andromeda_snapshot::store::SnapshotStore;
use andromeda_subscription::cache::SubscriptionCache;
use andromeda_tenancy::tenant_ref::TenantRef;
use sqlx::PgPool;
use std::sync::Arc;
use url::Url;

/// Validated repositories, indexes, and storage workers for one tenant.
pub(super) struct TenantStorage {
    /// The tenant this storage graph was opened, migrated and warmed for.
    pub(super) tenant: TenantRef,
    /// The tenant's serving pool, opened against its migrated schema.
    pub(super) pool: PgPool,
    /// The sessions the read share runs generic gated statements on, beside
    /// the serving pool; `None` behind a transaction-pooling proxy or when the
    /// planned session share makes no whole session.
    pub(super) planned_sessions: Option<PlannedSessions>,
    /// How the database's open went, which the factory records once the
    /// runtime is built.
    pub(super) opening: TenantOpening,
    /// The share of the serving pool every write that advances the context
    /// source change clock begins its transaction on, shared by the
    /// registration store and every context source subscription repository.
    pub(super) clock_writers: PoolShare,
    /// The tenant's live context-space target, as opposed to a Snapshot branch.
    pub(super) live_target: ContextTarget,
    /// The tenant's JSON-LD engine; every service holds a clone of the handle.
    pub(super) engine: JsonLdEngine,
    /// Clause 5.13.3.5 hit accounting, when the engine attached a counter:
    /// flushed by a supervised scheduled task and drained by the runtime's
    /// teardown.
    pub(super) hit_flush: Option<Arc<ContextHitFlush>>,
    /// The clause 5.13.1 invalidation port, driven by a supervised scheduled task.
    pub(super) cached_context_invalidation: Arc<dyn CachedContextInvalidation>,
    /// The tenant's one attribute name dictionary cache.
    pub(super) attribute_names: Arc<dyn NameLookup<AttributeName>>,
    /// The tenant's one entity type name dictionary cache.
    pub(super) entity_type_names: Arc<dyn NameLookup<EntityTypeName>>,
    /// Attribute history store, shared by the temporal and entity services.
    pub(super) temporal_repo: Arc<TemporalRepository>,
    /// Capabilities of the tenant's entity repository.
    pub(super) entity_ports: EntityStoragePorts,
    /// Context Source Registration store.
    pub(super) registration_store: Arc<dyn RegistrationStore>,
    /// How many registrations the tenant holds, shared by the registration
    /// service, the expiry sweep and forwarding.
    pub(super) registration_census: RegistrationCensus,
    /// Types and attributes the registrations advertise, for discovery to union
    /// with the local store.
    pub(super) registry_type_source: Arc<dyn RegistryTypeSource>,
    /// Entity Map store, shared by request handling and the expiry sweep.
    pub(super) entity_map_store: Arc<dyn EntityMapStore>,
    /// The paged queries sent by POST the tenant holds for their page links,
    /// shared by request handling and the expiry sweep.
    pub(super) posted_query_store: Arc<dyn PostedQueryStore>,
    /// Snapshot control records and their lifecycle state.
    pub(super) snapshot_store: Arc<dyn SnapshotStore>,
    /// Entity Subscriptions the change notifier matches committed changes against.
    pub(super) subscription_cache: Arc<SubscriptionCache>,
    /// Which spatial index, if any, the tenant's geo queries are narrowed
    /// through, seeded from the store.
    pub(super) spatial: SpatialAcceleration,
}

impl TenantStorage {
    /// A context source subscription repository over the tenant's pool, whose
    /// writes that advance the change clock draw on the tenant's one
    /// clock-writer share beside the registration store's.
    pub(super) fn csource_subscription_repository(&self) -> CsourceSubscriptionRepository {
        CsourceSubscriptionRepository::new(&self.pool, self.clock_writers.clone(), Arc::clone(&self.attribute_names))
    }
}

/// Focused capabilities supplied by the tenant's entity repository.
pub(super) struct EntityStoragePorts {
    /// Entity states and the snapshots optimistic writes check against.
    pub(super) reader: Arc<dyn EntityReader>,
    /// Paged entity query, shared by request handling and notification evaluation.
    pub(super) query: Arc<dyn EntityQueryStore>,
    /// What the existing entities carry, for clause 5.7 discovery.
    pub(super) discovery: Arc<dyn EntityDiscoveryStore>,
    /// Candidates for the entity expiry sweep.
    pub(super) expiry: Arc<dyn EntityExpirySource>,
    /// Entity locations read to seed and rebuild the in-memory spatial index.
    pub(super) spatial_snapshots: Arc<dyn EntitySpatialSnapshotSource>,
    /// The reads that let a deletion skip the payload it removes.
    pub(super) deletion_outline: Arc<dyn DeletionOutlineReader>,
    /// A local entity's stored types, read without decoding its payload.
    pub(super) entity_types: Arc<dyn EntityTypeReader>,
}

/// The sessions a tenant reached straight at PostgreSQL runs its generic
/// gated statements on, the part `database.planned_sessions_percent` takes of
/// what its read share admits. Behind a transaction-pooling proxy, which keeps
/// no setting a session opened with, and for a share of no whole session,
/// there are none.
fn generic_gated_sessions(config: &TenantFactoryConfig, serving_url: &Url, reads: &PoolShare) -> Result<Option<PlannedSessions>, TenantAssemblyError> {
    let sessions = config.database.planned_sessions_percent.sessions(reads.admitted());
    if config.database.is_pooled() || sessions == 0 {
        return Ok(None);
    }
    Ok(Some(PlannedSessions::generic_gated_branches(
        serving_url,
        sessions,
        config.database.acquire_timeout(),
    )?))
}

/// The tenant's JSON-LD engine, recognising the tenant's own stored contexts.
///
/// Clause 5.13.1: a reference to one of this tenant's own stored contexts is
/// resolved from its storage, never fetched over HTTP from this broker.
fn tenant_engine(config: &TenantFactoryConfig, context_repo: &Arc<JsonLdContextRepository>) -> Result<JsonLdEngine, TenantAssemblyError> {
    let recognizer = Arc::new(TenantHostedContexts::new(config.public_url.clone()));
    Ok(build_engine(&config.jsonld, Arc::clone(context_repo), recognizer)?)
}

/// Open, check, and warm every storage component for a tenant.
///
/// The database is migrated over the access's migration URL, which reaches
/// PostgreSQL directly, because the migrator holds a session advisory lock a
/// transaction-pooling proxy would break. Serving then runs over its serving
/// URL, which is the pooler when one is configured. The two URLs name the same
/// database and are identical when no pooler is configured.
///
/// `spatial_catch_up` is what a `watermark` spatial index wakes its
/// background catch-up through.
pub(super) async fn initialize_storage(
    config: &TenantFactoryConfig,
    access: &TenantDatabaseAccess<'_>,
    tenant: &TenantRef,
    spatial_catch_up: Arc<dyn SpatialCatchUpSignal>,
) -> Result<TenantStorage, TenantAssemblyError> {
    let max_connections = match tenant {
        TenantRef::UnnamedDefault => config.tenancy.default_tenant.max_connections.get(),
        // Through a pooler a named tenant's serving pool holds only a couple of
        // client connections, since the pooler does the real backend pooling, so a
        // working set larger than the runtime cache cannot churn the host's
        // sockets into ephemeral-port exhaustion. Direct, it is the real backend
        // pool and takes the tenancy-configured size.
        TenantRef::Named(_) => config.database.named_serving_max_connections(config.tenancy.databases.max_connections.get()),
    };
    let (pool, opening) = open_checked_pool(config, access, max_connections).await?;
    let live_target = resolve_live_target();
    let context_repo = Arc::new(JsonLdContextRepository::new(&pool));
    let engine = tenant_engine(config, &context_repo)?;
    let hit_flush = engine.hit_counter().map(|hit_counter| {
        Arc::new(ContextHitFlush::new(
            hit_counter,
            Arc::clone(&context_repo) as Arc<dyn ContextHitStore>,
            config.jsonld.cache.hit_flush_interval.duration(),
        ))
    });
    // Clause 5.13.1: "Implementations shall periodically invalidate the "Cached"
    // @contexts." The obligation is the broker's and not the resolver's, so the
    // pass runs unconditionally as a supervised scheduled task registered from
    // this port, whether or not a hit counter was attached.
    let cached_context_invalidation = Arc::clone(&context_repo) as Arc<dyn CachedContextInvalidation>;
    let (attribute_names, entity_type_names) = name_dictionaries(&pool, config).await;
    // One share for the tenant, so entity and temporal read requests together
    // hold no more of the pool than the write reserve leaves them.
    let reads = PoolShare::of_reads(&pool, config.database.write_reserve_percent);
    let planned_sessions = generic_gated_sessions(config, access.serving_url, &reads)?;
    let reads = match &planned_sessions {
        Some(sessions) => reads.with_planned_sessions(sessions.clone()),
        None => reads,
    };
    // Writes queued on the change clock's row lock each hold a connection, so
    // together they hold no more of the pool than the write reserve keeps.
    let clock_writers = PoolShare::of_reserve(&pool, config.database.write_reserve_percent);
    let temporal_repo = Arc::new(TemporalRepository::new(
        &pool,
        reads.clone(),
        Arc::clone(&attribute_names),
        Arc::clone(&entity_type_names),
        opening.columnstore(),
    ));
    match opening {
        TenantOpening::Verified(_) => {}
        TenantOpening::Checked(_) => reconcile_temporal_storage(&temporal_repo, &config.temporal.storage).await?,
    }
    let entity_repository = Arc::new(EntityRepository::new(
        &pool,
        reads,
        Arc::clone(&attribute_names),
        Arc::clone(&entity_type_names),
    ));
    let entity_ports = EntityStoragePorts {
        reader: Arc::clone(&entity_repository) as Arc<dyn EntityReader>,
        query: Arc::clone(&entity_repository) as Arc<dyn EntityQueryStore>,
        discovery: Arc::clone(&entity_repository) as Arc<dyn EntityDiscoveryStore>,
        expiry: Arc::clone(&entity_repository) as Arc<dyn EntityExpirySource>,
        spatial_snapshots: Arc::clone(&entity_repository) as Arc<dyn EntitySpatialSnapshotSource>,
        deletion_outline: Arc::clone(&entity_repository) as Arc<dyn DeletionOutlineReader>,
        entity_types: entity_repository as Arc<dyn EntityTypeReader>,
    };
    let registration_repository = Arc::new(PostgresRegistrationStore::new(&pool, clock_writers.clone(), Arc::clone(&attribute_names)));
    let registration_census = RegistrationCensus::new(registration_repository.held_registrations().await?);
    let registry_type_source = Arc::clone(&registration_repository) as Arc<dyn RegistryTypeSource>;
    let registration_store = registration_repository as Arc<dyn RegistrationStore>;
    let entity_map_store = Arc::new(EntityMapRepository::new(&pool)) as Arc<dyn EntityMapStore>;
    let posted_query_store = Arc::new(PostedQueryRepository::new(&pool)) as Arc<dyn PostedQueryStore>;
    let snapshot_store = Arc::new(SnapshotRepository::new(&pool)) as Arc<dyn SnapshotStore>;
    let stored_filter_matching = EnabledExtensions::from(&config.extensions).language_targeting().matching();
    let subscription_cache = Arc::new(SubscriptionCache::new(tenant.clone(), stored_filter_matching));
    let subscription_repository = SubscriptionRepository::new(&pool, Arc::clone(&attribute_names));
    if let Err(error) = subscription_cache.reload(&live_target, &subscription_repository).await {
        tracing::error!(%error, "failed to load subscription cache");
    }
    load_snapshot_subscriptions(&subscription_cache, snapshot_store.as_ref(), &subscription_repository).await;
    let spatial = compose_spatial(
        config.entity.spatial_index.consistency,
        &entity_ports.spatial_snapshots,
        tenant,
        spatial_catch_up,
    )?;
    Ok(TenantStorage {
        tenant: tenant.clone(),
        pool,
        planned_sessions,
        opening,
        clock_writers,
        live_target,
        engine,
        hit_flush,
        cached_context_invalidation,
        attribute_names,
        entity_type_names,
        temporal_repo,
        entity_ports,
        registration_store,
        registration_census,
        registry_type_source,
        entity_map_store,
        posted_query_store,
        snapshot_store,
        subscription_cache,
        spatial,
    })
}
