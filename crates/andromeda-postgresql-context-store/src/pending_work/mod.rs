//! Reading a tenant's database for the earliest instant it has work due.
//!
//! Answers the context store's part of the wake loop's probe of a dormant
//! tenant ([`obligations_readable`], [`obligation_pending_work`]), over the
//! connection the probe opens, and a resident tenant's background pacer
//! through [`context_obligations`]. A tenant no request is touching still owes
//! background work, namely durable-delivery retries, snapshot status and
//! preparation, pending side effects, temporal append intents, every
//! `expiresAt` sweep, clause-5.8.6 and clause-5.11.7 periodic notifications,
//! the clause-5.13.1 invalidation of every `"Cached"` `@context` whose
//! expiration time has passed, and the clause 5.8.1.4 copy placements no
//! answer settled, companions and copies owed an update and withdrawn copies
//! owed their deletion. The probe answers the single earliest instant any of those falls
//! due, the pacer when each falls due.

use crate::{
    error::ContextStoreError,
    pending_work::context_obligations::context_obligations,
    store_fault::persistence_failure,
    tenant_migration::{TenantSchemaState, tenant_schema_state},
};
use andromeda_ngsi_ld_lexicon::tenant_database_name::TenantDatabaseName;
use andromeda_postgresql_pool::pending_work_failure::pending_work_failure;
use andromeda_subscription_forwarding::placement_terms::PlacementTerms;
use andromeda_tenancy::pending_work::{PendingWork, PendingWorkError};
use std::time::SystemTime;

/// When each of a tenant's context store obligations next falls due.
pub mod context_obligations;
/// The queue and expiry sources of the obligations, as one statement.
mod due_sources;

/// Whether the obligations of the database behind `pool` can be read.
///
/// The schema state is read first because a provisioning commits the tenant's
/// row before it migrates the database: until the migrator stamps the
/// contract, the relations the obligation read names are missing or still
/// being created, and the read would fail or wait on the migration's locks.
///
/// # Errors
///
/// Returns [`PendingWorkError::Unmigrated`] when the schema is not at this
/// broker's contract, and the classified failure of the schema read.
pub async fn obligations_readable(pool: &sqlx::PgPool, database: &TenantDatabaseName) -> Result<(), PendingWorkError> {
    let state = tenant_schema_state(pool).await.map_err(|error| pending_work_error(error, database))?;
    readable(state, database)
}

/// The earliest obligation of the database behind `pool`, as the answer the
/// wake loop folds, reading the obligations of the distributed subscription
/// side when it places its copies under `forwarding`.
///
/// # Errors
///
/// Returns the read's failure classified as saturation, a gone database, or a
/// genuine fault.
pub async fn obligation_pending_work(
    pool: &sqlx::PgPool,
    database: &TenantDatabaseName,
    forwarding: Option<&PlacementTerms>,
) -> Result<PendingWork, PendingWorkError> {
    context_obligations(pool, forwarding)
        .await
        .map(|obligations| {
            obligations
                .earliest()
                .map_or(PendingWork::None, |due| PendingWork::DueAt(SystemTime::from(due)))
        })
        .map_err(|error| pending_work_error(error, database))
}

/// Classify a store failure the probe of `database` hit as saturation, a gone
/// database, or a genuine fault.
#[must_use]
pub fn pending_work_error(error: ContextStoreError, database: &TenantDatabaseName) -> PendingWorkError {
    match error {
        ContextStoreError::Saturated => PendingWorkError::Saturated {
            database: database.clone(), // clone: the error outlives this borrow
        },
        ContextStoreError::Database(error) => pending_work_failure(&error, database),
        error @ (ContextStoreError::SchemaContract(_)
        | ContextStoreError::UniqueViolation(_)
        | ContextStoreError::InvalidRegex(_)
        | ContextStoreError::Encoding(_)
        | ContextStoreError::Collation(_)
        | ContextStoreError::CopyField(_)
        | ContextStoreError::Render(_)
        | ContextStoreError::NameLookup(_)
        | ContextStoreError::EntityTypes(_)
        | ContextStoreError::OrdinalsExhausted
        | ContextStoreError::ContextMapper(_)
        | ContextStoreError::Migration(_)
        | ContextStoreError::SnapshotMigration(_)
        | ContextStoreError::StatementBuild(_)
        | ContextStoreError::ChangeEventRecord(_)
        | ContextStoreError::StateRecord(_)
        | ContextStoreError::OrdinalOutOfRange(_)
        | ContextStoreError::StoredRegistration(_)
        | ContextStoreError::StoredSubscription(_)
        | ContextStoreError::StoredSnapshot(_)
        | ContextStoreError::UnencodableSnapshot(_)
        | ContextStoreError::StoredEntity(_)
        | ContextStoreError::StoredEntityMap(_)
        | ContextStoreError::SubAttributeRekey(_)
        | ContextStoreError::StoredTenantStatus(_)
        | ContextStoreError::CatalogueIdentityGeneration(_)
        | ContextStoreError::Invariant(_)
        | ContextStoreError::DatabaseUrlUnnamed) => PendingWorkError::ProbeFailed {
            database: database.clone(), // clone: the error outlives this borrow
            cause: persistence_failure(&error),
        },
    }
}

/// Whether the probe may read obligations from a database whose schema is in
/// `state`: only a schema at this broker's contract holds the relations it
/// reads.
fn readable(state: TenantSchemaState, database: &TenantDatabaseName) -> Result<(), PendingWorkError> {
    match state {
        TenantSchemaState::Current => Ok(()),
        TenantSchemaState::NeedsMigration => Err(PendingWorkError::Unmigrated {
            database: database.clone(), // clone: the error outlives this borrow
        }),
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        error::ContextStoreError,
        pending_work::{pending_work_error, readable},
        tenant_migration::TenantSchemaState,
    };
    use andromeda_ngsi_ld_lexicon::tenant_database_name::TenantDatabaseName;
    use andromeda_postgresql_pool::fake_database_error::FakeDatabaseError;
    use andromeda_tenancy::pending_work::PendingWorkError;

    #[test]
    fn a_tenant_whose_migrations_are_running_is_not_read_for_obligations() {
        let database = TenantDatabaseName::from("andromeda_tenant_migrating".to_string());
        assert!(matches!(
            readable(TenantSchemaState::NeedsMigration, &database),
            Err(PendingWorkError::Unmigrated { .. })
        ));
        assert!(readable(TenantSchemaState::Current, &database).is_ok());
    }

    #[test]
    fn a_schema_state_read_failure_is_classified_like_the_obligation_read() {
        let database = TenantDatabaseName::from("andromeda_tenant_acme".to_string());
        assert!(matches!(
            pending_work_error(ContextStoreError::Saturated, &database),
            PendingWorkError::Saturated { .. }
        ));
        assert!(matches!(
            pending_work_error(
                ContextStoreError::Database(FakeDatabaseError::new("no database", "3D000").into_sqlx()),
                &database
            ),
            PendingWorkError::DatabaseGone { .. }
        ));
        assert!(matches!(
            pending_work_error(ContextStoreError::DatabaseUrlUnnamed, &database),
            PendingWorkError::ProbeFailed { .. }
        ));
    }
}
