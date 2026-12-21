//! What a schema-contract check refuses a tenant for.

use crate::{
    schema_contract::{
        migrations_digest::{MigrationsDigest, MigrationsDigestError},
        schema_version::{SchemaVersion, SchemaVersionError},
        server_encoding::ServerEncoding,
        server_requirements::{ExtensionPresence, ExtensionVersion, ExtensionVersionError, PostgresVersion},
        versioned_extension::VersionedExtension,
    },
    tracked_extension::TrackedExtension,
};
use andromeda_persistence_failure::persistence_failure::PersistenceFailure;
use andromeda_postgresql_pool::{saturation::is_pool_saturated, schema_change_classification::classify_schema_change};

/// Why a tenant database is not the one this binary was built against.
///
/// Every mismatch class is its own variant and every variant names what was
/// expected next to what was found, because the operator's next action differs
/// per class: a digest mismatch means the fleet is running two binaries, a
/// version mismatch means a tenant is behind, and a floor shortfall means the
/// server itself must be upgraded.
#[derive(Debug, thiserror::Error)]
pub enum SchemaContractError {
    /// The contract could not be read or written.
    #[error("tenant schema contract: {0}")]
    Database(#[from] sqlx::Error),
    /// The binary embeds no tenant migration, so there is no contract to stamp.
    #[error("tenant schema contract: the embedded tenant migrator carries no migration")]
    NoMigrations,
    /// A migration version is outside the domain the stamp column declares.
    #[error("tenant schema contract: {0}")]
    SchemaVersionValue(#[from] SchemaVersionError),
    /// The stored digest is not a digest.
    #[error("tenant schema contract: {0}")]
    MigrationsDigestValue(#[from] MigrationsDigestError),
    /// A version the extension catalogue reports for a tracked extension could
    /// not be read, as while `postgis_extensions_upgrade` holds `PostGIS` at
    /// its placeholder version `ANY`.
    #[error("tenant schema contract: the {} version the catalogue reports cannot be read: {source}", .extension.catalog_name())]
    ExtensionVersionValue {
        /// The extension the version belongs to.
        extension: TrackedExtension,
        /// Why the reported text is no version.
        #[source]
        source: ExtensionVersionError,
    },
    /// The tenant holds no `schema_metadata` row: it was migrated but never
    /// stamped, which is drift rather than a state to repair silently.
    #[error(
        "tenant schema contract: the database carries no schema_metadata row; expected schema version {expected_version} and migrations digest {expected_digest}"
    )]
    Unstamped {
        /// The version this binary would have stamped.
        expected_version: SchemaVersion,
        /// The digest this binary would have stamped.
        expected_digest: MigrationsDigest,
    },
    /// The tenant is stamped with a different schema version.
    #[error("tenant schema contract: schema version mismatch, expected {expected} but found {found}")]
    SchemaVersionMismatch {
        /// The version this binary requires.
        expected: SchemaVersion,
        /// The version the tenant is stamped with.
        found: SchemaVersion,
    },
    /// The tenant is stamped with a different migration set.
    #[error("tenant schema contract: migrations digest mismatch, expected {expected} but found {found}")]
    MigrationsDigestMismatch {
        /// The digest this binary requires.
        expected: MigrationsDigest,
        /// The digest the tenant is stamped with.
        found: MigrationsDigest,
    },
    /// The server encoding is not UTF-8, so the byte bounds the migrations
    /// state measure different octets than the broker does.
    #[error("tenant schema contract: the server encoding is {found}, but the schema requires UTF8")]
    ServerEncodingNotUtf8 {
        /// The encoding the server reports.
        found: ServerEncoding,
    },
    /// The server reports an encoding name PostgreSQL does not list as a
    /// server-side character set.
    #[error("tenant schema contract: the server encoding is not a known PostgreSQL server encoding: {0}")]
    ServerEncodingUnreadable(#[source] strum::ParseError),
    /// The server is below the version the schema depends on.
    #[error("tenant schema contract: PostgreSQL {found} is below the required minimum {required}")]
    PostgresBelowMinimum {
        /// The minimum the schema depends on.
        required: PostgresVersion,
        /// What the server reports.
        found: PostgresVersion,
    },
    /// `PostGIS` is absent or below the version the schema depends on.
    #[error("tenant schema contract: PostGIS {found} is below the required minimum {required}")]
    PostGisBelowMinimum {
        /// The minimum the schema depends on.
        required: ExtensionVersion,
        /// What the extension catalogue reports.
        found: ExtensionPresence,
    },
    /// The server's installation does not ship an extension the migrations
    /// create, so no migration may run against the database.
    #[error("tenant schema contract: the server does not ship the {extension} extension the schema requires")]
    ExtensionUnavailable {
        /// The extension `pg_available_extensions` does not list.
        extension: VersionedExtension,
    },
    /// The server's installation ships an extension below the version the
    /// schema depends on, so no extension update can bring it to the floor and
    /// no migration may run against the database.
    #[error("tenant schema contract: the server ships {extension} {shipped}, below the required minimum {required}")]
    ExtensionShippedBelowMinimum {
        /// The extension.
        extension: VersionedExtension,
        /// The minimum the schema depends on.
        required: ExtensionVersion,
        /// The version `pg_available_extensions` reports as the one the
        /// installation ships.
        shipped: ExtensionVersion,
    },
    /// `TimescaleDB` is absent or below the version the schema depends on.
    #[error("tenant schema contract: TimescaleDB {found} is below the required minimum {required}")]
    TimescaleDbBelowMinimum {
        /// The minimum the schema depends on.
        required: ExtensionVersion,
        /// What the extension catalogue reports.
        found: ExtensionPresence,
    },
    /// A versioned extension is installed above the version the server's
    /// installation ships, as a server running an image older than the one
    /// that updated the database leaves it: the server lacks the library and
    /// the scripts of the installed version, so no session may load the
    /// extension and no update can reach it.
    #[error("tenant schema contract: {extension} {installed} is installed, but the server ships {shipped}; run the database image that installed {installed}")]
    ExtensionAheadOfServer {
        /// The extension.
        extension: VersionedExtension,
        /// The version `pg_extension` records for the database.
        installed: ExtensionVersion,
        /// The version the server's installation ships.
        shipped: ExtensionVersion,
    },
}

impl SchemaContractError {
    /// Whether this refusal is really a saturated connection pool rather than a
    /// schema fault.
    ///
    /// The contract read acquires a connection, and under a tight pooler that
    /// acquire can time out. Such a timeout is backpressure, not drift, so the
    /// caller sheds it as a 503 rather than refusing the tenant its schema.
    #[must_use]
    pub fn is_pool_saturation(&self) -> bool {
        match self {
            SchemaContractError::Database(error) => is_pool_saturated(error),
            SchemaContractError::NoMigrations
            | SchemaContractError::SchemaVersionValue(_)
            | SchemaContractError::MigrationsDigestValue(_)
            | SchemaContractError::ExtensionVersionValue { .. }
            | SchemaContractError::Unstamped { .. }
            | SchemaContractError::SchemaVersionMismatch { .. }
            | SchemaContractError::MigrationsDigestMismatch { .. }
            | SchemaContractError::ServerEncodingNotUtf8 { .. }
            | SchemaContractError::ServerEncodingUnreadable(_)
            | SchemaContractError::PostgresBelowMinimum { .. }
            | SchemaContractError::PostGisBelowMinimum { .. }
            | SchemaContractError::TimescaleDbBelowMinimum { .. }
            | SchemaContractError::ExtensionUnavailable { .. }
            | SchemaContractError::ExtensionShippedBelowMinimum { .. }
            | SchemaContractError::ExtensionAheadOfServer { .. } => false,
        }
    }

    /// The backend-neutral class of this refusal.
    ///
    /// A contract read or write the database could not complete is classified
    /// as a schema change: a lost connection or a saturated pool stays
    /// retryable, any other driver failure is a schema mismatch. Every other
    /// refusal is the tenant's schema or server not matching this binary.
    #[must_use]
    pub fn failure_class(&self) -> PersistenceFailure {
        match self {
            SchemaContractError::Database(error) => classify_schema_change(error),
            SchemaContractError::NoMigrations
            | SchemaContractError::SchemaVersionValue(_)
            | SchemaContractError::MigrationsDigestValue(_)
            | SchemaContractError::ExtensionVersionValue { .. }
            | SchemaContractError::Unstamped { .. }
            | SchemaContractError::SchemaVersionMismatch { .. }
            | SchemaContractError::MigrationsDigestMismatch { .. }
            | SchemaContractError::ServerEncodingNotUtf8 { .. }
            | SchemaContractError::ServerEncodingUnreadable(_)
            | SchemaContractError::PostgresBelowMinimum { .. }
            | SchemaContractError::PostGisBelowMinimum { .. }
            | SchemaContractError::TimescaleDbBelowMinimum { .. }
            | SchemaContractError::ExtensionUnavailable { .. }
            | SchemaContractError::ExtensionShippedBelowMinimum { .. }
            | SchemaContractError::ExtensionAheadOfServer { .. } => PersistenceFailure::SchemaMismatch,
        }
    }
}
