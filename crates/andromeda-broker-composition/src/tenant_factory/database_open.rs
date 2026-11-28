//! Opening one tenant's database: its serving pool and the checks an open
//! runs before the tenant serves anything.
//!
//! The checks are the session defaults, the schema contract (migrating a schema
//! behind this binary), the stored pattern restatements, the edition probe and
//! the history storage policy. A database still holding the standing its last
//! complete open in this process left runs none of them, since each would
//! decide as it did then.

use crate::tenant_factory::{
    TenantFactoryConfig,
    assembly_invariant::AssemblyInvariant,
    error::TenantAssemblyError,
    open_record::{TenantOpenRecord, TenantOpening},
    wake_reading::WakeReading,
};
use andromeda_configuration::schema::temporal::storage::TemporalStorageConfig;
use andromeda_ngsi_ld_lexicon::tenant_database_name::TenantDatabaseName;
use andromeda_postgresql_context_store::{
    csource_registration::pattern_forms_refresh::refresh_stale_pattern_forms,
    database_defaults::{DatabaseDefaults, DefaultsReconciliation, reconcile_database_defaults},
    database_standing::read_database_standing,
    tenant_migration::{TenantSchemaState, migrate_single_tenant_db, tenant_schema_state},
};
use andromeda_postgresql_pool::pool_options::configure_pool_options;
use andromeda_postgresql_temporal_store::{columnstore_capability::ColumnstoreSupport, repo::TemporalRepository};
use andromeda_temporal::storage_policy::TemporalStoragePolicy;
use sqlx::{PgPool, postgres::PgPoolOptions};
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
    /// vouched for its standing; `None` when no fresh reading was kept.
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

/// Bring the database's session defaults into force for the serving `pool`,
/// opened under `options` against `serving_url`.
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
async fn reconcile_serving_defaults(
    pool: PgPool,
    options: PgPoolOptions,
    serving_url: &Url,
    defaults: &DatabaseDefaults,
) -> Result<PgPool, TenantAssemblyError> {
    match reconcile_database_defaults(&pool, defaults).await? {
        DefaultsReconciliation::Unchanged => Ok(pool),
        DefaultsReconciliation::Adjusted => {
            pool.close().await;
            Ok(options.connect(serving_url.as_str()).await?)
        }
    }
}

/// Open the tenant's serving pool and run every check of an open its database
/// needs.
///
/// A database still holding the standing its last complete open left needs
/// none: every check would decide as it did then. Any other runs them all:
/// the session defaults, the schema (migrated only when it is not current, so a
/// warm-schema load never opens the direct migrator connection or takes its
/// session advisory lock, which a transaction-pooling proxy would break), the
/// stored pattern restatements and the edition probe. The history storage
/// policy is the last check, run once the temporal repository exists.
pub(super) async fn open_checked_pool(
    config: &TenantFactoryConfig,
    access: &TenantDatabaseAccess<'_>,
    max_connections: u32,
) -> Result<(PgPool, TenantOpening), TenantAssemblyError> {
    let options = configure_pool_options(max_connections, config.database.acquire_timeout());
    let pool = options.clone().connect(access.serving_url.as_str()).await?; // clone: the options are still needed to reopen the pool.
    if let Some(columnstore) = verified_opening(&pool, access).await {
        return Ok((pool, TenantOpening::Verified(columnstore)));
    }
    let pool = reconcile_serving_defaults(pool, options, access.serving_url, &config.database_defaults).await?;
    bring_schema_current(&pool, access.migration_url, &config.database_defaults, config.database.acquire_timeout()).await?;
    bring_pattern_forms_current(&pool).await?;
    // Probe the edition: the TSL build converts aged chunks to the hypercore
    // columnstore, the Apache-2.0 core runs the hypertables uncompressed. The
    // reconciler enables the columnstore only where this finds one, so an
    // Apache tenant never calls a procedure its edition does not ship.
    let columnstore = ColumnstoreSupport::detect(&pool).await?;
    Ok((pool, TenantOpening::Checked(columnstore)))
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
