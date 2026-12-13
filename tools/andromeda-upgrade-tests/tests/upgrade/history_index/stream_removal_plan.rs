//! The statements that read history by streams alone reach a rowstore chunk
//! through the chunk's copy of the `createdAt` index once the upgrade has
//! built it over every row: the removal Delete Temporal Evolution and Delete
//! Attribute from Temporal Evolution run, and two statements of an unbounded
//! `deleteAll` of the temporal delete-by-query extension, the pre-count that
//! holds its matches to `max_matches` and the probe it runs before it removes
//! the streams it emptied. The streams imply the predicate of no index a
//! sealed release holds on history, so there, even with sequential scans
//! disabled, the chunk is read whole.

use crate::{
    fixtures::{
        columnstore::{RowstoreChunk, rowstore_history_chunks},
        statements::name,
        test_error::UpgradeTestError,
    },
    history_index::{
        created_at_index::chunk_copy,
        delete_by_query::unbounded_match_count,
        stored_history::{StoredHistory, stored_history},
    },
};
use andromeda_postgresql_seaquery::{
    command::Command,
    explain::Explain,
    pg_array::is_any_of,
    setting::{Setting, SettingAssignment, SettingScope},
    statement::Statement,
};
use andromeda_upgrade_tests::release_schema::SealedRelease;
use sea_query::{DeleteStatement, Expr, ExprTrait, Query};
use sqlx::PgPool;

/// `DELETE FROM attribute_history WHERE stream_key = ANY($1)` over `streams`,
/// as the broker binds them.
fn stream_removal(streams: &[i64]) -> DeleteStatement {
    Query::delete()
        .from_table(name("attribute_history"))
        .and_where(is_any_of(Expr::col(name("stream_key")), streams.iter().copied()))
        .to_owned()
}

/// The removal of the emptied `streams`, guarded by the probe that no history
/// row of them survives, as the broker binds it: the streams bound inside the
/// probe as well as correlated.
fn emptied_stream_removal(streams: &[i64]) -> DeleteStatement {
    let surviving_history = Query::select()
        .expr(Expr::val(1))
        .from_as(name("attribute_history"), name("ah"))
        .and_where(is_any_of(Expr::col((name("ah"), name("stream_key"))), streams.iter().copied()))
        .and_where(Expr::col((name("ah"), name("stream_key"))).equals((name("temporal_attribute_streams"), name("stream_key"))))
        .to_owned();
    Query::delete()
        .from_table(name("temporal_attribute_streams"))
        .and_where(is_any_of(Expr::col(name("stream_key")), streams.iter().copied()))
        .and_where(Expr::exists(surviving_history).not())
        .to_owned()
}

/// The plan of `statement`, planned with its bound values and with sequential
/// scans disabled in its transaction, one text row per plan line. The plan is
/// only read, and the transaction is rolled back.
async fn plan_without_sequential_scans<S: Statement>(pool: &PgPool, statement: S) -> Result<Vec<String>, UpgradeTestError> {
    let mut transaction = pool.begin().await?;
    SettingAssignment::new(Setting::EnableSeqscan, "off", SettingScope::Transaction)
        .to_query()
        .execute(&mut *transaction)
        .await?;
    let plan = Explain::new(statement).to_query_scalar::<String>().fetch_all(&mut *transaction).await?;
    transaction.rollback().await?;
    Ok(plan)
}

/// The nodes of a text plan, each without its indentation, its arrow and its
/// estimates. The first line is the root node and every other node opens
/// with an arrow, so a line without one details the node above it.
fn plan_nodes(plan: &[String]) -> Vec<&str> {
    plan.iter()
        .enumerate()
        .filter_map(|(position, line)| {
            let line = line.trim_start();
            let node = if position == 0 { Some(line) } else { line.strip_prefix("->") }?.trim_start();
            Some(node.split_once("  (").map_or(node, |(head, _)| head))
        })
        .collect()
}

/// Whether some node of `plan` opens with `prefix`, followed by nothing or by
/// the alias of the relation it names.
fn holds_node(plan: &[String], prefix: &str) -> bool {
    plan_nodes(plan)
        .iter()
        .any(|node| node.strip_prefix(prefix).is_some_and(|rest| rest.is_empty() || rest.starts_with(' ')))
}

/// Whether `plan` reads `chunk` whole.
fn reads_whole(plan: &[String], chunk: &RowstoreChunk) -> bool {
    holds_node(plan, &format!("Seq Scan on {}", chunk.name))
}

/// Whether `plan` reads `chunk` through its copy of the `createdAt` index.
fn reads_through_created_at_index(plan: &[String], chunk: &RowstoreChunk) -> bool {
    let copy = chunk_copy(chunk);
    [
        format!("Index Scan using {copy} on {}", chunk.name),
        format!("Index Only Scan using {copy} on {}", chunk.name),
        format!("Bitmap Index Scan on {copy}"),
    ]
    .iter()
    .any(|node| holds_node(plan, node))
}

/// Holds the plan `statement` builds over the rowstore chunk of the group's
/// history to a read of the whole chunk before the upgrade, and to a read
/// through the chunk's copy of the `createdAt` index after it.
async fn assert_rowstore_chunk_read_through_created_at_index<S: Statement>(release: SealedRelease, statement: fn(&[i64]) -> S) -> Result<(), UpgradeTestError> {
    let StoredHistory {
        mut database, entity_streams, ..
    } = stored_history(release).await?;
    let chunks = rowstore_history_chunks(database.pool()).await?;
    let chunk = chunks.first().ok_or(UpgradeTestError::Missing { what: "the rowstore chunk" })?;
    let before = plan_without_sequential_scans(database.pool(), statement(&entity_streams)).await?;
    assert!(reads_whole(&before, chunk), "{before:#?}");

    database.migrate_to_current().await?;

    let after = plan_without_sequential_scans(database.pool(), statement(&entity_streams)).await?;
    assert!(reads_through_created_at_index(&after, chunk), "{after:#?}");
    assert!(!reads_whole(&after, chunk), "{after:#?}");
    database.drop_database().await?;
    Ok(())
}

async fn a_removal_naming_streams_alone_reads_a_rowstore_chunk_through_its_created_at_index_once_upgraded(
    release: SealedRelease,
) -> Result<(), UpgradeTestError> {
    assert_rowstore_chunk_read_through_created_at_index(release, stream_removal).await
}

crate::from_each_release_before_v1_1_1!(a_removal_naming_streams_alone_reads_a_rowstore_chunk_through_its_created_at_index_once_upgraded);

async fn the_pre_count_of_an_unbounded_delete_all_reads_a_rowstore_chunk_through_its_created_at_index_once_upgraded(
    release: SealedRelease,
) -> Result<(), UpgradeTestError> {
    assert_rowstore_chunk_read_through_created_at_index(release, unbounded_match_count).await
}

crate::from_each_release_before_v1_1_1!(the_pre_count_of_an_unbounded_delete_all_reads_a_rowstore_chunk_through_its_created_at_index_once_upgraded);

async fn the_surviving_history_probe_of_emptied_streams_reads_a_rowstore_chunk_through_its_created_at_index_once_upgraded(
    release: SealedRelease,
) -> Result<(), UpgradeTestError> {
    assert_rowstore_chunk_read_through_created_at_index(release, emptied_stream_removal).await
}

crate::from_each_release_before_v1_1_1!(the_surviving_history_probe_of_emptied_streams_reads_a_rowstore_chunk_through_its_created_at_index_once_upgraded);
