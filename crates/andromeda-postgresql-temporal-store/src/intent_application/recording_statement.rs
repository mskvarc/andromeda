//! The statement recording the attribute entries of an application: their
//! history rows, the activity horizons of their Evolutions, and the extents,
//! shape masks and buckets of `observedAt` of the streams they extend.
//!
//! The recorded entries are read once, into one materialized relation of the
//! history rows they become, and every write of the recording reads that
//! relation: the history insert, the horizon raise, one update growing the
//! extent and the shape mask of each stream together, and the bucket growth.
//! The writes run in one statement, so each reads the catalogue as the
//! statement's snapshot holds it and none sees the rows another inserts,
//! which none of them needs.

use crate::{
    horizon_raise::{horizon_raise_statement, project_horizon},
    intent_application::{
        history_statements::with_scope_history,
        intent_source::StagedSource,
        recorded_entries::{LatestInstant, recorded_rows},
        stream_growth::stream_growth_statement,
    },
    stream_bucket_growth::bucket_growth_statement,
};
use andromeda_postgresql_schema::{
    current::Entities,
    temporal::{AttributeHistory, TemporalAttributeStreams, TemporalStreamBuckets},
};
use andromeda_postgresql_seaquery::branch::qualified;
use andromeda_postgresql_stored_form::{evolution_horizon::horizon_of, history_entry_values::attribute_value_columns};
use andromeda_postgresql_temporal_query::alias::Ah;
use sea_query::{
    CommonTableExpression,
    DynIden,
    Expr,
    Func,
    Iden,
    InsertStatement,
    IntoTableRef,
    Query,
    SelectStatement,
    WithClause,
    WithQuery,
    error::Error as SeaQueryError,
};

/// The history rows the application records, read once, `recorded`.
#[derive(Iden, Clone, Copy)]
#[iden = "recorded"]
pub(crate) struct Recorded;

/// The horizon raise of the Evolutions the rows record instances of,
/// `raised_horizons`, whose only purpose is to run.
#[derive(Iden, Clone, Copy)]
#[iden = "raised_horizons"]
struct RaisedHorizons;

/// The growth of the extents and shape masks of the rows' streams,
/// `grown_streams`, whose only purpose is to run.
#[derive(Iden, Clone, Copy)]
#[iden = "grown_streams"]
struct GrownStreams;

/// The growth of the buckets of the rows' streams, `grown_buckets`, whose
/// only purpose is to run.
#[derive(Iden, Clone, Copy)]
#[iden = "grown_buckets"]
struct GrownBuckets;

/// The rows of the relation `rows`, under `ah`, selecting nothing yet.
pub(crate) fn rows_of(rows: impl IntoTableRef) -> SelectStatement {
    Query::select().from_as(rows, Ah).take()
}

/// Add to `with` every write of the recording but the history insert over the
/// history rows of the relation `rows`, each beside the key of its Entity and
/// its attribute, the geometry its stream's extent grows by and its latest
/// instant.
///
/// The horizon of every Evolution the rows record an instance of is raised to
/// cover the instants they record on each time axis (clause 4.11), so every
/// instant its history holds stays at or before its horizon. The extent and
/// the shape mask of every stream the rows extend grow by what they record,
/// in one update, since PostgreSQL changes a row once per statement
/// ([`stream_growth_statement`]). The bucket of `observedAt` of every stream a
/// row records a geometry on grows by the box of that geometry's reach, else
/// of the geometry, so a temporal geo-query (clause 5.7.4.4 step S3) reading
/// its candidates through the buckets finds the row once it is recorded.
///
/// # Errors
///
/// Returns [`SeaQueryError`] when the bucket growth cannot be built.
pub(crate) fn with_recording_writes<R: Iden + Copy + 'static>(with: &mut WithClause, rows: R, schema: Option<&DynIden>) -> Result<(), SeaQueryError> {
    let mut reached = rows_of(rows);
    reached.column((Ah, Entities::EntityKey)).group_by_col((Ah, Entities::EntityKey));
    project_horizon(&mut reached, horizon_of(Func::max(Expr::col((Ah, LatestInstant))).into()));
    let buckets = bucket_growth_statement(
        qualified(schema, TemporalStreamBuckets::Table),
        rows_of(rows),
        Expr::col((Ah, TemporalStreamBuckets::AttributeNameKey)),
    )?;
    with.cte(
        CommonTableExpression::new()
            .table_name(RaisedHorizons)
            .query(horizon_raise_statement(qualified(schema, Entities::Table), reached))
            .to_owned(),
    )
    .cte(
        CommonTableExpression::new()
            .table_name(GrownStreams)
            .query(stream_growth_statement(qualified(schema, TemporalAttributeStreams::Table), rows_of(rows)))
            .to_owned(),
    )
    .cte(CommonTableExpression::new().table_name(GrownBuckets).query(buckets).to_owned());
    Ok(())
}

/// The insert of the `attribute_history` rows `rows` reads under `ah`, each
/// carrying its stream's key.
///
/// The values are the ones a temporal read of the live branch projects from
/// an entry while it is still queued. The insert carries no conflict target:
/// every path that applies entries applies them exactly once, in the
/// transaction that records the write or that removes its queued intents
/// under their lease.
///
/// # Errors
///
/// Returns [`SeaQueryError`] when the insert's columns and its select
/// disagree.
pub(crate) fn history_insert(schema: Option<&DynIden>, mut rows: SelectStatement) -> Result<InsertStatement, SeaQueryError> {
    let columns = || {
        [
            AttributeHistory::RecordedAt,
            AttributeHistory::WriteId,
            AttributeHistory::StreamKey,
            AttributeHistory::WriteOrdinal,
        ]
        .into_iter()
        .chain(attribute_value_columns())
    };
    rows.columns(columns().map(|column| (Ah, column)));
    let mut insert = Query::insert();
    insert
        .into_table(qualified(schema, AttributeHistory::Table))
        .columns(columns())
        .select_from(rows)?;
    Ok(insert)
}

/// Record every attribute entry of the source whose evolution and stream the
/// statements before it wrote, in one statement over one materialized
/// relation of the history rows they become ([`recorded_rows`]), with the
/// Scope rows of the source ([`with_scope_history`]).
///
/// # Errors
///
/// Returns [`SeaQueryError`] when a write cannot be built.
pub(crate) fn recording_statement(source: &StagedSource<'_>, schema: Option<&DynIden>) -> Result<WithQuery, SeaQueryError> {
    let mut with = WithClause::new();
    with.cte(
        CommonTableExpression::new()
            .table_name(Recorded)
            .query(recorded_rows(source, schema))
            .materialized(true)
            .to_owned(),
    );
    with_recording_writes(&mut with, Recorded, schema)?;
    with_scope_history(&mut with, source, schema)?;
    Ok(with.query(history_insert(schema, rows_of(Recorded))?))
}

/// The `attribute_history` row of every attribute entry of the source alone,
/// for a source whose evolutions and streams the caller wrote and whose
/// recording writes nothing else.
///
/// # Errors
///
/// Returns [`SeaQueryError`] when the insert cannot be built.
pub(crate) fn history_statement(source: &StagedSource<'_>, schema: Option<&DynIden>) -> Result<InsertStatement, SeaQueryError> {
    history_insert(schema, Query::select().from_subquery(recorded_rows(source, schema), Ah).take())
}
