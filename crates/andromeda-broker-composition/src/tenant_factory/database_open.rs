//! Opening one tenant's database: its pools and the checks an open runs
//! before the tenant serves anything.
//!
//! The checks run on the background pool, which the runtime's background work
//! keeps using; the serving pool opens no connection until a request reaches
//! for one, so it starts under whatever the checks brought into force.
//!
//! The checks are the session defaults, the schema contract (migrating a schema
//! behind this binary), the stored pattern restatements, the edition probe,
//! the sub-attribute equality keys a migration listed and the history storage
//! policy. A database still holding the standing its last complete open in
//! this process left runs none of them, since each would decide as it did
//! then.

use crate::tenant_factory::{
    TenantFactoryConfig,
    assembly_invariant::AssemblyInvariant,
    background_pool::open_background_pool,
    error::TenantAssemblyError,
    open_record::{TenantOpenRecord, TenantOpening},
    wake_reading::WakeReading,
};
use andromeda_configuration::schema::temporal::storage::TemporalStorageConfig;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, tenant_database_name::TenantDatabaseName};
use andromeda_postgresql_context_store::{
    csource_registration::pattern_forms_refresh::refresh_stale_pattern_forms,
    current_attribute::sub_attribute_rekey::rekey_listed_sub_attributes,
    database_defaults::{DatabaseDefaults, DefaultsReconciliation, reconcile_database_defaults},
    database_standing::read_database_standing,
    tenant_migration::{TenantSchemaState, migrate_single_tenant_db, tenant_schema_state},
};
use andromeda_postgresql_name_dictionary::name_lookup::NameLookup;
use andromeda_postgresql_pool::pool_options::configure_pool_options;
use andromeda_postgresql_temporal_store::{columnstore_capability::ColumnstoreSupport, repo::TemporalRepository};
use andromeda_temporal::storage_policy::TemporalStoragePolicy;
use sqlx::PgPool;
use std::time::Duration;
use url::Url;

/// Migrate a tenant whose schema is behind this binary.
///
/// The migration that stamps a tenant's contract brings every Snapshot branch
/// schema through the same migrations first, so a current contract covers the
/// whole database and only a tenant behind it opens the direct connection.
async fn bring_schema_current(pool: &PgPool, migration_url: &Url, defaults: &DatabaseDefaults, acquire_timeout: Duration) -> Result<(), TenantAssemblyError> {
    match tenant_schema_state(pool).await? {
        TenantSchemaState::Current => {}
        TenantSchemaState::NeedsMigration => migrate_single_tenant_db(migration_url, defaults, acquire_timeout).await?,
    }
    Ok(())
}

/// Where one tenant's database is reached, and the record its open is checked
/// against.
pub(super) struct TenantDatabaseAccess<'a> {
    /// The database's name.
    pub(super) name: &'a TenantDatabaseName,
    /// The request-path URL serving runs over, the pooler when one is
    /// configured.
    pub(super) serving_url: &'a Url,
    /// The straight-to-PostgreSQL URL a migration runs over. Never a pooler:
    /// the migrator holds a session advisory lock.
    pub(super) migration_url: &'a Url,
    /// The complete opens this process recorded, whose standing lets an open
    /// skip its checks.
    pub(super) open_record: &'a TenantOpenRecord,
    /// What a wake probe read of the database a moment ago, after the record
    /// vouched for its standing, with the probe's pool when it kept it open;
    /// `None` when no fresh reading was kept.
    pub(super) reading: Option<&'a WakeReading>,
}

/// The columnstore support the last complete open of the database detected,
/// when the database still holds the standing that open left; `None` when the
/// standing differs or cannot be read, as on a database not yet migrated, so
/// every check runs. A fresh wake reading answers without a read.
async fn verified_opening(pool: &PgPool, access: &TenantDatabaseAccess<'_>) -> Option<ColumnstoreSupport> {
    if let Some(reading) = access.reading {
        return Some(reading.columnstore);
    }
    match read_database_standing(pool).await {
        Ok(standing) => access.open_record.verified(access.name, &standing),
        Err(error) => {
            tracing::debug!(error = %error, event = "tenant_open_standing_unread", "every open check runs");
            None
        }
    }
}

/// Bring the database's session defaults into force for the background
/// `pool`, opened against `url` within `connect_timeout`.
///
/// A tenant database receives its defaults over a direct connection when it
/// is provisioned or migrated, before any pooled session reaches it. They are
/// reconciled here too, over the pool itself, which works through a pooler as
/// well, so a configuration change reaches a database whose schema is already
/// current. When they had to be written, the pool's own sessions started under
/// the values they replaced, so the pool is closed and opened again before it
/// serves anything. Behind a transaction pooler that reopening reaches only
/// new server sessions: the pooler's existing ones keep the old values until
/// it replaces them.
async fn reconcile_session_defaults(pool: PgPool, url: &Url, connect_timeout: Duration, defaults: &DatabaseDefaults) -> Result<PgPool, TenantAssemblyError> {
    match reconcile_database_defaults(&pool, defaults).await? {
        DefaultsReconciliation::Unchanged => Ok(pool),
        DefaultsReconciliation::Adjusted => {
            pool.close().await;
            Ok(open_background_pool(url, connect_timeout).await?)
        }
    }
}

/// Open the tenant's background pool, or adopt the one the wake probe's
/// reading kept open, and run every check of an open its database needs on it.
///
/// A database still holding the standing its last complete open left needs
/// none: every check would decide as it did then. Any other runs them all:
/// the session defaults, the schema (migrated only when it is not current, so a
/// warm-schema load never opens the direct migrator connection or takes its
/// session advisory lock, which a transaction-pooling proxy would break), the
/// stored pattern restatements and the edition probe. The history storage
/// policy is the last check, run once the temporal repository exists.
pub(super) async fn open_checked_background_pool(
    config: &TenantFactoryConfig,
    access: &TenantDatabaseAccess<'_>,
) -> Result<(PgPool, TenantOpening), TenantAssemblyError> {
    let connect_timeout = config.database.acquire_timeout();
    let pool = match access.reading.and_then(WakeReading::background_pool) {
        Some(adopted) => adopted.clone(),
        None => open_background_pool(access.serving_url, connect_timeout).await?,
    };
    if let Some(columnstore) = verified_opening(&pool, access).await {
        return Ok((pool, TenantOpening::Verified(columnstore)));
    }
    let pool = reconcile_session_defaults(pool, access.serving_url, connect_timeout, &config.database_defaults).await?;
    bring_schema_current(&pool, access.migration_url, &config.database_defaults, config.database.acquire_timeout()).await?;
    bring_pattern_forms_current(&pool).await?;
    // Probe the edition: the TSL build converts aged chunks to the hypercore
    // columnstore, the Apache-2.0 core runs the hypertables uncompressed. The
    // reconciler enables the columnstore only where this finds one, so an
    // Apache tenant never calls a procedure its edition does not ship.
    let columnstore = ColumnstoreSupport::detect(&pool).await?;
    Ok((pool, TenantOpening::Checked(columnstore)))
}

/// The tenant's serving pool of `max_connections` over `serving_url`, which
/// opens no connection until a request reaches for one.
///
/// # Errors
///
/// Returns [`TenantAssemblyError::Database`] when `serving_url` is no
/// PostgreSQL connection URL.
pub(super) fn lazy_serving_pool(config: &TenantFactoryConfig, serving_url: &Url, max_connections: u32) -> Result<PgPool, TenantAssemblyError> {
    Ok(configure_pool_options(max_connections, config.database.acquire_timeout()).connect_lazy(serving_url.as_str())?)
}

/// Render again the stored restatements of registered identifier patterns an
/// older rendering produced.
///
/// Runs before any request is served: discovery and forwarding evaluate the
/// stored restatements, which must be the ones this build renders.
async fn bring_pattern_forms_current(pool: &PgPool) -> Result<(), TenantAssemblyError> {
    let refreshed = refresh_stale_pattern_forms(pool).await?;
    if refreshed > 0 {
        tracing::info!(
            refreshed,
            event = "registration_pattern_forms_refreshed",
            "registered idPattern restatements rendered again"
        );
    }
    Ok(())
}

/// Write again the sub-attribute equality keys of the rows a migration listed,
/// `entity_type_names` naming the `valueType` keys their trees hold.
///
/// Runs once the name dictionaries exist and before any request is served: a
/// keyed `q` page reads the keys, which must be the ones this build computes.
pub(super) async fn rekey_listed_sub_attribute_rows(pool: &PgPool, entity_type_names: &dyn NameLookup<EntityTypeName>) -> Result<(), TenantAssemblyError> {
    let rekeyed = rekey_listed_sub_attributes(pool, entity_type_names).await?;
    if rekeyed > 0 {
        tracing::info!(
            rekeyed,
            event = "sub_attribute_keys_rekeyed",
            "listed sub-attribute equality keys written again"
        );
    }
    Ok(())
}

/// Bring the temporal hypertables to the storage policy `temporal` describes.
///
/// The migrations declare the default chunk interval and nothing about the
/// columnstore; the columnstore, its lag and an operator's chunk override are
/// applied here, after migration and before any history is written through the
/// tenant's repository.
///
/// # Errors
///
/// Returns [`TenantAssemblyError`] when the configuration names no valid
/// policy or the reconciliation fails.
pub(super) async fn reconcile_temporal_storage(temporal_repo: &TemporalRepository, storage: &TemporalStorageConfig) -> Result<(), TenantAssemblyError> {
    let policy = TemporalStoragePolicy::try_from(storage).map_err(AssemblyInvariant::from)?;
    let outcome = temporal_repo.reconcile_storage_policy(&policy).await?;
    if !outcome.is_unchanged() {
        tracing::info!(outcome = ?outcome, event = "temporal_storage_policy_reconciled");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::tenant_factory::{
        TenantFactoryConfig,
        background_pool::background_pool_options,
        database_open::{TenantDatabaseAccess, lazy_serving_pool, open_checked_background_pool},
        obligation_source::DueObligations,
        open_record::{TenantOpenRecord, TenantOpening},
        wake_reading::WakeReading,
    };
    use andromeda_configuration::{broker_config::BrokerConfig, schema::database::connection::PostgresConnection};
    use andromeda_ngsi_ld_lexicon::{context_source_alias::ContextSourceAlias, tenant_database_name::TenantDatabaseName};
    use andromeda_postgresql_context_store::tenant_extension_versions::PostgresTenantExtensionVersions;
    use andromeda_postgresql_temporal_store::columnstore_capability::ColumnstoreSupport;
    use sqlx::PgPool;
    use std::sync::Arc;
    use url::Url;
    use url_macro::url;

    /// The factory's configuration over a server no test reaches.
    fn config() -> TenantFactoryConfig {
        TenantFactoryConfig::new(
            &BrokerConfig::new(PostgresConnection::new(url!("postgres://andromeda@unreachable.invalid:5432/andromeda"))),
            ContextSourceAlias::new("broker.example.com").expect("a valid alias"),
        )
    }

    /// A pool over `url` that never connects.
    fn unconnected(url: &Url) -> PgPool {
        background_pool_options().connect_lazy(url.as_str()).expect("a lazy pool")
    }

    /// The wake probe's open pool is the build's background pool: the open
    /// takes the reading's verdict and opens no connection of its own.
    #[tokio::test]
    async fn a_build_adopts_the_pool_a_fresh_wake_reading_kept_open() {
        let serving_url = url!("postgres://andromeda@unreachable.invalid:5432/andromeda_tenant_acme");
        let kept = unconnected(&serving_url);
        let reading = WakeReading::finished_now(ColumnstoreSupport::Absent, DueObligations::default(), Some(kept.clone()));
        let record = TenantOpenRecord::new(Arc::new(PostgresTenantExtensionVersions::new(unconnected(&serving_url))));
        let access = TenantDatabaseAccess {
            name: &TenantDatabaseName::from("andromeda_tenant_acme".to_owned()),
            serving_url: &serving_url,
            migration_url: &serving_url,
            open_record: &record,
            reading: Some(&reading),
        };

        let (pool, opening) = open_checked_background_pool(&config(), &access)
            .await
            .expect("the reading vouches for the open");

        pretty_assertions::assert_eq!(opening, TenantOpening::Verified(ColumnstoreSupport::Absent));
        pretty_assertions::assert_eq!(pool.options().get_max_connections(), 1);
        pool.close().await;
        assert!(kept.is_closed(), "the background pool is the very pool the reading kept");
    }

    /// The serving pool keeps its size and opens nothing until a request
    /// reaches for a connection.
    #[tokio::test]
    async fn the_serving_pool_opens_no_connection_until_a_request_reaches_for_one() {
        let serving_url = url!("postgres://andromeda@unreachable.invalid:5432/andromeda_tenant_acme");

        let pool = lazy_serving_pool(&config(), &serving_url, 4).expect("a serving pool");

        pretty_assertions::assert_eq!(pool.options().get_max_connections(), 4);
        pretty_assertions::assert_eq!(pool.size(), 0);
    }
}
