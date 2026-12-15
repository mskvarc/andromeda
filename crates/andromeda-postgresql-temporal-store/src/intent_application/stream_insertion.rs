//! The streams the statement recording an application's attribute entries
//! inserts for the grains those entries extend and its snapshot holds none of.
//!
//! A stream is inserted complete: with the shape mask and the extent of the
//! instances the entries of its grain record. The growth in the same statement
//! reads the catalogue as the snapshot holds it, so it leaves the stream alone,
//! and the row is written once. A grain whose stream the snapshot holds is left
//! out before anything is aggregated, so a write extending only streams that
//! exist seeds no value and inserts nothing.

use crate::{
    intent_application::{
        evolution_upsert::{Created, Evolved, NewTypes, OldTypes},
        recorded_entries::{ExtentGeometry, FoundStream},
    },
    stream_census::{StreamChange, stream_census_change, typed_rows},
};
use andromeda_postgresql_schema::{
    current::Entities,
    queue::TemporalAppendIntents,
    temporal::{AttributeHistory, TemporalAttributeStreams},
};
use andromeda_postgresql_seaquery::{bit_string::bit_union_of_rows, branch::qualified, postgis_envelope::planar_box_of_rows};
use andromeda_postgresql_temporal_query::{
    alias::Ah,
    shape_mask::{no_shapes, recorded_combination},
};
use sea_query::{
    CommonTableExpression,
    DynIden,
    Expr,
    ExprTrait,
    Func,
    Iden,
    InsertStatement,
    IntoIden,
    JoinType,
    OnConflict,
    Order,
    Query,
    SelectStatement,
    SimpleExpr,
    UnionType,
    WithClause,
    error::Error as SeaQueryError,
};

/// The stream grains the entries of the evolved Entities extend that hold no
/// stream, `grains`.
#[derive(Iden, Clone, Copy)]
#[iden = "grains"]
struct Grains;

/// The insert of the streams of the evolutions the statement created,
/// `created_streams`.
#[derive(Iden, Clone, Copy)]
#[iden = "created_streams"]
struct CreatedStreams;

/// The insert of the streams of the evolutions that existed,
/// `existing_streams`.
#[derive(Iden, Clone, Copy)]
#[iden = "existing_streams"]
struct ExistingStreams;

/// The census change of the streams the statement inserted,
/// `stream_census`, whose only purpose is to run.
#[derive(Iden, Clone, Copy)]
#[iden = "stream_census"]
struct StreamCensus;

/// The first intent of the source holding an entry of a grain,
/// `first_intent`, a column of `grains`.
#[derive(Iden, Clone, Copy)]
#[iden = "first_intent"]
struct FirstIntent;

/// The lowest write ordinal of the grain's entries, `first_ordinal`, a column
/// of `grains`.
#[derive(Iden, Clone, Copy)]
#[iden = "first_ordinal"]
struct FirstOrdinal;

/// The grain a stream is keyed by.
const GRAIN_COLUMNS: [TemporalAttributeStreams; 3] = [
    TemporalAttributeStreams::EntityKey,
    TemporalAttributeStreams::AttributeNameKey,
    TemporalAttributeStreams::DatasetKey,
];

/// The catalogue columns a stream is inserted with beside its grain.
const SEEDED_COLUMNS: [TemporalAttributeStreams; 2] = [TemporalAttributeStreams::ShapeMask, TemporalAttributeStreams::ValueExtent];

/// What an insert of streams returns of each: its key and its grain.
const RETURNED_COLUMNS: [TemporalAttributeStreams; 4] = [
    TemporalAttributeStreams::StreamKey,
    TemporalAttributeStreams::EntityKey,
    TemporalAttributeStreams::AttributeNameKey,
    TemporalAttributeStreams::DatasetKey,
];

/// The arbiter of a stream insert: the grain as its unique constraint keys
/// it, and an insert of a stream already held writes nothing.
fn existing_grain_kept() -> OnConflict {
    OnConflict::columns(GRAIN_COLUMNS).do_nothing().to_owned()
}

/// The [`SEEDED_COLUMNS`] of the stream of each grain the rows `ah` are grouped
/// by: every combination of family and value shape the grain's instances
/// carry, a deletion carrying none, and the 2D box of every geometry they hold.
fn seeded_values(grains: &mut SelectStatement) {
    grains
        .expr(Func::coalesce([bit_union_of_rows(recorded_combination()), no_shapes()]))
        .expr(planar_box_of_rows(Expr::col((Ah, ExtentGeometry))));
}

/// Add to `with` the stream of every grain of the rows `rows` holding no
/// stream, as `created_streams` for an evolution the statement created and
/// as `existing_streams` for one that existed, and their census change, as
/// `stream_census`.
///
/// `rows` names the recorded rows `ah` and selects nothing yet. Each row is a
/// history row beside its Entity's key, its grain, whether the application
/// created its evolution, its intent's key and the stream the snapshot holds
/// for its grain, NULL where it holds none.
///
/// An evolution the application created is invisible to every other
/// transaction until this one commits, so no other writer can give it a
/// stream, and its streams are inserted without arbitration; a stream of an
/// evolution that existed may be another writer's, committed after the
/// statement's snapshot, so those arbitrate on the grain. The streams are
/// inserted in the order the history insert reaches their entries (intent,
/// then write ordinal), so the keys they are given ascend in that order and
/// the history rows extend every index led by `stream_key` at its right edge.
///
/// The streams it inserts are counted into the stream census under the types
/// `evolved` gives their evolution: its `new_types` for one the application
/// created, its `old_types` for one that existed. The fused statement's
/// `evolved` holds the types before and after its own writes, and the types an
/// existing evolution gained there are counted over all its streams once the
/// statement has run, the inserted ones among them. The sequenced recording's
/// holds each evolution's present types in both: the types it gained in the
/// application were counted over the streams it held before the recording.
///
/// # Errors
///
/// Returns [`SeaQueryError`] if a projection ever stops matching its column
/// list, which the fixed shapes here make unreachable.
pub(crate) fn with_missing_streams(with: &mut WithClause, mut rows: SelectStatement, schema: Option<&DynIden>) -> Result<(), SeaQueryError> {
    rows.columns(GRAIN_COLUMNS.map(|column| (Ah, column)))
        .column((Ah, Created))
        .expr(Func::min(Expr::col((Ah, TemporalAppendIntents::IntentKey))))
        .expr(Func::min(Expr::col((Ah, AttributeHistory::WriteOrdinal))));
    seeded_values(&mut rows);
    rows.and_where(Expr::col((Ah, FoundStream)).is_null())
        .group_by_columns(GRAIN_COLUMNS.map(|column| (Ah, column)))
        .group_by_col((Ah, Created));
    let created = || SimpleExpr::from(Expr::col((Grains, Created)));
    let mut existing_streams = streams_of(schema, created().not())?;
    existing_streams.on_conflict(existing_grain_kept());
    with.cte(
        CommonTableExpression::new()
            .table_name(Grains)
            .columns(
                GRAIN_COLUMNS
                    .map(IntoIden::into_iden)
                    .into_iter()
                    .chain([Created.into_iden(), FirstIntent.into_iden(), FirstOrdinal.into_iden()])
                    .chain(SEEDED_COLUMNS.map(IntoIden::into_iden)),
            )
            .query(rows)
            .to_owned(),
    )
    .cte(
        CommonTableExpression::new()
            .table_name(CreatedStreams)
            .query(streams_of(schema, created())?)
            .to_owned(),
    )
    .cte(CommonTableExpression::new().table_name(ExistingStreams).query(existing_streams).to_owned())
    .cte(
        CommonTableExpression::new()
            .table_name(StreamCensus)
            .query(stream_census_change(schema, census_rows(), StreamChange::Added)?)
            .to_owned(),
    );
    Ok(())
}

/// The insert of the streams of the `grains` rows `created` holds on, in the
/// order their entries are recorded, returning each one's key and grain.
fn streams_of(schema: Option<&DynIden>, created: SimpleExpr) -> Result<InsertStatement, SeaQueryError> {
    let mut select = Query::select();
    select
        .columns(GRAIN_COLUMNS.into_iter().chain(SEEDED_COLUMNS).map(|column| (Grains, column)))
        .from(Grains)
        .and_where(created)
        .order_by((Grains, FirstIntent), Order::Asc)
        .order_by((Grains, FirstOrdinal), Order::Asc);
    let mut insert = Query::insert();
    insert
        .into_table(qualified(schema, TemporalAttributeStreams::Table))
        .columns(GRAIN_COLUMNS.into_iter().chain(SEEDED_COLUMNS))
        .select_from(select)?
        .returning(Query::returning().columns(RETURNED_COLUMNS));
    Ok(insert)
}

/// The stream census rows of the streams [`with_missing_streams`] inserts:
/// those of an evolution the statement created under every type the
/// evolution has, those of one that existed under the types it held before.
fn census_rows() -> SelectStatement {
    let mut rows = typed_inserted(CreatedStreams, NewTypes);
    rows.union(UnionType::All, typed_inserted(ExistingStreams, OldTypes));
    rows
}

/// The census rows of the streams the insert `streams` returned, each under
/// every type of the evolution's `types` column.
fn typed_inserted<T: Iden + Copy + 'static>(streams: T, types: impl Iden + 'static) -> SelectStatement {
    let evolution = Query::select()
        .from(streams)
        .join(
            JoinType::Join,
            Evolved,
            Expr::col((Evolved, Entities::EntityKey)).equals((streams, TemporalAttributeStreams::EntityKey)),
        )
        .take();
    typed_rows(
        evolution,
        Expr::col((Evolved, types)),
        Expr::col((streams, TemporalAttributeStreams::AttributeNameKey)),
    )
}

/// The streams [`with_missing_streams`] inserted, each as its key and grain.
pub(crate) fn inserted_streams() -> SelectStatement {
    let mut streams = returned_by(CreatedStreams);
    streams.union(UnionType::All, returned_by(ExistingStreams));
    streams
}

/// What the insert `streams` returned.
fn returned_by<T: Iden + Copy + 'static>(streams: T) -> SelectStatement {
    Query::select().columns(RETURNED_COLUMNS.map(|column| (streams, column))).from(streams).take()
}
