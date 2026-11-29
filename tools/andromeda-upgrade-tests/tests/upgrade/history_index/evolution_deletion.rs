//! Delete Temporal Evolution (clause 5.6.16), through the broker's own
//! temporal store, removes every history row of an Entity from a converted
//! chunk and a rowstore chunk after the upgrade, each deletion included, while
//! the session lets one statement decompress a single row. The removal names
//! the streams alone, so the converted chunk's batches of those streams go
//! whole and no row of them is decompressed.

use crate::{
    fixtures::{
        columnstore::{bound_decompression, history_chunks_in_columnstore},
        temporal_store::temporal_store,
        test_error::UpgradeTestError,
    },
    history_index::stored_history::{ENTITY, StoredHistory, rows_by_stream, stored_history},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_seaquery::{introspection::current_setting, setting::Setting, statement::Statement};
use pretty_assertions::assert_eq;
use sea_query::Query;
use sqlx::PgPool;

/// How many rows one statement of the session `pool` holds may decompress.
async fn decompression_bound(pool: &PgPool) -> Result<String, UpgradeTestError> {
    let select = Query::select()
        .expr(current_setting(Setting::TimescaledbMaxTuplesDecompressedPerDmlTransaction))
        .to_owned();
    Ok(select.to_query_scalar::<String>().fetch_one(pool).await?)
}

#[tokio::test]
async fn deleting_a_temporal_evolution_removes_its_history_from_both_chunks_while_a_statement_may_decompress_one_row() -> Result<(), UpgradeTestError> {
    let history = stored_history().await?;
    let mut kept = history.live_rows();
    let removed: i64 = history
        .entity_streams
        .iter()
        .filter_map(|stream| kept.remove(stream))
        .map(|rows| rows.rows)
        .sum();
    let StoredHistory { mut database, .. } = history;
    database.migrate_to_current().await?;
    bound_decompression(database.pool(), 1).await?;

    let deletion = temporal_store(database.pool())
        .await?
        .delete_temporal_evolution(&ContextTarget::Live, &ENTITY.parse::<Identifier>()?)
        .await?;

    assert_eq!(deletion.attribute_history_rows, removed.unsigned_abs());
    assert_eq!(deletion.streams, 2);
    assert_eq!(rows_by_stream(database.pool()).await?, kept);
    // The store ran its transaction on the rehearsal's one connection, which
    // still holds the bound.
    assert_eq!(decompression_bound(database.pool()).await?, "1");
    assert_eq!(history_chunks_in_columnstore(database.pool()).await?, [true, false]);
    database.drop_database().await?;
    Ok(())
}
