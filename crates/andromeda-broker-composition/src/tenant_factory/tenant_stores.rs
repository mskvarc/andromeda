//! The stores one tenant reaches its database through over one of its pools.
//!
//! A tenant runtime holds two sets: one over the serving pool, which request
//! serving uses, and one over the background pool, which the build's reads and
//! every background pass use. The two hold no memory of their own beyond the
//! pool: what both must share (the name dictionaries, the JSON-LD engine's
//! caches, the subscription cache, the spatial index) is shared by handle, so
//! a store of either set sees what the other's work brought into memory.

use crate::tenant_factory::name_dictionaries::NameDictionaries;
use andromeda_configuration::schema::database::write_reserve::WriteReserve;
use andromeda_entity::port::{
    deletion_outline::DeletionOutlineReader,
    discovery::EntityDiscoveryStore,
    entity_snapshot_reader::EntitySnapshotReader,
    entity_state_reader::EntityStateReader,
    entity_system_times_reader::EntitySystemTimesReader,
    entity_types::EntityTypeReader,
    expiry::EntityExpirySource,
    query::EntityQueryStore,
    retrieved_entity_reader::RetrievedEntityReader,
    spatial_snapshot::EntitySpatialSnapshotSource,
};
use andromeda_entity_map::store::{entity_map_records::EntityMapRecords, expired_entity_maps::ExpiredEntityMaps};
use andromeda_jsonld::engine::processor::JsonLdEngine;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName};
use andromeda_posted_query::store::PostedQueryStore;
use andromeda_postgresql_context_store::{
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
use andromeda_postgresql_pool::pool_share::PoolShare;
use andromeda_postgresql_temporal_store::{columnstore_capability::ColumnstoreSupport, repo::TemporalRepository};
use andromeda_snapshot::store::{preparation_jobs::PreparationJobs, snapshot_lifetime::SnapshotLifetime, snapshot_records::SnapshotRecords};
use sqlx::PgPool;
use std::sync::Arc;

/// One tenant's stores over one of its pools.
pub(super) struct TenantStores {
    /// The pool every store of the set runs on.
    pub(super) pool: PgPool,
    /// The share of the pool every write that advances the context source
    /// change clock begins its transaction on, shared by the registration
    /// store and every context source subscription repository of the set.
    pub(super) clock_writers: PoolShare,
    /// The tenant's attribute name dictionary, reading what it misses
    /// through the pool.
    pub(super) attribute_names: Arc<dyn NameLookup<AttributeName>>,
    /// The tenant's entity type name dictionary, reading what it misses
    /// through the pool.
    pub(super) entity_type_names: Arc<dyn NameLookup<EntityTypeName>>,
    /// Attribute history store, shared by the temporal and entity paths.
    pub(super) temporal_repo: Arc<TemporalRepository>,
    /// Capabilities of the tenant's entity repository.
    pub(super) entity_ports: EntityStoragePorts,
    /// Context Source Registration store, which also answers the types and
    /// attributes the registrations advertise.
    pub(super) registrations: Arc<PostgresRegistrationStore>,
    /// Capabilities of the tenant's Entity Map repository.
    pub(super) entity_map_ports: EntityMapStoragePorts,
    /// The paged queries sent by POST the tenant holds for their page links.
    pub(super) posted_query_store: Arc<dyn PostedQueryStore>,
    /// Capabilities of the tenant's Snapshot repository.
    pub(super) snapshot_ports: SnapshotStoragePorts,
    /// The tenant's stored `@context`s, their hit counts and cache entries.
    pub(super) contexts: Arc<JsonLdContextRepository>,
    /// The tenant's JSON-LD engine, reading the stored and cached `@context`s
    /// it does not hold in memory through `contexts`.
    pub(super) engine: JsonLdEngine,
}

/// The tenant's stored `@context`s over one pool, and the engine that
/// resolves through them.
pub(super) struct StoredContexts {
    /// The stored `@context`s, their hit counts and cache entries.
    pub(super) repository: Arc<JsonLdContextRepository>,
    /// The engine reading what it does not hold in memory through
    /// `repository`.
    pub(super) engine: JsonLdEngine,
}

impl TenantStores {
    /// The tenant's stores over `pool`, naming through `names`, read requests
    /// held to `reads`, the share of `pool` that `reserve` leaves them, on an
    /// edition of `columnstore` support, resolving `@context`s through
    /// `contexts` over the same pool.
    ///
    /// One read share serves the whole set, so entity and temporal reads
    /// together hold no more of the pool than the write reserve leaves them,
    /// and the registration lookups take its planned sessions too.
    pub(super) fn over(
        pool: &PgPool,
        names: &NameDictionaries,
        reads: PoolShare,
        reserve: WriteReserve,
        columnstore: ColumnstoreSupport,
        contexts: StoredContexts,
    ) -> TenantStores {
        let attribute_names = names.attribute_names();
        let entity_type_names = names.entity_type_names();
        // Writes queued on the change clock's row lock each hold a connection, so
        // together they hold no more of the pool than the write reserve keeps.
        let clock_writers = PoolShare::of_reserve(pool, reserve);
        let temporal_repo = Arc::new(TemporalRepository::new(
            pool,
            reads.clone(),
            Arc::clone(&attribute_names),
            Arc::clone(&entity_type_names),
            columnstore,
        ));
        let registrations = Arc::new(PostgresRegistrationStore::new(
            pool,
            reads.clone(),
            clock_writers.clone(),
            Arc::clone(&attribute_names),
            Arc::clone(&entity_type_names),
        ));
        let entity_repository = Arc::new(EntityRepository::new(pool, reads, Arc::clone(&attribute_names), Arc::clone(&entity_type_names)));
        TenantStores {
            pool: pool.clone(),
            registrations,
            clock_writers,
            attribute_names,
            entity_type_names,
            temporal_repo,
            entity_ports: EntityStoragePorts::of(&entity_repository),
            entity_map_ports: EntityMapStoragePorts::of(&Arc::new(EntityMapRepository::new(pool))),
            posted_query_store: Arc::new(PostedQueryRepository::new(pool)),
            snapshot_ports: SnapshotStoragePorts::of(&Arc::new(SnapshotRepository::new(pool))),
            contexts: contexts.repository,
            engine: contexts.engine,
        }
    }

    /// A context source subscription repository over the pool, whose writes
    /// that advance the change clock draw on the set's one clock-writer share
    /// beside the registration store's.
    pub(super) fn csource_subscription_repository(&self) -> CsourceSubscriptionRepository {
        CsourceSubscriptionRepository::new(&self.pool, self.clock_writers.clone(), Arc::clone(&self.attribute_names))
    }

    /// An entity subscription repository over the pool.
    pub(super) fn subscription_repository(&self) -> SubscriptionRepository {
        SubscriptionRepository::new(&self.pool, Arc::clone(&self.attribute_names))
    }
}

/// Focused capabilities supplied by the tenant's entity repository.
pub(super) struct EntityStoragePorts {
    /// One stored state, read for a merge, an untyped geometry check and a
    /// change notification.
    pub(super) states: Arc<dyn EntityStateReader>,
    /// Stored states with the version token optimistic writes commit against.
    pub(super) snapshots: Arc<dyn EntitySnapshotReader>,
    /// Stored states with their system times, for a retrieval and the Linked
    /// Entities a query follows.
    pub(super) retrieved_entities: Arc<dyn RetrievedEntityReader>,
    /// Entity-level system times alone, for the periodic notification payload.
    pub(super) system_times: Arc<dyn EntitySystemTimesReader>,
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

impl EntityStoragePorts {
    /// Every capability of `repository`.
    fn of(repository: &Arc<EntityRepository>) -> EntityStoragePorts {
        EntityStoragePorts {
            states: Arc::clone(repository) as Arc<dyn EntityStateReader>,
            snapshots: Arc::clone(repository) as Arc<dyn EntitySnapshotReader>,
            retrieved_entities: Arc::clone(repository) as Arc<dyn RetrievedEntityReader>,
            system_times: Arc::clone(repository) as Arc<dyn EntitySystemTimesReader>,
            query: Arc::clone(repository) as Arc<dyn EntityQueryStore>,
            discovery: Arc::clone(repository) as Arc<dyn EntityDiscoveryStore>,
            expiry: Arc::clone(repository) as Arc<dyn EntityExpirySource>,
            spatial_snapshots: Arc::clone(repository) as Arc<dyn EntitySpatialSnapshotSource>,
            deletion_outline: Arc::clone(repository) as Arc<dyn DeletionOutlineReader>,
            entity_types: Arc::clone(repository) as Arc<dyn EntityTypeReader>,
        }
    }
}

/// Focused capabilities supplied by the tenant's Entity Map repository.
pub(super) struct EntityMapStoragePorts {
    /// Entity Maps stored, and the live ones read, changed and removed.
    pub(super) records: Arc<dyn EntityMapRecords>,
    /// The Entity Maps past their `expiresAt`, for the expiry sweep.
    pub(super) expired: Arc<dyn ExpiredEntityMaps>,
}

impl EntityMapStoragePorts {
    /// Every capability of `repository`.
    fn of(repository: &Arc<EntityMapRepository>) -> EntityMapStoragePorts {
        EntityMapStoragePorts {
            records: Arc::clone(repository) as Arc<dyn EntityMapRecords>,
            expired: Arc::clone(repository) as Arc<dyn ExpiredEntityMaps>,
        }
    }
}

/// Focused capabilities supplied by the tenant's Snapshot repository.
pub(super) struct SnapshotStoragePorts {
    /// Snapshot control records, and the branches they publish.
    pub(super) records: Arc<dyn SnapshotRecords>,
    /// Preparation claims, carried out of `preparing`.
    pub(super) preparation_jobs: Arc<dyn PreparationJobs>,
    /// Expiry, purges and the tenant quotas.
    pub(super) lifetime: Arc<dyn SnapshotLifetime>,
}

impl SnapshotStoragePorts {
    /// Every capability of `repository`.
    fn of(repository: &Arc<SnapshotRepository>) -> SnapshotStoragePorts {
        SnapshotStoragePorts {
            records: Arc::clone(repository) as Arc<dyn SnapshotRecords>,
            preparation_jobs: Arc::clone(repository) as Arc<dyn PreparationJobs>,
            lifetime: Arc::clone(repository) as Arc<dyn SnapshotLifetime>,
        }
    }
}
