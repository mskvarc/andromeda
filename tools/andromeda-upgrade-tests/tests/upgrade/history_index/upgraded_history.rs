//! A tenant holding history in a converted chunk, a rowstore chunk and a
//! Snapshot's branch upgrades through the last migration, and every row of
//! that history, each deletion included, reads back.

use crate::{
    fixtures::{
        ledgers::{branch_applied_through, last_branch_migration, last_tenant_migration, public_applied_through},
        test_error::UpgradeTestError,
    },
    history_index::stored_history::{StoredHistory, rows_by_stream, stored_history},
};
use andromeda_context_space::snapshot_branch::SnapshotBranch;
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;

async fn the_upgrade_brings_public_and_the_snapshot_branch_holding_history_to_the_last_migration(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let StoredHistory { mut database, snapshot, .. } = stored_history(release).await?;

    database.migrate_to_current().await?;

    assert_eq!(public_applied_through(database.pool()).await?, last_tenant_migration());
    assert_eq!(
        branch_applied_through(database.pool(), snapshot, SnapshotBranch::Published).await?,
        last_branch_migration()
    );
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_1!(the_upgrade_brings_public_and_the_snapshot_branch_holding_history_to_the_last_migration);

async fn every_history_row_reads_back_after_the_upgrade_each_deletion_included(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let history = stored_history(release).await?;
    let (live, captured) = (history.live_rows(), history.snapshot_rows());
    let StoredHistory { mut database, snapshot, .. } = history;
    let branch = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    assert_eq!(rows_by_stream(database.pool()).await?, live);
    assert_eq!(rows_by_stream(&branch).await?, captured);
    branch.close().await;

    database.migrate_to_current().await?;

    assert_eq!(rows_by_stream(database.pool()).await?, live);
    let branch = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    assert_eq!(rows_by_stream(&branch).await?, captured);
    branch.close().await;
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_1!(every_history_row_reads_back_after_the_upgrade_each_deletion_included);
