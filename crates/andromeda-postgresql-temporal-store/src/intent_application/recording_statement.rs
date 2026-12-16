//! The statement recording the attribute entries of an application: the
//! streams their grains lack, their history rows, the activity horizons of
//! their Evolutions, and the extents, shape masks and buckets of `observedAt`
//! of the streams they extend.
//!
//! The recorded entries are read once, into one materialized relation of the
//! history rows they become, and every write of the recording reads that
//! relation or the same rows keyed by their stream: the stream insert, the
//! history insert, the horizon raise, one update growing the extent and the
//! shape mask of each stream together, and the bucket growth. Only the
//! statement recording the entries reads their values, so a bound source sends
//! them to no other statement of the application. The writes run in one
//! statement, so each reads the catalogue as the statement's snapshot holds it
//! and none sees the rows another inserts: a stream the statement inserts is
//! seeded complete, and the growth, which cannot see it, has nothing to add to
//! it.
//!
//! Each row takes the stream the snapshot holds for its grain, else the one
//! the statement inserts. That needs every stream the statement does not
//! insert in its snapshot. The application's caller holds the identity row of
//! every Entity the source records history for, and every statement inserting
//! a stream runs in an application holding the identity row of the stream's
//! Entity, so no other transaction inserts a stream of these Entities while
//! the statement runs. A stream the snapshot lacked would leave its history
//! row without a stream, which the history's own constraint refuses.

use crate::{
    horizon_raise::{horizon_raise_statement, project_horizon},
    intent_application::{
        catalog_statements::untyped_observations_statement,
        evolution_upsert::{Evolved, NewTypes, OldTypes},
        history_statements::with_scope_history,
        recorded_entries::{FoundStream, LatestInstant, held_rows, recorded_rows},
        staged_source::StagedSource,
        stream_growth::stream_growth_statement,
        stream_insertion::{inserted_streams, with_missing_streams},
    },
    stream_bucket_growth::bucket_growth_statement,
};
use andromeda_postgresql_schema::{
    current::Entities,
    temporal::{AttributeHistory, TemporalAttributeStreams, TemporalStreamBuckets},
};
use andromeda_postgresql_seaquery::branch::qualified;
use andromeda_postgresql_stored_form::{evolution_horizon::horizon_of, history_entry_values::attribute_value_columns};
use andromeda_postgresql_temporal_query::alias::{Ah, Te};
use sea_query::{
    Asterisk,
    CommonTableExpression,
    Condition,
    DynIden,
    Expr,
    ExprTrait,
    Func,
    Iden,
    InsertStatement,
    IntoIden,
    IntoTableRef,
    JoinType,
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

/// The history insert of a statement whose query answers something else,
/// `recorded_history`, whose only purpose is to run.
#[derive(Iden, Clone, Copy)]
#[iden = "recorded_history"]
pub(crate) struct RecordedHistory;

/// The recorded rows each beside the key of its stream, `keyed`.
#[derive(Iden, Clone, Copy)]
#[iden = "keyed"]
struct Keyed;

/// The streams the statement inserted, as their keys and grains, `inserted`.
#[derive(Iden, Clone, Copy)]
#[iden = "inserted"]
struct Inserted;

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
fn rows_of(rows: impl IntoTableRef) -> SelectStatement {
    Query::select().from_as(rows, Ah).take()
}

/// Add to `with`, over the rows of `recorded` ([`Recorded`]), the streams of
/// the grains among them the snapshot holds none of ([`with_missing_streams`]),
/// the rows keyed by the stream found or inserted, and every write of the
/// recording but the history insert ([`with_recording_writes`]). `with` holds
/// `recorded` and the evolutions the census counts the inserted streams under,
/// `evolved`, already.
///
/// # Errors
///
/// Returns [`SeaQueryError`] when a write cannot be built.
pub(crate) fn with_keyed_recording(with: &mut WithClause, schema: Option<&DynIden>) -> Result<(), SeaQueryError> {
    with_missing_streams(with, rows_of(Recorded), schema)?;
    with.cte(CommonTableExpression::new().table_name(Keyed).query(keyed_rows()).materialized(true).to_owned());
    with_recording_writes(with, Keyed, schema)
}

/// Every recorded row beside the key of the stream of its grain: the one the
/// snapshot holds, else the one the statement inserted.
fn keyed_rows() -> SelectStatement {
    let grain = |column: TemporalAttributeStreams| Expr::col((Inserted, column)).equals((Recorded, column));
    Query::select()
        .column((Recorded, Asterisk))
        .expr_as(
            Func::coalesce([Expr::col((Recorded, FoundStream)), Expr::col((Inserted, TemporalAttributeStreams::StreamKey))]),
            AttributeHistory::StreamKey,
        )
        .from(Recorded)
        .join_subquery(
            JoinType::LeftJoin,
            inserted_streams(),
            Inserted,
            Condition::all()
                .add(grain(TemporalAttributeStreams::EntityKey))
                .add(grain(TemporalAttributeStreams::AttributeNameKey))
                .add(grain(TemporalAttributeStreams::DatasetKey)),
        )
        .take()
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
fn with_recording_writes<R: Iden + Copy + 'static>(with: &mut WithClause, rows: R, schema: Option<&DynIden>) -> Result<(), SeaQueryError> {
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
fn history_insert(schema: Option<&DynIden>, mut rows: SelectStatement) -> Result<InsertStatement, SeaQueryError> {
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

/// The insert of the history rows [`with_keyed_recording`] keyed.
///
/// # Errors
///
/// As [`history_insert`].
pub(crate) fn keyed_history_insert(schema: Option<&DynIden>) -> Result<InsertStatement, SeaQueryError> {
    history_insert(schema, rows_of(Keyed))
}

/// The evolutions the recorded rows extend, under the columns of `evolved`
/// the stream census reads: the key of each identity row, and the types it
/// holds as both `new_types` and `old_types`.
///
/// The statements before the recording wrote the evolutions and counted the
/// streams an evolution held under each type it gained, so a stream the
/// recording inserts counts under every type its evolution holds now.
fn held_evolutions(schema: Option<&DynIden>) -> SelectStatement {
    let mut recorded = Query::select();
    recorded.column((Recorded, Entities::EntityKey)).from(Recorded);
    let types = || Expr::col((Te, Entities::EvolutionTypeNameKeys));
    Query::select()
        .column((Te, Entities::EntityKey))
        .expr(types())
        .expr(types())
        .from_as(qualified(schema, Entities::Table), Te)
        .and_where(Expr::col((Te, Entities::EntityKey)).in_subquery(recorded.take()))
        .take()
}

/// Record every attribute entry of the source in one statement over one
/// materialized relation of the history rows they become ([`held_rows`]):
/// the streams their grains lack, the history rows and the writes they cause
/// ([`with_keyed_recording`]), with the Scope rows of the source
/// ([`with_scope_history`]). A guarded statement answers whether an intent of
/// its Entities is queued
/// ([`QueueGuard::answered`](crate::intent_application::queue_guard::QueueGuard::answered)).
///
/// It runs after the statements that wrote the evolutions, so it reads every
/// evolution from its identity row, and inserts the stream of every grain any
/// intent of the source extends, whether it states types or not.
///
/// # Errors
///
/// Returns [`SeaQueryError`] when a write cannot be built.
pub(crate) fn recording_statement(source: &StagedSource, schema: Option<&DynIden>) -> Result<WithQuery, SeaQueryError> {
    let mut with = recording_writes(source, schema)?;
    Ok(match source.guard() {
        Some(guard) => {
            with_history_insert(&mut with, schema)?;
            with.query(guard.answered(None))
        }
        None => with.query(keyed_history_insert(schema)?),
    })
}

/// The recording of [`recording_statement`], answering the intents that
/// observe an Entity which has no Temporal Evolution and state no type to
/// create one with ([`untyped_observations_statement`]), and with them, when
/// guarded, whether an intent of its Entities is queued.
///
/// An application holding such an intent is refused as a whole, its
/// transaction with it, so what the recording wrote beside the answer is
/// undone. The recording reads entries only of Entities holding an Evolution,
/// so it records none of a refused intent. The refusal reads the evolutions
/// the statements before it wrote, as it would in a statement of its own.
///
/// # Errors
///
/// Returns [`SeaQueryError`] when a write cannot be built.
pub(crate) fn refusing_recording_statement(source: &StagedSource, schema: Option<&DynIden>) -> Result<WithQuery, SeaQueryError> {
    let mut with = recording_writes(source, schema)?;
    with_history_insert(&mut with, schema)?;
    let refused = untyped_observations_statement(source, schema);
    Ok(with.query(match source.guard() {
        Some(guard) => guard.answered(Some(refused)),
        None => refused,
    }))
}

/// Every write of the recording but the history insert, over the rows of
/// `recorded` and the evolutions they extend under `evolved`.
///
/// # Errors
///
/// Returns [`SeaQueryError`] when a write cannot be built.
fn recording_writes(source: &StagedSource, schema: Option<&DynIden>) -> Result<WithClause, SeaQueryError> {
    let mut with = WithClause::new();
    with.cte(
        CommonTableExpression::new()
            .table_name(Recorded)
            .query(held_rows(source, schema))
            .materialized(true)
            .to_owned(),
    )
    .cte(
        CommonTableExpression::new()
            .table_name(Evolved)
            .columns([Entities::EntityKey.into_iden(), NewTypes.into_iden(), OldTypes.into_iden()])
            .query(held_evolutions(schema))
            .to_owned(),
    );
    with_keyed_recording(&mut with, schema)?;
    with_scope_history(&mut with, source, schema)?;
    Ok(with)
}

/// Add to `with` the history insert as [`RecordedHistory`], for a statement
/// whose query answers something else.
///
/// # Errors
///
/// As [`history_insert`].
fn with_history_insert(with: &mut WithClause, schema: Option<&DynIden>) -> Result<(), SeaQueryError> {
    with.cte(
        CommonTableExpression::new()
            .table_name(RecordedHistory)
            .query(keyed_history_insert(schema)?)
            .to_owned(),
    );
    Ok(())
}

/// The `attribute_history` row of every attribute entry of the source alone,
/// for a source whose evolutions and streams the caller wrote and whose
/// recording writes nothing else.
///
/// # Errors
///
/// Returns [`SeaQueryError`] when the insert cannot be built.
pub(crate) fn history_statement(source: &StagedSource, schema: Option<&DynIden>) -> Result<InsertStatement, SeaQueryError> {
    history_insert(schema, Query::select().from_subquery(recorded_rows(source, schema), Ah).take())
}
