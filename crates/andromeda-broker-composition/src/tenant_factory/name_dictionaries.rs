//! The tenant's attribute and entity type name dictionary caches, opened and
//! warmed as the tenant's storage comes up.

use crate::tenant_factory::TenantFactoryConfig;
use andromeda_configuration::schema::database::name_cache::NameLoading;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName};
use andromeda_postgresql_name_dictionary::{name_cache::NameCache, name_lookup::NameLookup, schema_epoch::read_established_epoch};
use sqlx::PgPool;
use std::sync::Arc;

/// The tenant's attribute and entity type name dictionary caches, reading
/// what they miss through one of the tenant's pools.
///
/// One memory per dictionary per tenant, shared by every path that resolves an
/// attribute or type IRI: the temporal catalogue, the entity repository's read
/// path and the entity rows and projection the commit writes. The dictionaries
/// made [`NameDictionaries::through`] another pool answer from that memory too.
pub(super) struct NameDictionaries {
    /// The pool the dictionaries read what they miss through.
    pool: PgPool,
    /// The attribute name dictionary cache.
    attribute_names: Arc<NameCache<AttributeName>>,
    /// The entity type name dictionary cache.
    entity_type_names: Arc<NameCache<EntityTypeName>>,
}

impl NameDictionaries {
    /// Empty dictionary caches over `pool`, budgeted as the configuration asks.
    pub(super) fn new(pool: &PgPool, config: &TenantFactoryConfig) -> NameDictionaries {
        NameDictionaries {
            pool: pool.clone(),
            attribute_names: Arc::new(NameCache::new(pool, &config.database.name_cache)),
            entity_type_names: Arc::new(NameCache::new(pool, &config.database.name_cache)),
        }
    }

    /// The same dictionaries, reading what they miss through `pool`.
    pub(super) fn through(&self, pool: &PgPool) -> NameDictionaries {
        NameDictionaries {
            pool: pool.clone(),
            attribute_names: Arc::new(self.attribute_names.through(pool)),
            entity_type_names: Arc::new(self.entity_type_names.through(pool)),
        }
    }

    /// Warm the memory through the dictionaries' pool as the configuration
    /// asks: the schema stamp both dictionaries are checked against, then,
    /// when loading is eager, as much of each dictionary as its budget holds.
    pub(super) async fn warm(&self, config: &TenantFactoryConfig) {
        // Read the schema stamp once and hand it to both dictionaries as their
        // baseline, so a later out-of-band drop and recreate of this tenant is
        // detected as a change from a known baseline rather than adopted silently,
        // and the two caches share one catalogue read instead of each issuing its own.
        match read_established_epoch(&self.pool).await {
            Ok(epoch) => {
                self.attribute_names.adopt_epoch(epoch);
                self.entity_type_names.adopt_epoch(epoch);
            }
            Err(error) => tracing::warn!(%error, event = "name_dictionary_epoch_unestablished"),
        }
        if matches!(config.database.name_cache.loading, NameLoading::Eager) {
            if let Err(error) = self.attribute_names.preload().await {
                tracing::warn!(%error, event = "attribute_names_preload_failed");
            }
            if let Err(error) = self.entity_type_names.preload().await {
                tracing::warn!(%error, event = "entity_type_names_preload_failed");
            }
        }
    }

    /// The attribute name dictionary, as the stores hold it.
    pub(super) fn attribute_names(&self) -> Arc<dyn NameLookup<AttributeName>> {
        Arc::clone(&self.attribute_names) as Arc<dyn NameLookup<AttributeName>>
    }

    /// The entity type name dictionary, as the stores hold it.
    pub(super) fn entity_type_names(&self) -> Arc<dyn NameLookup<EntityTypeName>> {
        Arc::clone(&self.entity_type_names) as Arc<dyn NameLookup<EntityTypeName>>
    }
}
