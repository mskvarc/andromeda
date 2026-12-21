//! What a database must offer before any migrator runs against it.
//!
//! sqlx applies a migration set statement by statement, so a server that
//! cannot hold the schema would otherwise fail part-way through a migration,
//! on whichever statement first needs what it lacks, and leave the cause to be
//! read from a driver error. The server version, its encoding and the
//! extensions the migrations create are checked first instead, and a shortfall
//! is refused naming what is missing.

use crate::{
    schema_contract::{
        error::SchemaContractError,
        server_requirements::{ExtensionPresence, ExtensionVersion, check_extension, check_server, required_extension_version, server_settings_statement},
        versioned_extension::VersionedExtension,
    },
    tracked_extension::TrackedExtension,
};
use andromeda_postgresql_seaquery::{
    introspection::{extension_shipped_version, extension_version},
    statement::Statement,
};
use sea_query::{Alias, SelectStatement};
use sqlx::{Executor, Postgres, Row};
use strum::IntoEnumIterator;

/// Refuse a database the migrations cannot run against: a server below the
/// version floor, a server encoding other than UTF-8, an installation that
/// does not ship `PostGIS` or `TimescaleDB` at or above its floor, or a
/// database that holds one of them below its floor.
///
/// A migration's statements can depend on an extension's floor, so each
/// extension is judged by every version the migrations can run against: the
/// one the installation ships, which they create an absent extension at, and
/// the one the database holds. The broker updates an installed extension to
/// the shipped version before this check, but a role that may not update it
/// leaves it where it is. A shortfall is refused before any migration runs,
/// and the schema contract checks the installed versions again once the
/// migrations ran.
///
/// # Errors
///
/// Returns [`SchemaContractError::Database`] when the introspection query
/// fails or a column it returns does not decode,
/// [`SchemaContractError::PostgresBelowMinimum`] when the server is below the
/// version floor, [`SchemaContractError::ServerEncodingNotUtf8`] or
/// [`SchemaContractError::ServerEncodingUnreadable`] when its encoding is not
/// UTF-8, [`SchemaContractError::ExtensionUnavailable`] when the installation
/// does not ship one of the two extensions,
/// [`SchemaContractError::ExtensionVersionValue`] when a version the extension
/// catalogue reports cannot be read,
/// [`SchemaContractError::ExtensionShippedBelowMinimum`] when the shipped
/// version is below the extension's floor, and
/// [`SchemaContractError::PostGisBelowMinimum`] or
/// [`SchemaContractError::TimescaleDbBelowMinimum`] when the database holds
/// the extension below its floor.
pub async fn verify_migration_prerequisites<'e, E>(executor: E) -> Result<(), SchemaContractError>
where
    E: Executor<'e, Database = Postgres>,
{
    let row = migration_prerequisites_statement().to_query().fetch_one(executor).await?;
    check_server(&row)?;
    VersionedExtension::iter().try_for_each(|extension| {
        check_shipped(extension, row.try_get::<Option<&str>, _>(extension.shipped_column())?)?;
        check_installed(extension, row.try_get::<Option<String>, _>(extension.installed_column())?)
    })
}

/// Read the server's version and encoding beside, for each versioned
/// extension, the version the installation ships and the one the database
/// holds, each `NULL` where there is none.
fn migration_prerequisites_statement() -> SelectStatement {
    VersionedExtension::iter().fold(server_settings_statement(), |mut select, extension| {
        select
            .expr_as(extension_shipped_version(extension.catalog_name()), Alias::new(extension.shipped_column()))
            .expr_as(extension_version(extension.catalog_name()), Alias::new(extension.installed_column()));
        select
    })
}

/// Refuse an extension the installation does not ship, which no migration can
/// create, or ships below its floor, which no update can bring it past.
fn check_shipped(extension: VersionedExtension, shipped: Option<&str>) -> Result<(), SchemaContractError> {
    let Some(reported) = shipped else {
        return Err(SchemaContractError::ExtensionUnavailable { extension });
    };
    let shipped = ExtensionVersion::reported(TrackedExtension::Updated(extension), reported)?;
    let required = required_extension_version(extension);
    if shipped < required {
        return Err(SchemaContractError::ExtensionShippedBelowMinimum { extension, required, shipped });
    }
    Ok(())
}

/// Refuse an extension the database holds below its floor, which the
/// migrations would run against as it is.
fn check_installed(extension: VersionedExtension, installed: Option<String>) -> Result<(), SchemaContractError> {
    match ExtensionPresence::reported(TrackedExtension::Updated(extension), installed)? {
        ExtensionPresence::Absent => Ok(()),
        found @ ExtensionPresence::Installed(_) => check_extension(extension, found),
    }
}

#[cfg(test)]
mod tests {
    use crate::schema_contract::{
        error::SchemaContractError,
        migration_prerequisites::{check_installed, check_shipped, migration_prerequisites_statement},
        server_requirements::{ExtensionPresence, ExtensionVersion, REQUIRED_POSTGIS_VERSION, REQUIRED_TIMESCALEDB_VERSION, required_extension_version},
        versioned_extension::VersionedExtension,
    };
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use strum::IntoEnumIterator;

    #[test]
    fn the_prerequisites_read_the_server_settings_and_the_shipped_and_installed_version_of_each_extension() {
        assert_statement_snapshot!(
            "migration-prerequisites-read-the-server-settings-and-the-shipped-and-installed-version-of-each-extension",
            migration_prerequisites_statement()
        );
    }

    #[test]
    fn an_extension_the_installation_does_not_ship_is_refused_naming_it() {
        for extension in VersionedExtension::iter() {
            assert!(
                matches!(
                    check_shipped(extension, None),
                    Err(SchemaContractError::ExtensionUnavailable { extension: refused }) if refused == extension
                ),
                "{extension}"
            );
        }
    }

    #[test]
    fn an_extension_the_installation_ships_at_or_above_its_floor_is_accepted() {
        for (extension, shipped) in [
            (VersionedExtension::PostGis, "3.2.0"),
            (VersionedExtension::PostGis, "3.7.0"),
            (VersionedExtension::TimescaleDb, "2.31.0"),
            (VersionedExtension::TimescaleDb, "2.32.2"),
        ] {
            assert!(check_shipped(extension, Some(shipped)).is_ok(), "{extension} {shipped}");
        }
    }

    #[test]
    fn an_extension_the_installation_ships_below_its_floor_is_refused_naming_both_versions() {
        for (extension, shipped, version) in [
            (VersionedExtension::PostGis, "3.1.4", ExtensionVersion::new(3, 1, 4)),
            (VersionedExtension::PostGis, "3.0", ExtensionVersion::new(3, 0, 0)),
            (VersionedExtension::TimescaleDb, "2.30.2", ExtensionVersion::new(2, 30, 2)),
        ] {
            assert!(
                matches!(
                    check_shipped(extension, Some(shipped)),
                    Err(SchemaContractError::ExtensionShippedBelowMinimum { extension: refused, required, shipped: found })
                        if refused == extension && required == required_extension_version(extension) && found == version
                ),
                "{extension} {shipped}"
            );
        }
    }

    #[test]
    fn a_shipped_version_that_is_no_version_is_refused() {
        assert!(matches!(
            check_shipped(VersionedExtension::PostGis, Some("dev")),
            Err(SchemaContractError::ExtensionVersionValue { .. })
        ));
    }

    #[test]
    fn an_extension_the_database_does_not_hold_or_holds_at_or_above_its_floor_is_accepted() {
        for (extension, installed) in [
            (VersionedExtension::PostGis, None),
            (VersionedExtension::PostGis, Some("3.2.0")),
            (VersionedExtension::PostGis, Some("3.7.0")),
            (VersionedExtension::TimescaleDb, None),
            (VersionedExtension::TimescaleDb, Some("2.31.0")),
        ] {
            assert!(check_installed(extension, installed.map(str::to_owned)).is_ok(), "{extension} {installed:?}");
        }
    }

    /// An installed `PostGIS` below 3.2 lacks the `ST_DumpSegments` a migration
    /// calls, whatever version the installation ships.
    #[test]
    fn an_extension_the_database_holds_below_its_floor_is_refused_naming_both_versions() {
        let held_postgis = ExtensionPresence::Installed(ExtensionVersion::new(3, 1, 4));
        assert!(
            matches!(
                check_installed(VersionedExtension::PostGis, Some("3.1.4".to_owned())),
                Err(SchemaContractError::PostGisBelowMinimum { required, found })
                    if required == REQUIRED_POSTGIS_VERSION && found == held_postgis
            ),
            "PostGIS 3.1.4"
        );
        let held_timescaledb = ExtensionPresence::Installed(ExtensionVersion::new(2, 30, 2));
        assert!(
            matches!(
                check_installed(VersionedExtension::TimescaleDb, Some("2.30.2".to_owned())),
                Err(SchemaContractError::TimescaleDbBelowMinimum { required, found })
                    if required == REQUIRED_TIMESCALEDB_VERSION && found == held_timescaledb
            ),
            "TimescaleDB 2.30.2"
        );
    }

    #[test]
    fn an_installed_version_that_is_no_version_is_refused() {
        assert!(matches!(
            check_installed(VersionedExtension::TimescaleDb, Some("dev".to_owned())),
            Err(SchemaContractError::ExtensionVersionValue { .. })
        ));
    }

    #[test]
    fn an_unavailable_extension_is_reported_by_its_catalogue_name() {
        let refusal = SchemaContractError::ExtensionUnavailable {
            extension: VersionedExtension::TimescaleDb,
        };
        assert!(refusal.to_string().contains("timescaledb"), "{refusal}");
    }
}
