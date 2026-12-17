//! The broker's temporal store, opened on a rehearsal's connection as a tenant
//! the broker opens reaches history through it.

use crate::fixtures::test_error::UpgradeTestError;
use andromeda_configuration::schema::database::{name_cache::NameCacheConfig, write_reserve::WriteReserve};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName};
use andromeda_postgresql_name_dictionary::{name_cache::NameCache, schema_epoch::SchemaEpoch};
use andromeda_postgresql_pool::pool_share::PoolShare;
use andromeda_postgresql_temporal_store::{columnstore_capability::ColumnstoreSupport, repo::TemporalRepository};
use sqlx::PgPool;
use std::sync::Arc;

/// The temporal store a tenant opened on `pool` reaches history through, with
/// the columnstore support the server's edition carries.
pub(crate) async fn temporal_store(pool: &PgPool) -> Result<TemporalRepository, UpgradeTestError> {
    let columnstore = ColumnstoreSupport::detect(pool).await?;
    let epoch = Arc::new(SchemaEpoch::new());
    Ok(TemporalRepository::new(
        pool,
        PoolShare::of_reads(pool, WriteReserve::DEFAULT),
        Arc::new(NameCache::<AttributeName>::new(pool, &NameCacheConfig::default(), &epoch)),
        Arc::new(NameCache::<EntityTypeName>::new(pool, &NameCacheConfig::default(), &epoch)),
        columnstore,
    ))
}
