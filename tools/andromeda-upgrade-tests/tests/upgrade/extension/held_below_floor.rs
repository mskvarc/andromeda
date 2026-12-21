//! A tenant database that holds `TimescaleDB` below the schema contract's
//! floor while the server ships a version above it, as an update its role may
//! not make leaves it. The migration run refuses it, naming the version it
//! holds, before any migration runs.

use crate::fixtures::{ledgers::public_applied_through, test_error::UpgradeTestError};
use andromeda_postgresql_context_store::{
    error::ContextStoreError,
    schema_contract::{
        error::SchemaContractError,
        server_requirements::{ExtensionPresence, ExtensionVersion, REQUIRED_TIMESCALEDB_VERSION},
    },
    tenant_migration::migrate_tenant_db,
};
use andromeda_postgresql_seaquery::{command::Command, test_extension::ExtensionCreationAtVersion};
use andromeda_upgrade_tests::{release_schema::SealedRelease, upgrade_database::UpgradeDatabase, upgrade_server::UpgradeServer};
use pretty_assertions::assert_eq;
use sea_query::Alias;

/// A `TimescaleDB` release below the floor that the image still ships.
const BELOW_FLOOR: &str = "2.30.2";

#[tokio::test]
async fn a_timescaledb_held_below_the_floor_is_refused_before_any_migration_runs() -> Result<(), UpgradeTestError> {
    let server = UpgradeServer::from_environment()?;
    let database = UpgradeDatabase::create(&server).await?;
    ExtensionCreationAtVersion::new(Alias::new("timescaledb"), BELOW_FLOOR)
        .to_query()
        .execute(database.pool())
        .await?;
    database.migrate_to_release(SealedRelease::V1_0_0).await?;
    let applied = public_applied_through(database.pool()).await?;

    let refused = migrate_tenant_db(database.pool()).await;

    let held = ExtensionPresence::Installed(ExtensionVersion::new(2, 30, 2));
    assert!(
        matches!(
            &refused,
            Err(ContextStoreError::SchemaContract(SchemaContractError::TimescaleDbBelowMinimum { required, found }))
                if *required == REQUIRED_TIMESCALEDB_VERSION && *found == held
        ),
        "{refused:?}"
    );
    assert_eq!(public_applied_through(database.pool()).await?, applied);
    database.drop_database().await?;
    Ok(())
}
