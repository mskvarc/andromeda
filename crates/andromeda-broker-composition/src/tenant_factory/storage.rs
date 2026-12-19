//! Initialization of one tenant's database-backed storage graph.

use crate::{
    context_hit_flush::ContextHitFlush,
    tenant_factory::{
        TenantFactoryConfig,
        database_open::{TenantDatabaseAccess, lazy_serving_pool, open_checked_background_pool, reconcile_temporal_storage, rekey_listed_sub_attribute_rows},
        error::TenantAssemblyError,
        name_dictionaries::NameDictionaries,
        open_record::TenantOpening,
        snapshot_subscriptions::load_snapshot_subscriptions,
        spatial::compose_spatial,
        tenant_stores::{StoredContexts, TenantStores},
    },
};
use andromeda_context_registry::hit_store::ContextHitStore;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::{port::spatial_catch_up_signal::SpatialCatchUpSignal, spatial_acceleration::SpatialAcceleration};
use andromeda_extensions::enabled::EnabledExtensions;
use andromeda_http_context_registry::hosted_context_reference::TenantHostedContexts;
use andromeda_jsonld::{configured_engine::build_engine, context_cache::ContextCache, engine::processor::JsonLdEngine};
use andromeda_postgresql_context_store::{
    context_space::resolve_live_target,
    current_attribute::sub_attribute_rekey::TreeNames,
    jsonld_context::repo::JsonLdContextRepository,
};
use andromeda_postgresql_pool::{planned_sessions::PlannedSessions, pool_share::PoolShare};
use andromeda_registration::registration_census::RegistrationCensus;
use andromeda_subscription::cache::SubscriptionCache;
use andromeda_tenancy::tenant_ref::TenantRef;
use std::sync::Arc;
use url::Url;

/// Validated repositories, indexes, and storage workers for one tenant.
pub(super) struct TenantStorage {
    /// The tenant this storage graph was opened, migrated and warmed for.
    pub(super) tenant: TenantRef,
    /// The sessions the serving read share runs its statements planned once
    /// per connection and serially on, beside the serving pool; `None` behind
    /// a transaction-pooling proxy or when the planned session share makes no
    /// whole session.
    pub(super) planned_sessions: Option<PlannedSessions>,
    /// How the database's open went, which the factory records once the
    /// runtime is built.
    pub(super) opening: TenantOpening,
    /// The tenant's live context-space target, as opposed to a Snapshot branch.
    pub(super) live_target: ContextTarget,
    /// Clause 5.13.3.5 hit accounting, when the engine attached a counter:
    /// flushed by a supervised scheduled task and drained by the runtime's
    /// teardown, both through the background stores.
    pub(super) hit_flush: Option<Arc<ContextHitFlush>>,
    /// How many registrations the tenant holds, shared by the registration
    /// service, the expiry sweep and forwarding.
    pub(super) registration_census: RegistrationCensus,
    /// Entity Subscriptions the change notifier matches committed changes against.
    pub(super) subscription_cache: Arc<SubscriptionCache>,
    /// Whether the build loaded the live Subscriptions into the cache.
    pub(super) subscription_cache_built: BuiltCache,
    /// Which spatial index, if any, the tenant's geo queries are narrowed
    /// through, seeded from the store.
    pub(super) spatial: SpatialAcceleration,
    /// The stores request serving reaches the database through, over the
    /// serving pool.
    pub(super) serving: TenantStores,
    /// The stores the build's reads and every background pass reach the
    /// database through, over the background pool.
    pub(super) background: TenantStores,
}

/// How the build left the subscription cache.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum BuiltCache {
    /// It holds the live Subscriptions the build read.
    Loaded,
    /// The build's read failed, so it holds none of them.
    Unloaded,
}

/// The sessions a tenant reached straight at PostgreSQL runs its statements
/// planned once per connection and serially on, the part
/// `database.planned_sessions_percent` takes of what its read share admits.
/// Behind a transaction-pooling proxy, which keeps no setting a session opened
/// with, and for a share of no whole session, there are none.
fn generic_serial_sessions(config: &TenantFactoryConfig, serving_url: &Url, reads: &PoolShare) -> Result<Option<PlannedSessions>, TenantAssemblyError> {
    let sessions = config.database.planned_sessions_percent.sessions(reads.admitted());
    if config.database.is_pooled() || sessions == 0 {
        return Ok(None);
    }
    Ok(Some(PlannedSessions::generic_serial(serving_url, sessions, config.database.acquire_timeout())?))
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
/// transaction-pooling proxy would break. Both pools then run over its serving
/// URL, which is the pooler when one is configured. The two URLs name the same
/// database and are identical when no pooler is configured. Every read of the
/// open runs on the background pool, so a build opens no serving connection.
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
    let (background_pool, opening) = open_checked_background_pool(config, access).await?;
    let serving_pool = lazy_serving_pool(config, access.serving_url, max_connections)?;
    let serving_names = NameDictionaries::new(&serving_pool, config);
    let background_names = serving_names.through(&background_pool);
    background_names.warm(config).await;
    let reserve = config.database.write_reserve_percent;
    let serving_contexts = Arc::new(JsonLdContextRepository::new(&serving_pool));
    let serving_engine = tenant_engine(config, &serving_contexts)?;
    let background_contexts = Arc::new(JsonLdContextRepository::new(&background_pool));
    // One engine's memory: a context background work resolves is held for
    // requests, and the reverse, while each reads what it misses through its
    // own pool.
    let background_engine = serving_engine.through(Arc::clone(&background_contexts) as Arc<dyn ContextCache>);
    // Only requests run their statements planned once per connection and
    // serially on planned sessions. Background work sets their planning in a
    // transaction on its one connection, so a woken load opens no connection
    // beside it.
    let serving_reads = PoolShare::of_reads(&serving_pool, reserve);
    let planned_sessions = generic_serial_sessions(config, access.serving_url, &serving_reads)?;
    let serving_reads = match &planned_sessions {
        Some(sessions) => serving_reads.with_planned_sessions(sessions.clone()),
        None => serving_reads,
    };
    let serving = TenantStores::over(
        &serving_pool,
        &serving_names,
        serving_reads,
        reserve,
        opening.columnstore(),
        StoredContexts {
            repository: serving_contexts,
            engine: serving_engine,
        },
    );
    let background = TenantStores::over(
        &background_pool,
        &background_names,
        PoolShare::of_reads(&background_pool, reserve),
        reserve,
        opening.columnstore(),
        StoredContexts {
            repository: background_contexts,
            engine: background_engine,
        },
    );
    match opening {
        TenantOpening::Verified(_) => {}
        TenantOpening::Checked(_) => {
            let (attribute_names, entity_type_names) = (background_names.attribute_names(), background_names.entity_type_names());
            let names = TreeNames {
                attribute_names: attribute_names.as_ref(),
                entity_type_names: entity_type_names.as_ref(),
            };
            rekey_listed_sub_attribute_rows(&background_pool, names).await?;
            reconcile_temporal_storage(&background.temporal_repo, &config.temporal.storage).await?;
        }
    }
    let live_target = resolve_live_target();
    let hit_flush = serving.engine.hit_counter().map(|hit_counter| {
        Arc::new(ContextHitFlush::new(
            hit_counter,
            Arc::clone(&background.contexts) as Arc<dyn ContextHitStore>,
            config.jsonld.cache.hit_flush_interval.duration(),
        ))
    });
    let registration_census = RegistrationCensus::new(background.registrations.held_registrations().await?);
    let stored_filter_matching = EnabledExtensions::from(&config.extensions).language_targeting().matching();
    let subscription_cache = Arc::new(SubscriptionCache::new(tenant.clone(), stored_filter_matching));
    let subscription_repository = background.subscription_repository();
    let subscription_cache_built = match subscription_cache.reload(&live_target, &subscription_repository).await {
        Ok(()) => BuiltCache::Loaded,
        Err(error) => {
            tracing::error!(%error, "failed to load subscription cache");
            BuiltCache::Unloaded
        }
    };
    load_snapshot_subscriptions(&subscription_cache, background.snapshot_ports.records.as_ref(), &subscription_repository).await;
    let spatial = compose_spatial(
        config.entity.spatial_index.consistency,
        &serving.entity_ports.spatial_snapshots,
        &background.entity_ports.spatial_snapshots,
        tenant,
        spatial_catch_up,
    )?;
    Ok(TenantStorage {
        tenant: tenant.clone(),
        planned_sessions,
        opening,
        live_target,
        hit_flush,
        registration_census,
        subscription_cache,
        subscription_cache_built,
        spatial,
        serving,
        background,
    })
}
