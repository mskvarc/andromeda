//! What the checks a tenant database's open runs read, gathered in one
//! statement.
//!
//! An open verifies the schema contract, updates and installs the database's
//! extensions, writes its session defaults, renders its stored identifier
//! patterns again and brings its history storage to the configured policy.
//! Each of those decides by facts this standing holds: which database it is,
//! the server and when it started, the extensions the database holds and the
//! server ships, whether the session's role owns them or may create them, the
//! `TimescaleDB` licence, the schema stamp and the stored defaults. Every other
//! input is the broker's own: its configuration and its build, fixed for the
//! process, and rows only the broker writes. Two equal standings read by one
//! process therefore make every one of those checks decide the same, and an
//! open that finds the standing its last complete open left can skip them.
//!
//! A restart moves the server's start time, so whatever an image upgrade
//! changes (the server binaries, the extension libraries, the control files)
//! changes the standing. A package upgrade that installs new control files
//! without a restart changes the shipped versions, which the standing reads
//! too, once for every extension.
//!
//! The statement reads catalogues and settings only, in a transaction that
//! keeps `TimescaleDB` unloaded, as the checks themselves run.

use crate::{
    database_defaults::stored_settings,
    extension_standing::ExtensionStanding,
    extension_update::begin_without_timescaledb,
    recreated_extension::RecreatedExtension,
    schema_contract::{
        error::SchemaContractError,
        schema_metadata::{StampedContract, stamp_subqueries},
        server_requirements::{ExtensionPresence, ExtensionVersion, ExtensionVersionError},
        versioned_extension::VersionedExtension,
    },
    tracked_extension::TrackedExtension,
};
use andromeda_postgresql_seaquery::{
    columnstore_chunk::columnstore_licensed,
    introspection::{
        current_database_oid,
        current_role_is_superuser,
        current_role_owns_extension,
        extension_version,
        server_start_time,
        server_version_num,
        shipped_versions_select,
    },
    statement::Statement,
};
use chrono::{DateTime, Utc};
use sea_query::{Alias, SelectStatement};
use sqlx::{
    PgPool,
    Row,
    postgres::{PgRow, types::Oid},
};
use strum::IntoEnumIterator;
use thiserror::Error;

/// The column the database's object identifier is read under.
const DATABASE_COLUMN: &str = "database_oid";
/// The column `server_version_num` is read under.
const SERVER_VERSION_COLUMN: &str = "server_version_num";
/// The column the server's start time is read under.
const SERVER_STARTED_COLUMN: &str = "server_started_at";
/// The column the `TimescaleDB` licence verdict is read under.
const LICENSED_COLUMN: &str = "columnstore_licensed";
/// The column whether the session's role is a superuser is read under.
const SUPERUSER_COLUMN: &str = "role_is_superuser";
/// The column the stored database-wide defaults are read under.
const DEFAULTS_COLUMN: &str = "stored_defaults";
/// The column the stamped schema version is read under.
const STAMPED_VERSION_COLUMN: &str = "stamped_schema_version";
/// The column the stamped migrations digest is read under.
const STAMPED_DIGEST_COLUMN: &str = "stamped_migrations_sha256";

/// Why a standing could not be read.
#[derive(Debug, Error)]
pub enum DatabaseStandingError {
    /// The statement failed, as it does on a database whose schema carries no
    /// `schema_metadata` table yet.
    #[error("the database standing could not be read: {0}")]
    Database(#[from] sqlx::Error),
    /// An extension version the catalogue reports is out of the version domain.
    #[error("the database standing holds an unreadable extension version: {0}")]
    ExtensionVersion(#[from] ExtensionVersionError),
    /// The schema stamp is out of its domain.
    #[error("the database standing holds an unreadable schema stamp: {0}")]
    Stamp(#[from] SchemaContractError),
}

/// An extension one of the open's checks reads: a tracked extension, which it
/// updates or recreates, or an optional one, which it installs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, strum::EnumIter, strum::IntoStaticStr)]
enum CheckedExtension {
    /// `postgis`.
    #[strum(serialize = "postgis")]
    PostGis,
    /// `timescaledb`.
    #[strum(serialize = "timescaledb")]
    TimescaleDb,
    /// `pg_repack`.
    #[strum(serialize = "pg_repack")]
    PgRepack,
    /// `pgstattuple`.
    #[strum(serialize = "pgstattuple")]
    Pgstattuple,
}

impl CheckedExtension {
    /// The extension's catalogue name.
    fn catalog_name(self) -> &'static str {
        self.into()
    }

    /// The tracked extension it is, `None` for one that is only installed.
    const fn tracked(self) -> Option<TrackedExtension> {
        match self {
            CheckedExtension::PostGis => Some(TrackedExtension::Updated(VersionedExtension::PostGis)),
            CheckedExtension::TimescaleDb => Some(TrackedExtension::Updated(VersionedExtension::TimescaleDb)),
            CheckedExtension::PgRepack => Some(TrackedExtension::Recreated(RecreatedExtension::PgRepack)),
            CheckedExtension::Pgstattuple => None,
        }
    }

    /// The column its installed version is read under.
    const fn installed_column(self) -> &'static str {
        match self {
            CheckedExtension::PostGis => "postgis_installed",
            CheckedExtension::TimescaleDb => "timescaledb_installed",
            CheckedExtension::PgRepack => "pg_repack_installed",
            CheckedExtension::Pgstattuple => "pgstattuple_installed",
        }
    }

    /// The column the version the server ships is read under.
    const fn shipped_column(self) -> &'static str {
        match self {
            CheckedExtension::PostGis => "postgis_shipped",
            CheckedExtension::TimescaleDb => "timescaledb_shipped",
            CheckedExtension::PgRepack => "pg_repack_shipped",
            CheckedExtension::Pgstattuple => "pgstattuple_shipped",
        }
    }

    /// The column whether the session's role owns it is read under.
    const fn owned_column(self) -> &'static str {
        match self {
            CheckedExtension::PostGis => "postgis_owned",
            CheckedExtension::TimescaleDb => "timescaledb_owned",
            CheckedExtension::PgRepack => "pg_repack_owned",
            CheckedExtension::Pgstattuple => "pgstattuple_owned",
        }
    }
}

/// What the database and the server report of one checked extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ExtensionHolding {
    /// The extension.
    extension: CheckedExtension,
    /// The version the database holds, if any.
    installed: ExtensionPresence,
    /// The version the server's installation ships, `None` when it ships none.
    shipped: Option<ExtensionVersion>,
    /// Whether the session's role holds the privileges of the extension's
    /// owner, `None` when the database does not hold it.
    owned: Option<bool>,
}

/// What a tenant database's open checks read, as one statement read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseStanding {
    /// The database's object identifier, which a database dropped and created
    /// again under its name does not keep.
    database: Oid,
    /// The server's `server_version_num`.
    server_version: i32,
    /// When the server started.
    server_started: DateTime<Utc>,
    /// Whether `timescaledb.license` names the edition with the columnstore.
    licensed: bool,
    /// Whether the session's role is a superuser, `None` when no role row was
    /// read.
    superuser: Option<bool>,
    /// The checked extensions, in [`CheckedExtension`] order.
    extensions: Vec<ExtensionHolding>,
    /// The schema stamp, `None` for a database that carries none.
    stamp: Option<StampedContract>,
    /// The database-wide defaults, each spelled `name=value`, `None` when the
    /// database has none.
    stored_defaults: Option<Vec<String>>,
}

impl DatabaseStanding {
    /// The tracked extensions' installed and shipped versions, as the platform
    /// record of the database's extensions holds them.
    #[must_use]
    pub fn tracked_extensions(&self) -> Vec<ExtensionStanding> {
        self.extensions
            .iter()
            .filter_map(|holding| {
                holding.extension.tracked().map(|extension| ExtensionStanding {
                    extension,
                    installed: holding.installed,
                    shipped: holding.shipped,
                })
            })
            .collect()
    }

    /// The standing one row of [`standing_statement`] holds.
    fn from_row(row: &PgRow) -> Result<DatabaseStanding, DatabaseStandingError> {
        let extensions = CheckedExtension::iter()
            .map(|extension| -> Result<ExtensionHolding, DatabaseStandingError> {
                Ok(ExtensionHolding {
                    extension,
                    installed: ExtensionPresence::try_from(row.try_get::<Option<String>, _>(extension.installed_column())?)?,
                    shipped: row
                        .try_get::<Option<String>, _>(extension.shipped_column())?
                        .map(|shipped| ExtensionVersion::try_from(shipped.as_str()))
                        .transpose()?,
                    owned: row.try_get(extension.owned_column())?,
                })
            })
            .collect::<Result<Vec<ExtensionHolding>, DatabaseStandingError>>()?;
        Ok(DatabaseStanding {
            database: row.try_get(DATABASE_COLUMN)?,
            server_version: row.try_get(SERVER_VERSION_COLUMN)?,
            server_started: row.try_get(SERVER_STARTED_COLUMN)?,
            licensed: row.try_get(LICENSED_COLUMN)?,
            superuser: row.try_get(SUPERUSER_COLUMN)?,
            extensions,
            stamp: StampedContract::read(row.try_get(STAMPED_VERSION_COLUMN)?, row.try_get(STAMPED_DIGEST_COLUMN)?)?,
            stored_defaults: row.try_get(DEFAULTS_COLUMN)?,
        })
    }
}

/// Read the standing of the database `pool` reaches.
///
/// # Errors
///
/// Returns [`DatabaseStandingError`] when the statement fails, as it does on a
/// database not yet migrated, or a value it reads is out of its domain. A
/// caller then has no standing to compare and runs every check.
pub async fn read_database_standing(pool: &PgPool) -> Result<DatabaseStanding, DatabaseStandingError> {
    let mut transaction = begin_without_timescaledb(pool).await?;
    let read = standing_statement().to_query().fetch_one(&mut *transaction).await;
    transaction.rollback().await?;
    DatabaseStanding::from_row(&read?)
}

/// The one-row statement reading a database's standing: an aggregate over the
/// installation's control files of the checked extensions, beside scalar reads
/// of the catalogues and settings.
fn standing_statement() -> SelectStatement {
    let shipped: Vec<(&str, &str)> = CheckedExtension::iter()
        .map(|extension| (extension.catalog_name(), extension.shipped_column()))
        .collect();
    let mut select = shipped_versions_select(&shipped);
    let [stamped_version, stamped_digest] = stamp_subqueries();
    select
        .expr_as(current_database_oid(), Alias::new(DATABASE_COLUMN))
        .expr_as(server_version_num(), Alias::new(SERVER_VERSION_COLUMN))
        .expr_as(server_start_time(), Alias::new(SERVER_STARTED_COLUMN))
        .expr_as(columnstore_licensed(), Alias::new(LICENSED_COLUMN))
        .expr_as(current_role_is_superuser(), Alias::new(SUPERUSER_COLUMN))
        .expr_as(stored_settings(), Alias::new(DEFAULTS_COLUMN))
        .expr_as(stamped_version, Alias::new(STAMPED_VERSION_COLUMN))
        .expr_as(stamped_digest, Alias::new(STAMPED_DIGEST_COLUMN));
    for extension in CheckedExtension::iter() {
        select
            .expr_as(extension_version(extension.catalog_name()), Alias::new(extension.installed_column()))
            .expr_as(current_role_owns_extension(extension.catalog_name()), Alias::new(extension.owned_column()));
    }
    select
}

#[cfg(test)]
mod tests {
    use crate::{
        database_standing::{CheckedExtension, standing_statement},
        optional_extension::OptionalExtension,
        tracked_extension::TrackedExtension,
    };
    use sea_query::PostgresQueryBuilder;
    use std::collections::BTreeSet;
    use strum::IntoEnumIterator;

    #[test]
    fn every_extension_an_open_updates_recreates_or_installs_is_checked() {
        let checked: BTreeSet<&str> = CheckedExtension::iter().map(CheckedExtension::catalog_name).collect();
        let opened: BTreeSet<&str> = TrackedExtension::all()
            .map(TrackedExtension::catalog_name)
            .chain(OptionalExtension::iter().map(OptionalExtension::catalog_name))
            .collect();
        pretty_assertions::assert_eq!(checked, opened);
    }

    #[test]
    fn every_tracked_extension_maps_back_to_its_catalogue_name() {
        for extension in CheckedExtension::iter() {
            if let Some(tracked) = extension.tracked() {
                pretty_assertions::assert_eq!(tracked.catalog_name(), extension.catalog_name());
            }
        }
    }

    #[test]
    fn the_standing_reads_the_control_files_once() {
        let sql = standing_statement().to_string(PostgresQueryBuilder);
        pretty_assertions::assert_eq!(sql.matches("\"pg_available_extensions\"").count(), 1, "{sql}");
        assert!(!sql.contains("pg_available_extension_versions"), "{sql}");
    }
}
