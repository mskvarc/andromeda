//! The `createdAt` stream index of history after the upgrade: on the
//! hypertable, on each chunk the rowstore holds and on the plain history table
//! of a Snapshot's branch, it keys the stream and `created_at` and carries no
//! predicate, so it holds every row, deletions included.

use crate::{
    fixtures::{
        columnstore::{RowstoreChunk, rowstore_history_chunks},
        statements::name,
        test_error::UpgradeTestError,
    },
    history_index::stored_history::{StoredHistory, stored_history},
};
use andromeda_context_space::snapshot_branch::SnapshotBranch;
use andromeda_postgresql_branch::snapshot_schema_name;
use andromeda_postgresql_seaquery::{
    catalog_function::index_definition,
    statement::Statement,
    system_catalog::{PgClass, PgNamespace},
};
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sea_query::{Expr, ExprTrait, JoinType, Query};
use sqlx::PgPool;

/// The stream-led index on `created_at`.
pub(crate) const CREATED_AT_INDEX: &str = "idx_attribute_history_stream_created_at";

/// The name of the copy of [`CREATED_AT_INDEX`] on `chunk`. `TimescaleDB`
/// names the copy of a hypertable's index on a chunk after the chunk and the
/// index.
pub(crate) fn chunk_copy(chunk: &RowstoreChunk) -> String {
    format!("{}_{CREATED_AT_INDEX}", chunk.name)
}

/// What the catalogue holds of one index.
#[derive(Debug, PartialEq, Eq)]
struct IndexShape {
    /// Whether the index carries no predicate, so it holds every row of its
    /// relation.
    holds_every_row: bool,
    /// The `CREATE INDEX` statement that rebuilds it.
    definition: String,
}

/// The shape [`CREATED_AT_INDEX`] or a copy of it, named `index`, takes on
/// `schema.relation` once it holds every row.
fn every_row_index(schema: &str, relation: &str, index: &str) -> IndexShape {
    IndexShape {
        holds_every_row: true,
        definition: format!("CREATE INDEX {index} ON {schema}.{relation} USING btree (stream_key, created_at)"),
    }
}

/// What the catalogue holds of the index `index` in `schema`, `None` when the
/// schema holds no such index.
async fn index_shape(pool: &PgPool, schema: &str, index: &str) -> Result<Option<IndexShape>, UpgradeTestError> {
    let (described, relation, namespace) = (|| name("described"), || name("relation"), || name("namespace"));
    let select = Query::select()
        .expr(Expr::col((described(), name("indpred"))).is_null())
        .expr(index_definition(Expr::col((described(), name("indexrelid")))))
        .from_as(name("pg_index"), described())
        .join_as(
            JoinType::InnerJoin,
            PgClass::Table,
            relation(),
            Expr::col((relation(), PgClass::Oid)).equals((described(), name("indexrelid"))),
        )
        .join_as(
            JoinType::InnerJoin,
            PgNamespace::Table,
            namespace(),
            Expr::col((namespace(), PgNamespace::Oid)).equals((relation(), PgClass::Relnamespace)),
        )
        .and_where(Expr::col((namespace(), PgNamespace::Nspname)).eq(schema))
        .and_where(Expr::col((relation(), PgClass::Relname)).eq(index))
        .to_owned();
    let shape = select.to_query_as::<(bool, String)>().fetch_optional(pool).await?;
    Ok(shape.map(|(holds_every_row, definition)| IndexShape { holds_every_row, definition }))
}

async fn the_created_at_index_holds_every_row_on_history_its_rowstore_chunk_and_a_snapshot_branch(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let StoredHistory { mut database, snapshot, .. } = stored_history(release).await?;

    database.migrate_to_current().await?;

    assert_eq!(
        index_shape(database.pool(), "public", CREATED_AT_INDEX).await?,
        Some(every_row_index("public", "attribute_history", CREATED_AT_INDEX))
    );
    let chunks = rowstore_history_chunks(database.pool()).await?;
    assert_eq!(chunks.len(), 1, "{chunks:?}");
    for chunk in &chunks {
        let copy = chunk_copy(chunk);
        assert_eq!(
            index_shape(database.pool(), &chunk.schema, &copy).await?,
            Some(every_row_index(&chunk.schema, &chunk.name, &copy))
        );
    }
    let branch = snapshot_schema_name(snapshot, SnapshotBranch::Published);
    assert_eq!(
        index_shape(database.pool(), &branch, CREATED_AT_INDEX).await?,
        Some(every_row_index(&branch, "attribute_history", CREATED_AT_INDEX))
    );
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_1!(the_created_at_index_holds_every_row_on_history_its_rowstore_chunk_and_a_snapshot_branch);
