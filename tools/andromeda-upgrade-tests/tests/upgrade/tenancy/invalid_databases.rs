//! A tenant database a `DROP DATABASE` left invalid, as a server restart during
//! a provisional tenant's retirement leaves it. While the tenant is
//! provisional, the database reads as empty, one retirement once the tenant
//! has been untouched for its time to live drops it and removes the row, and a
//! provisioning creates it afresh. Once the tenant is established, no
//! retirement drops it.

use crate::fixtures::{
    database_catalog::{connection_limit, database_oid, mark_invalid},
    registry::{drop_registry_template, fresh_prefix, open_registry, open_tenant_pool, record_established},
    test_error::UpgradeTestError,
};
use andromeda_ngsi_ld_lexicon::{tenant::TenantName, tenant_database_name::TenantDatabaseName};
use andromeda_postgresql_context_store::tenant_migration::{TenantSchemaState, tenant_schema_state};
use andromeda_postgresql_seaquery::system_catalog::INVALID_DATABASE_CONNECTION_LIMIT;
use andromeda_tenancy::{
    database::TenantDatabase,
    provisional::{Establishment, Retirement},
    registered_tenant::RegisteredTenant,
};
use andromeda_upgrade_tests::{upgrade_database::UpgradeDatabase, upgrade_server::UpgradeServer};
use pretty_assertions::{assert_eq, assert_ne};
use std::time::Duration;

/// A time to live no step of a test outlasts, so a retirement offered with it
/// finds the tenant touched within it.
const UNEXPIRED_LIFETIME: Duration = Duration::from_secs(3_600);

/// Checks the tenant database `database` on `server` is valid and at this
/// build's schema.
async fn assert_database_is_current(server: &UpgradeServer, platform: &UpgradeDatabase, database: &TenantDatabaseName) -> Result<(), UpgradeTestError> {
    assert_ne!(connection_limit(platform.pool(), database).await?, Some(INVALID_DATABASE_CONNECTION_LIMIT));
    let pool = open_tenant_pool(server, database).await?;
    assert_eq!(tenant_schema_state(&pool).await?, TenantSchemaState::Current);
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn a_provisional_tenant_whose_database_is_invalid_reads_as_empty_and_one_retirement_drops_it() -> Result<(), UpgradeTestError> {
    let server = UpgradeServer::from_environment()?;
    let platform = UpgradeDatabase::create(&server).await?;
    let prefix = fresh_prefix()?;
    let registry = open_registry(&platform, &prefix).await?;
    let acme = TenantName::try_from("acme".to_owned())?;
    let database = registry.provision(&acme).await?;
    mark_invalid(platform.pool(), &database).await?;

    assert_eq!(registry.establish(&acme).await?, Establishment::Empty);
    assert_eq!(registry.retire_provisional(&acme, UNEXPIRED_LIFETIME).await?, Retirement::Kept);
    assert_eq!(connection_limit(platform.pool(), &database).await?, Some(INVALID_DATABASE_CONNECTION_LIMIT));
    assert_eq!(registry.retire_provisional(&acme, Duration::ZERO).await?, Retirement::Retired);
    assert_eq!(database_oid(platform.pool(), &database).await?, None);
    let registered = registry.registered_tenant(&acme).await?;
    assert!(registered.is_none(), "{registered:?}");

    assert_eq!(registry.provision(&acme).await?, database);
    assert_database_is_current(&server, &platform, &database).await?;

    registry.main_pool().close().await;
    server.drop_database(&database).await?;
    drop_registry_template(&server, &prefix).await?;
    platform.drop_database().await?;
    Ok(())
}

#[tokio::test]
async fn a_provisional_tenant_whose_database_is_invalid_is_provisioned_into_a_database_created_afresh() -> Result<(), UpgradeTestError> {
    let server = UpgradeServer::from_environment()?;
    let platform = UpgradeDatabase::create(&server).await?;
    let prefix = fresh_prefix()?;
    let registry = open_registry(&platform, &prefix).await?;
    let acme = TenantName::try_from("acme".to_owned())?;
    let database = registry.provision(&acme).await?;
    let invalid_oid = database_oid(platform.pool(), &database).await?;
    mark_invalid(platform.pool(), &database).await?;

    assert_eq!(registry.provision(&acme).await?, database);

    assert_ne!(database_oid(platform.pool(), &database).await?, invalid_oid);
    assert_database_is_current(&server, &platform, &database).await?;
    let registered = registry.registered_tenant(&acme).await?;
    assert!(
        matches!(&registered, Some(RegisteredTenant::Provisional { database: held }) if *held == database),
        "{registered:?}"
    );

    registry.main_pool().close().await;
    server.drop_database(&database).await?;
    drop_registry_template(&server, &prefix).await?;
    platform.drop_database().await?;
    Ok(())
}

#[tokio::test]
async fn an_established_tenant_whose_database_is_invalid_is_never_retired() -> Result<(), UpgradeTestError> {
    let server = UpgradeServer::from_environment()?;
    let platform = UpgradeDatabase::create(&server).await?;
    let prefix = fresh_prefix()?;
    let registry = open_registry(&platform, &prefix).await?;
    let acme = TenantName::try_from("acme".to_owned())?;
    let database = registry.provision(&acme).await?;
    record_established(platform.pool(), acme.as_str()).await?;
    let established_oid = database_oid(platform.pool(), &database).await?;
    mark_invalid(platform.pool(), &database).await?;

    assert_eq!(registry.retire_provisional(&acme, Duration::ZERO).await?, Retirement::Kept);

    assert_eq!(database_oid(platform.pool(), &database).await?, established_oid);
    assert_eq!(connection_limit(platform.pool(), &database).await?, Some(INVALID_DATABASE_CONNECTION_LIMIT));
    let registered = registry.registered_tenant(&acme).await?;
    assert!(
        matches!(&registered, Some(RegisteredTenant::Established(record)) if record.database == database),
        "{registered:?}"
    );

    registry.main_pool().close().await;
    server.drop_database(&database).await?;
    drop_registry_template(&server, &prefix).await?;
    platform.drop_database().await?;
    Ok(())
}
