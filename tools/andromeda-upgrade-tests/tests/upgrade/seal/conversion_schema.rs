//! The upgrade leaves no `seal_conversion` schema: the tenant set drops it,
//! with every function it holds, once every branch is converted, and the two
//! functions that convert the queues are temporary and dropped by the file
//! that creates them.

use crate::fixtures::{
    database_catalog::schemas_named,
    rehearsal::{at, intern_seal_attribute},
    test_error::UpgradeTestError,
};
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;

/// The schema the conversion functions live in.
const CONVERSION_SCHEMA: &str = "seal_conversion";

#[tokio::test]
async fn the_upgrade_leaves_no_conversion_schema() -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(SealedRelease::V1_0_0).await?;
    intern_seal_attribute(database.pool()).await?;

    database.migrate_to_current().await?;

    assert_eq!(schemas_named(database.pool(), CONVERSION_SCHEMA).await?, Vec::<String>::new());
    database.drop_database().await?;
    Ok(())
}
