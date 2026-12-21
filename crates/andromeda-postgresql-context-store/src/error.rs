//! Error types for the context store crate.

use crate::{
    csource_registration::stored_registration_error::StoredRegistrationError,
    current_attribute::sub_attribute_rekey::SubAttributeRekeyError,
    entity::{stored_entity_error::StoredEntityError, types_present::EntityTypesMissing},
    entity_map::mapper::StoredEntityMapError,
    entity_state_record::state_record::StateRecordError,
    jsonld_context::mapper::ContextMapperError,
    lockstep_migration::snapshot_migration_error::SnapshotMigrationError,
    pending_side_effects::change_event_record::ChangeEventRecordError,
    schema_contract::error::SchemaContractError,
    snapshot::{stored_snapshot_error::StoredSnapshotError, unencodable_snapshot_error::UnencodableSnapshotError},
    store_invariant::StoreInvariant,
    subscription_store::stored_subscription_error::StoredSubscriptionError,
};
use andromeda_context_commit::write_ordinal::WriteOrdinalOutOfRange;
use andromeda_persistence_failure::persistence_failure::PersistenceFailure;
use andromeda_postgresql_collation::provisioned_collations::CollationProvisioningError;
use andromeda_postgresql_encoding::{copy::CopyFieldError, ewkb::EwkbError};
use andromeda_postgresql_name_dictionary::name_lookup::NameLookupError;
use andromeda_postgresql_pool::{
    persistence_classification::classify,
    saturation::is_pool_saturated,
    schema_change_classification::classify_migration,
    sql_state::SqlState,
    transaction_rollback::is_transaction_rolled_back,
};
use andromeda_postgresql_query::error::RenderError;
use andromeda_postgresql_stored_values::registry::UnknownCompactCode;
use sea_query::error::Error as SeaQueryError;
use sqlx::migrate::MigrateError;

/// Errors from the PostgreSQL context store.
///
/// `UniqueViolation` and `InvalidRegex` carry the PG error code directly, apart from the generic `Database` bucket, so the policy layer can map them to the correct HTTP status without re-inspecting the driver error.
#[derive(Debug, thiserror::Error)]
pub enum ContextStoreError {
    /// A database operation failed.
    #[error("context store: {0}")]
    Database(sqlx::Error),
    /// EWKB geometry encoding failed.
    #[error("context store encoding: {0}")]
    Encoding(#[from] EwkbError),
    /// An ICU collation a clause-4.23 ordering named could not be created.
    #[error("context store collation: {0}")]
    Collation(#[from] CollationProvisioningError),
    /// A value could not be staged as a binary COPY field: it is longer than
    /// the format's 32-bit field prefix can announce, or it does not
    /// serialise.
    #[error("context store COPY field: {0}")]
    CopyField(#[from] CopyFieldError),
    /// A `23505` unique-violation raised by the database.
    #[error("context store unique violation: {0}")]
    UniqueViolation(sqlx::Error),
    /// A `2201B` invalid-regular-expression raised by the database.
    #[error("context store regex: {0}")]
    InvalidRegex(sqlx::Error),
    /// A connection could not be acquired from the pool within its acquire
    /// deadline. The pool is at capacity, not broken: the request is shed as
    /// backpressure and can be retried unchanged, so policy answers it 503 with
    /// `Retry-After` rather than 500.
    #[error("context store connection pool saturated")]
    Saturated,
    /// A SQL statement could not be rendered from the compiled query.
    #[error("context store render: {0}")]
    Render(#[from] RenderError),
    /// A name dictionary resolution failed, which includes a resolution
    /// refused for taking the tenant's dictionary past its bound. A saturated
    /// dictionary pool never lands here: it is [`ContextStoreError::Saturated`].
    #[error("context store name lookup: {0}")]
    NameLookup(NameLookupError),
    /// An entity write carried no type, which clause 4.5.1 forbids and the
    /// `entities` table refuses.
    #[error("context store entity types: {0}")]
    EntityTypes(#[from] EntityTypesMissing),
    /// The ordinal ceiling refused an attribute instance row: the ordinals an
    /// Entity's relative writes left reached 2^30, and only a write restating
    /// every row at its written position brings them back down.
    #[error("context store ordinals exhausted: an entity's attribute instance ordinals reached their ceiling")]
    OrdinalsExhausted,
    /// A JSON-LD context row contained an invalid domain value.
    #[error("context store JSON-LD context row: {0}")]
    ContextMapper(#[from] ContextMapperError),
    /// A database migration failed.
    #[error("context store migration: {0}")]
    Migration(#[from] MigrateError),
    /// A tenant database is not the schema this binary was built against.
    #[error("context store schema contract: {0}")]
    SchemaContract(#[from] SchemaContractError),
    /// A Snapshot branch schema could not follow the tenant's migrations.
    ///
    /// Boxed: the failure names its Snapshot branch beside the migration
    /// failure, the widest member of this error, and inlining it would enlarge
    /// every result of the store. The [`From`] impl below keeps `?` ergonomic.
    #[error("context store snapshot migration: {0}")]
    SnapshotMigration(Box<SnapshotMigrationError>),
    /// A statement could not be assembled, which a column/value arity mismatch
    /// between a builder's column list and its rows is the only cause of.
    #[error("context store statement could not be built: {0}")]
    StatementBuild(#[from] SeaQueryError),
    /// An owed change has no `pending_change_event` record under the keys its
    /// commit resolved.
    #[error("context store change event record: {0}")]
    ChangeEventRecord(#[from] ChangeEventRecordError),
    /// A committed Entity state has no `entity_state_record` under the keys
    /// its commit resolved.
    #[error("context store state record: {0}")]
    StateRecord(#[from] StateRecordError),
    /// A write ordinal is past the `INTEGER` column that stores it.
    #[error("context store write ordinal: {0}")]
    OrdinalOutOfRange(#[from] WriteOrdinalOutOfRange),
    /// A stored context source registration no longer reads back.
    #[error("context store registration row: {0}")]
    StoredRegistration(#[from] StoredRegistrationError),
    /// A stored subscription no longer reads back.
    #[error("context store subscription row: {0}")]
    StoredSubscription(#[from] StoredSubscriptionError),
    /// A stored Snapshot control record no longer reads back.
    #[error("context store snapshot row: {0}")]
    StoredSnapshot(#[from] StoredSnapshotError),
    /// A Snapshot document the store built does not serialize to JSON.
    #[error("context store snapshot document: {0}")]
    UnencodableSnapshot(#[from] UnencodableSnapshotError),
    /// A stored Entity row or census ledger no longer reads back.
    #[error("context store entity row: {0}")]
    StoredEntity(#[from] StoredEntityError),
    /// A stored Entity Map no longer reads back.
    #[error("context store entity map row: {0}")]
    StoredEntityMap(#[from] StoredEntityMapError),
    /// A row listed for its sub-attribute equality keys to be written again
    /// cannot be re-keyed.
    #[error("context store sub-attribute re-key: {0}")]
    SubAttributeRekey(#[from] SubAttributeRekeyError),
    /// A tenant registry row stores a status number no tenant standing is
    /// persisted as.
    #[error("context store tenant status: {0}")]
    StoredTenantStatus(#[source] UnknownCompactCode),
    /// The catalogue reports an identity generation PostgreSQL does not define,
    /// so the Snapshot clone cannot tell how to copy the column.
    #[error("context store catalogue identity generation: {0}")]
    CatalogueIdentityGeneration(#[source] strum::ParseError),
    /// A contract between two parts of the store, or an identifier it minted,
    /// was broken.
    #[error("context store invariant: {0}")]
    Invariant(#[from] StoreInvariant),
    /// The configured database URL carries no path segment, so it names no
    /// database.
    #[error("context store database URL names no database")]
    DatabaseUrlUnnamed,
}

impl From<sqlx::Error> for ContextStoreError {
    fn from(error: sqlx::Error) -> ContextStoreError {
        if is_pool_saturated(&error) {
            return ContextStoreError::Saturated;
        }
        let state = SqlState::of(&error);
        if state == Some(SqlState::UniqueViolation) {
            return ContextStoreError::UniqueViolation(error);
        }
        if state == Some(SqlState::InvalidRegularExpression) {
            return ContextStoreError::InvalidRegex(error);
        }
        ContextStoreError::Database(error)
    }
}

/// Box the Snapshot migration failure, keeping `?` ergonomic while the
/// store's results stay small. Written by hand because no derive boxes:
/// `thiserror`'s `#[from]` on a boxed field converts from the box, not from
/// the error inside it.
impl From<SnapshotMigrationError> for ContextStoreError {
    fn from(error: SnapshotMigrationError) -> ContextStoreError {
        ContextStoreError::SnapshotMigration(Box::new(error))
    }
}

// Written by hand because the variant depends on the error's content: a
// dictionary lookup that timed out acquiring a connection is the same
// backpressure as any other statement of this store, so it joins
// `Saturated` and every consumer that sheds saturation as a 503 sees it.
impl From<NameLookupError> for ContextStoreError {
    fn from(error: NameLookupError) -> ContextStoreError {
        match error {
            NameLookupError::Saturated => ContextStoreError::Saturated,
            NameLookupError::Statement(_)
            | NameLookupError::StatementBuild(_)
            | NameLookupError::StoredAttributeName(_)
            | NameLookupError::StoredEntityTypeName(_) => ContextStoreError::NameLookup(error),
        }
    }
}

impl ContextStoreError {
    /// The backend-neutral class of this failure, for a port that cannot name
    /// this adapter's error.
    #[must_use]
    pub fn failure_class(&self) -> PersistenceFailure {
        if self.is_pool_saturation() {
            return PersistenceFailure::Saturated;
        }
        match self {
            ContextStoreError::Database(error) | ContextStoreError::InvalidRegex(error) => classify(error),
            ContextStoreError::NameLookup(error) => error.failure_class(),
            ContextStoreError::SubAttributeRekey(error) => error.failure_class(),
            ContextStoreError::UniqueViolation(_) | ContextStoreError::EntityTypes(EntityTypesMissing::Rejected(_)) => PersistenceFailure::ConstraintViolated,
            ContextStoreError::Collation(_) => PersistenceFailure::StatementRejected,
            ContextStoreError::Encoding(_)
            | ContextStoreError::CopyField(_)
            | ContextStoreError::ChangeEventRecord(_)
            | ContextStoreError::StateRecord(_)
            | ContextStoreError::OrdinalOutOfRange(_)
            | ContextStoreError::UnencodableSnapshot(_) => PersistenceFailure::Unencodable,
            ContextStoreError::Render(_) | ContextStoreError::StatementBuild(_) => PersistenceFailure::StatementUnbuildable,
            ContextStoreError::Migration(error) => classify_migration(error),
            ContextStoreError::SchemaContract(error) => error.failure_class(),
            ContextStoreError::SnapshotMigration(error) => error.failure_class(),
            ContextStoreError::Saturated => PersistenceFailure::Saturated,
            ContextStoreError::ContextMapper(_)
            | ContextStoreError::StoredRegistration(_)
            | ContextStoreError::StoredSubscription(_)
            | ContextStoreError::StoredSnapshot(_)
            | ContextStoreError::StoredEntity(_)
            | ContextStoreError::StoredEntityMap(_)
            | ContextStoreError::StoredTenantStatus(_)
            | ContextStoreError::CatalogueIdentityGeneration(_) => PersistenceFailure::Undecodable,
            ContextStoreError::EntityTypes(EntityTypesMissing::ConstraintViolated)
            | ContextStoreError::OrdinalsExhausted
            | ContextStoreError::Invariant(_)
            | ContextStoreError::DatabaseUrlUnnamed => PersistenceFailure::ContractBroken,
        }
    }

    /// Whether this failure is a saturated connection pool anywhere in a cold
    /// build's error tree, rather than a genuine fault.
    ///
    /// A pool-acquire timeout can surface as [`ContextStoreError::Saturated`], as
    /// a raw [`ContextStoreError::Database`], or wrapped inside the schema-contract
    /// read a cold load runs before serving. All are backpressure the caller sheds
    /// as a 503 with `Retry-After`, so a cold build that times out acquiring a
    /// connection at any of these points is classified the same way.
    #[must_use]
    pub fn is_pool_saturation(&self) -> bool {
        match self {
            ContextStoreError::Saturated => true,
            ContextStoreError::Database(error) => is_pool_saturated(error),
            ContextStoreError::SchemaContract(error) => error.is_pool_saturation(),
            ContextStoreError::UniqueViolation(_)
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
            | ContextStoreError::SubAttributeRekey(_)
            | ContextStoreError::StoredEntityMap(_)
            | ContextStoreError::StoredTenantStatus(_)
            | ContextStoreError::CatalogueIdentityGeneration(_)
            | ContextStoreError::Invariant(_)
            | ContextStoreError::DatabaseUrlUnnamed => false,
        }
    }

    /// Whether this failure is a transient transaction rollback (a deadlock or
    /// a serialization failure) that re-running the transaction can clear.
    ///
    /// A Snapshot branch-schema `DROP ... CASCADE` can deadlock against the
    /// notification delivery worker draining that branch; PostgreSQL rolls the
    /// victim transaction back whole, so the caller retries it from a fresh
    /// transaction rather than surfacing a 500.
    #[must_use]
    pub fn is_transaction_rolled_back(&self) -> bool {
        match self {
            ContextStoreError::Database(error) => is_transaction_rolled_back(error),
            ContextStoreError::SchemaContract(_)
            | ContextStoreError::Saturated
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
            | ContextStoreError::SubAttributeRekey(_)
            | ContextStoreError::StoredEntityMap(_)
            | ContextStoreError::StoredTenantStatus(_)
            | ContextStoreError::CatalogueIdentityGeneration(_)
            | ContextStoreError::Invariant(_)
            | ContextStoreError::DatabaseUrlUnnamed => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        entity::types_present::EntityTypesMissing,
        error::ContextStoreError,
        schema_contract::{error::SchemaContractError, migrations_digest::MigrationsDigest},
    };
    use andromeda_ngsi_ld_lexicon::identifier::IdentifierParseError;
    use andromeda_persistence_failure::persistence_failure::PersistenceFailure;
    use andromeda_postgresql_name_dictionary::name_lookup::NameLookupError;
    use andromeda_postgresql_pool::{fake_database_error::FakeDatabaseError, persistence_classification::classify};
    use sqlx::migrate::MigrateError;
    use std::io::{Error as IoError, ErrorKind};

    #[test]
    fn a_unique_violation_becomes_the_unique_violation_variant() {
        let error = ContextStoreError::from(FakeDatabaseError::new("duplicate key", "23505").into_sqlx());
        assert!(matches!(error, ContextStoreError::UniqueViolation(_)));
        pretty_assertions::assert_eq!(error.failure_class(), PersistenceFailure::ConstraintViolated);
    }

    /// The write path names every typeless entity before a statement runs,
    /// so the check constraint refusing an anonymous row is a broken contract,
    /// while a named refusal stays the constraint violation it is.
    #[test]
    fn an_anonymous_entity_types_violation_is_a_broken_contract() -> Result<(), IdentifierParseError> {
        pretty_assertions::assert_eq!(
            ContextStoreError::from(EntityTypesMissing::ConstraintViolated).failure_class(),
            PersistenceFailure::ContractBroken
        );
        let named = EntityTypesMissing::Rejected("urn:ngsi-ld:Building:1".parse()?);
        pretty_assertions::assert_eq!(ContextStoreError::from(named).failure_class(), PersistenceFailure::ConstraintViolated);
        Ok(())
    }

    /// Clause 4.9 of ETSI GS CIM 009 v1.9.1: a `RegExp` the database cannot
    /// compile is a rejected statement. The temporal store classifies the
    /// same SQLSTATE through the same pool function.
    #[test]
    fn an_invalid_regular_expression_is_a_rejected_statement_exactly_as_the_pool_classifies_it() {
        let driver_error = || FakeDatabaseError::new("invalid regular expression", "2201B").into_sqlx();
        let error = ContextStoreError::from(driver_error());
        assert!(matches!(error, ContextStoreError::InvalidRegex(_)));
        pretty_assertions::assert_eq!(error.failure_class(), classify(&driver_error()));
        pretty_assertions::assert_eq!(error.failure_class(), PersistenceFailure::StatementRejected);
    }

    #[test]
    fn a_pool_timeout_becomes_store_saturated() {
        assert!(matches!(ContextStoreError::from(sqlx::Error::PoolTimedOut), ContextStoreError::Saturated));
    }

    #[test]
    fn a_saturated_name_dictionary_becomes_store_saturated() {
        // The name-dictionary lookup a query runs before its statement acquires
        // its own connection; running out of connections there is the same
        // backpressure as on the query itself, not a persistence fault.
        let saturated = ContextStoreError::from(NameLookupError::from(sqlx::Error::PoolTimedOut));
        assert!(matches!(saturated, ContextStoreError::Saturated));
        let failed = ContextStoreError::from(NameLookupError::from(sqlx::Error::RowNotFound));
        assert!(matches!(failed, ContextStoreError::NameLookup(NameLookupError::Statement(_))));
    }

    #[test]
    fn other_database_failures_are_not_saturation() {
        assert!(matches!(ContextStoreError::from(sqlx::Error::RowNotFound), ContextStoreError::Database(_)));
        assert!(matches!(ContextStoreError::from(sqlx::Error::PoolClosed), ContextStoreError::Database(_)));
    }

    #[test]
    fn a_cold_build_pool_timeout_is_saturation() {
        // A pool-acquire timeout inside the cold-load schema-contract read arrives
        // wrapped, not as the flat `Saturated` variant; it must still classify as
        // saturation so the cold build is shed as a 503 rather than a 500.
        let wrapped = ContextStoreError::SchemaContract(SchemaContractError::Database(sqlx::Error::PoolTimedOut));
        assert!(wrapped.is_pool_saturation());
        assert!(ContextStoreError::Saturated.is_pool_saturation());
        let drift = ContextStoreError::SchemaContract(SchemaContractError::NoMigrations);
        assert!(!drift.is_pool_saturation());
        assert!(!ContextStoreError::Database(sqlx::Error::RowNotFound).is_pool_saturation());
    }

    #[test]
    fn a_non_contention_failure_is_not_a_transaction_rollback() {
        // A row absence, a saturated pool and a schema drift are not deadlocks, so
        // the branch-reaping retry does not fire for them.
        assert!(!ContextStoreError::Database(sqlx::Error::RowNotFound).is_transaction_rolled_back());
        assert!(!ContextStoreError::Saturated.is_transaction_rolled_back());
        let drift = ContextStoreError::SchemaContract(SchemaContractError::NoMigrations);
        assert!(!drift.is_transaction_rolled_back());
    }

    /// A connection the server reset mid-statement.
    fn connection_reset() -> sqlx::Error {
        sqlx::Error::Io(IoError::from(ErrorKind::ConnectionReset))
    }

    /// Each migration runs in one transaction with its ledger row, so a lost
    /// connection rolls it back whole and the next run resumes it: the store
    /// was unreachable, which ETSI GS CIM 009 v1.9.1 clause 5.5.6 answers 503.
    #[test]
    fn a_migration_interrupted_by_a_lost_connection_is_an_unreachable_store() {
        let interrupted = ContextStoreError::Migration(MigrateError::ExecuteMigration(connection_reset(), 30));
        pretty_assertions::assert_eq!(interrupted.failure_class(), PersistenceFailure::Unavailable);
        let contract_read = ContextStoreError::SchemaContract(SchemaContractError::Database(connection_reset()));
        pretty_assertions::assert_eq!(contract_read.failure_class(), PersistenceFailure::Unavailable);
    }

    #[test]
    fn a_migration_or_contract_drift_stays_a_schema_mismatch() {
        pretty_assertions::assert_eq!(
            ContextStoreError::Migration(MigrateError::VersionMismatch(30)).failure_class(),
            PersistenceFailure::SchemaMismatch
        );
        let digest_drift = ContextStoreError::SchemaContract(SchemaContractError::MigrationsDigestMismatch {
            expected: MigrationsDigest::of_records([(30, "tenant", b"create".as_slice())]),
            found: MigrationsDigest::of_records([]),
        });
        pretty_assertions::assert_eq!(digest_drift.failure_class(), PersistenceFailure::SchemaMismatch);
        let undefined_relation =
            ContextStoreError::SchemaContract(SchemaContractError::Database(FakeDatabaseError::new("undefined table", "42P01").into_sqlx()));
        pretty_assertions::assert_eq!(undefined_relation.failure_class(), PersistenceFailure::SchemaMismatch);
    }
}
