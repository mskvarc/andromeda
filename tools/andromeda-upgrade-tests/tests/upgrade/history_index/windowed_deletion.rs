//! The delete of an unbounded `deleteAll` of the temporal delete-by-query
//! extension removes every history row of the streams it names from a
//! converted chunk and a rowstore chunk after the upgrade, each deletion
//! included, while the session lets one statement decompress a single row.
//! The planner folds the `TRUE` of the empty window away, so the statement
//! names the streams alone, and the converted chunk's batches of those streams
//! go whole.

use crate::{
    fixtures::{columnstore::bound_decompression, test_error::UpgradeTestError},
    history_index::{
        delete_by_query::unbounded_windowed_delete,
        stored_history::{StoredHistory, stored_history},
    },
};
use andromeda_postgresql_seaquery::statement::Statement;
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;

async fn the_delete_of_an_unbounded_delete_all_removes_its_streams_from_both_chunks_while_a_statement_may_decompress_one_row(
    release: SealedRelease,
) -> Result<(), UpgradeTestError> {
    let history = stored_history(release).await?;
    let removal = history.entity_removal();
    let StoredHistory {
        mut database, entity_streams, ..
    } = history;
    database.migrate_to_current().await?;
    bound_decompression(database.pool(), 1).await?;

    let deleted = unbounded_windowed_delete(&entity_streams)
        .to_query()
        .execute(database.pool())
        .await?
        .rows_affected();

    assert_eq!(deleted, removal.removed);
    removal.assert_left_in(database.pool()).await?;
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_1!(the_delete_of_an_unbounded_delete_all_removes_its_streams_from_both_chunks_while_a_statement_may_decompress_one_row);
