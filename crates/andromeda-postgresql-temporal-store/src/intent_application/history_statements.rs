//! The history rows, stream extents, buckets and shape masks, Scope rows and
//! instance claims an application records from the entries of its source.
//!
//! Each statement joins the entries to their Entity's Temporal Evolution, so an
//! entry of an Entity without one records nothing; the catalogue statements
//! ran first and refused the only entries that would have needed one. An
//! attribute entry is read only when the application records it: the end of
//! an instance of an evolution the application created before every intent
//! of its Entity stating types records nothing, as applying the intents one
//! after the other leaves it.

use crate::{
    horizon_raise::{horizon_raise_statement, project_horizon},
    intent_application::{
        deletion_judgement::{created_by_application, ended_before_evolution},
        intent_source::{
            E,
            I,
            StagedSource,
            attribute_entry,
            entry,
            entry_kind_in,
            intent,
            intent_entity_key,
            latest_entry_instant,
            source_entries,
            write_ordinal,
        },
        scope_judgement::recorded_scope_entry,
    },
    stream_bucket_growth::bucket_growth_statement,
    stream_shape_growth::shape_growth_statement,
};
use andromeda_postgresql_schema::{
    current::Entities,
    queue::TemporalAppendIntents,
    temporal::{AttributeHistory, AttributeHistoryInstanceClaims, ScopeHistory, TemporalAttributeStreams, TemporalStreamBuckets},
    temporal_intent::TemporalEntry,
};
use andromeda_postgresql_seaquery::{
    branch::qualified,
    postgis::{bounding_box_contains, st_collect, st_envelope},
    postgis_envelope::{has_bounding_box, planar_box_of_rows},
};
use andromeda_postgresql_stored_form::{
    entity_sides::holds_evolution,
    evolution_horizon::horizon_of,
    history_entry_values::{attribute_entry_values, recorded_extent, scope_entry_values},
};
use andromeda_postgresql_stored_values::temporal_entry_kind::TemporalEntryKind;
use andromeda_postgresql_temporal_query::alias::{Ah, S, Te};
use sea_query::{
    Condition,
    DeleteStatement,
    DynIden,
    Expr,
    ExprTrait,
    Func,
    Iden,
    InsertStatement,
    IntoIden,
    JoinType,
    OnConflict,
    Query,
    SelectStatement,
    SimpleExpr,
    TableRef,
    UpdateStatement,
    error::Error as SeaQueryError,
};

/// The sibling-stream alias the instance replacement searches, `s2`.
#[derive(Iden, Clone, Copy)]
#[iden = "s2"]
struct S2;

/// The alias of the box each stream's entries span, `grown`.
#[derive(Iden, Clone, Copy)]
#[iden = "grown"]
struct Grown;

/// The box one stream's entries span, `extent`.
#[derive(Iden, Clone, Copy)]
#[iden = "extent"]
struct Extent;

/// The entries of `kinds` of Entities with a Temporal Evolution, the
/// evolution under `te`. An identity row holding a current state alone has
/// none: its Entity records no history until an intent stating types brings
/// the Evolution into being.
fn entries_with_evolution(source: &StagedSource<'_>, schema: Option<&DynIden>, kinds: SimpleExpr) -> SelectStatement {
    let mut select = Query::select();
    source_entries(&mut select, source);
    select
        .from_as(qualified(schema, Entities::Table), Te)
        .and_where(Expr::col((Te, Entities::Id)).equals((I, TemporalAppendIntents::EntityId)))
        .and_where(holds_evolution(Te))
        .and_where(kinds);
    select
}

/// The attribute entries the application records, the evolution under `te`.
fn recorded_attribute_entries(source: &StagedSource<'_>, schema: Option<&DynIden>) -> SelectStatement {
    let mut select = entries_with_evolution(source, schema, attribute_entry());
    select.and_where(ended_before_evolution(created_by_application(source)).not());
    select
}

/// The attribute entries the application records beside the key of the
/// stream each extends, under `s`.
///
/// Each entry's stream is looked up on its own by its whole grain, behind
/// `OFFSET 0`. The planner estimates the entries of an intent at a handful
/// whatever their number, and the streams of one Entity from statistics that
/// can count a few per Entity. Merged into the statement, the lookup lets it
/// read every stream of the Entity by its key alone and test each against
/// every entry, so 50,000 instances of one attribute cost 2.5 billion
/// comparisons. Fenced, the lookup is one index probe per entry.
fn entries_with_stream(source: &StagedSource<'_>, schema: Option<&DynIden>) -> SelectStatement {
    let mut stream = Query::select();
    stream
        .column((S, TemporalAttributeStreams::StreamKey))
        .from_as(qualified(schema, TemporalAttributeStreams::Table), S)
        .and_where(Expr::col((S, TemporalAttributeStreams::EntityKey)).equals((Te, Entities::EntityKey)))
        .and_where(Expr::col((S, TemporalAttributeStreams::AttributeNameKey)).equals((E, TemporalEntry::AttributeNameKey)))
        .and_where(Expr::col((S, TemporalAttributeStreams::DatasetKey)).eq(entry(TemporalEntry::DatasetKey)))
        .offset(0);
    let mut select = recorded_attribute_entries(source, schema);
    select.join_lateral(JoinType::Join, stream, S, SimpleExpr::from(true));
    select
}

/// The attribute entries the application records that carry a
/// client-supplied `instanceId`.
fn verbatim_entries(source: &StagedSource<'_>, schema: Option<&DynIden>) -> SelectStatement {
    let mut select = recorded_attribute_entries(source, schema);
    select.and_where(entry(TemporalEntry::VerbatimInstanceId).is_not_null());
    select
}

/// The history rows the entries replace, by stream, write clock and
/// `instanceId`: a client that supplied its own `instanceId` (clause 4.5.7)
/// names one instance of the attribute across every `datasetId`, so the row
/// holding it on any sibling stream goes first.
pub(crate) fn replaced_instances_statement(source: &StagedSource<'_>, schema: Option<&DynIden>) -> SelectStatement {
    let mut replaced = verbatim_entries(source, schema);
    replaced
        .column((AttributeHistory::Table, AttributeHistory::StreamKey))
        .column((AttributeHistory::Table, AttributeHistory::RecordedAt))
        .column((AttributeHistory::Table, AttributeHistory::VerbatimInstanceId))
        .from_as(qualified(schema, TemporalAttributeStreams::Table), S2)
        .from(qualified(schema, AttributeHistory::Table))
        .and_where(Expr::col((S2, TemporalAttributeStreams::EntityKey)).eq(intent_entity_key(schema)))
        .and_where(Expr::col((S2, TemporalAttributeStreams::AttributeNameKey)).equals((E, TemporalEntry::AttributeNameKey)))
        .and_where(Expr::col((AttributeHistory::Table, AttributeHistory::StreamKey)).equals((S2, TemporalAttributeStreams::StreamKey)))
        .and_where(Expr::col((AttributeHistory::Table, AttributeHistory::VerbatimInstanceId)).equals((E, TemporalEntry::VerbatimInstanceId)));
    replaced
}

/// Release the instance claims the entries are about to stake again,
/// so a replacement is not refused as a conflict with the instance it
/// replaces.
pub(crate) fn released_claims_statement(source: &StagedSource<'_>, schema: Option<&DynIden>) -> DeleteStatement {
    let mut released = verbatim_entries(source, schema);
    released
        .expr(Expr::val(1))
        .and_where(Expr::col((AttributeHistoryInstanceClaims::Table, AttributeHistoryInstanceClaims::EntityKey)).eq(intent_entity_key(schema)))
        .and_where(
            Expr::col((AttributeHistoryInstanceClaims::Table, AttributeHistoryInstanceClaims::AttributeNameKey)).equals((E, TemporalEntry::AttributeNameKey)),
        )
        .and_where(
            Expr::col((AttributeHistoryInstanceClaims::Table, AttributeHistoryInstanceClaims::VerbatimInstanceId))
                .equals((E, TemporalEntry::VerbatimInstanceId)),
        );
    Query::delete()
        .from_table(qualified(schema, AttributeHistoryInstanceClaims::Table))
        .and_where(Expr::exists(released))
        .to_owned()
}

/// Stake a claim on every `(entity, attribute, instanceId)` the entries
/// carry; the claims' primary key refuses two instances of one attribute
/// naming one `instanceId`, within the source or against another writer, so
/// the insert carries no `ON CONFLICT`.
pub(crate) fn claims_statement(source: &StagedSource<'_>, schema: Option<&DynIden>) -> Result<InsertStatement, SeaQueryError> {
    let mut select = verbatim_entries(source, schema);
    select
        .column((Te, Entities::EntityKey))
        .expr(entry(TemporalEntry::AttributeNameKey))
        .expr(entry(TemporalEntry::VerbatimInstanceId));
    let mut statement = Query::insert();
    statement
        .into_table(qualified(schema, AttributeHistoryInstanceClaims::Table))
        .columns([
            AttributeHistoryInstanceClaims::EntityKey,
            AttributeHistoryInstanceClaims::AttributeNameKey,
            AttributeHistoryInstanceClaims::VerbatimInstanceId,
        ])
        .select_from(select)?;
    Ok(statement)
}

/// The `attribute_history` row of every attribute entry, numbered from its
/// intent's base ordinal.
///
/// The values are the ones a temporal read of the live branch projects from
/// the entry while it is still queued. The insert carries no conflict target:
/// every path that applies entries applies them exactly once, in the
/// transaction that records the write or that removes its queued intents
/// under their lease.
pub(crate) fn history_statement(source: &StagedSource<'_>, schema: Option<&DynIden>) -> Result<InsertStatement, SeaQueryError> {
    let (value_columns, values): (Vec<AttributeHistory>, Vec<SimpleExpr>) = attribute_entry_values(entry).into_iter().unzip();
    let mut select = entries_with_stream(source, schema);
    select
        .expr(intent(TemporalAppendIntents::RecordedAt))
        .expr(intent(TemporalAppendIntents::WriteId))
        .column((S, TemporalAttributeStreams::StreamKey))
        .expr(write_ordinal())
        .exprs(values);
    let mut statement = Query::insert();
    statement
        .into_table(qualified(schema, AttributeHistory::Table))
        .columns(
            [
                AttributeHistory::RecordedAt,
                AttributeHistory::WriteId,
                AttributeHistory::StreamKey,
                AttributeHistory::WriteOrdinal,
            ]
            .into_iter()
            .chain(value_columns),
        )
        .select_from(select)?;
    Ok(statement)
}

/// Raise the activity horizon of every Evolution an attribute entry of the
/// source records an instance of to cover the instants the entry records on
/// each time axis (clause 4.11), so every instant its history holds stays at or
/// before its horizon.
pub(crate) fn horizon_statement(source: &StagedSource<'_>, schema: Option<&DynIden>) -> UpdateStatement {
    let mut reached = recorded_attribute_entries(source, schema);
    reached.column((Te, Entities::EntityKey)).group_by_col((Te, Entities::EntityKey));
    project_horizon(&mut reached, horizon_of(Func::max(latest_entry_instant()).into()));
    horizon_raise_statement(qualified(schema, Entities::Table), reached)
}

/// Grow the extent of every stream an entry of the source records a geometry
/// on to cover it.
///
/// The 2D box each stream's entries span is taken from the great-circle reach
/// each history row stores, else from its written geometry, so the extent
/// covers what was recorded as `near` reads it. The reach also bounds the
/// repaired form a spatial predicate judges, which `ST_MakeValid` builds by
/// adding vertices on the written edges. An empty geometry has no box and
/// grows nothing. A stream whose extent already covers the box is left alone,
/// so a write inside it updates no row. An extent never shrinks: one too large
/// still holds every geometry of its stream.
pub(crate) fn extent_growth_statement(source: &StagedSource<'_>, schema: Option<&DynIden>) -> UpdateStatement {
    let geometry = recorded_extent(entry);
    let mut grown = entries_with_stream(source, schema);
    grown
        .column((S, TemporalAttributeStreams::StreamKey))
        .expr_as(planar_box_of_rows(geometry), Extent)
        .and_where(entry(TemporalEntry::ValueGeometry).is_not_null())
        .and_where(has_bounding_box(entry(TemporalEntry::ValueGeometry)))
        .group_by_col((S, TemporalAttributeStreams::StreamKey));
    let extent = || Expr::col((TemporalAttributeStreams::Table, TemporalAttributeStreams::ValueExtent));
    let box_of = || Expr::col((Grown, Extent));
    Query::update()
        .table(qualified(schema, TemporalAttributeStreams::Table))
        .value(TemporalAttributeStreams::ValueExtent, st_envelope(st_collect(extent(), box_of())))
        .from(TableRef::SubQuery(Box::new(grown), Grown.into_iden()))
        .and_where(Expr::col((TemporalAttributeStreams::Table, TemporalAttributeStreams::StreamKey)).equals((Grown, TemporalAttributeStreams::StreamKey)))
        .cond_where(Condition::any().add(extent().is_null()).add(bounding_box_contains(extent(), box_of()).not()))
        .to_owned()
}

/// Grow the bucket of `observedAt` of every stream an entry of the source
/// records a geometry on by the box of that geometry's reach, else of the
/// geometry, in the transaction that records the history row, so a temporal
/// geo-query (clause 5.7.4.4 step S3) reading its candidates through the
/// buckets finds the row once it is recorded.
///
/// The entries are read as the history rows they become: the stream, the
/// write clock of their intent, and the `observedAt`, geometry and reach the
/// history insert records as each entry holds them.
///
/// # Errors
///
/// Returns [`SeaQueryError`] when the insert cannot be built.
pub(crate) fn stream_buckets_statement(source: &StagedSource<'_>, schema: Option<&DynIden>) -> Result<InsertStatement, SeaQueryError> {
    let mut entries = entries_with_stream(source, schema);
    entries
        .column((S, TemporalAttributeStreams::StreamKey))
        .expr_as(entry(TemporalEntry::AttributeNameKey), TemporalStreamBuckets::AttributeNameKey)
        .expr_as(intent(TemporalAppendIntents::RecordedAt), AttributeHistory::RecordedAt)
        .expr_as(entry(TemporalEntry::ObservedAt), AttributeHistory::ObservedAt)
        .expr_as(entry(TemporalEntry::ValueGeometry), AttributeHistory::ValueGeometry)
        .expr_as(entry(TemporalEntry::ValueGeometryReach), AttributeHistory::ValueGeometryReach);
    let rows = Query::select().from_subquery(entries, Ah).take();
    bucket_growth_statement(
        qualified(schema, TemporalStreamBuckets::Table),
        rows,
        Expr::col((Ah, TemporalStreamBuckets::AttributeNameKey)),
    )
}

/// Grow the shape mask of every stream an attribute entry of the source
/// records an instance on by the combination of family and value shape that
/// instance carries.
///
/// The combination is projected from the values the history insert writes,
/// so the mask names exactly the shapes the stream's rows carry.
pub(crate) fn stream_shapes_statement(source: &StagedSource<'_>, schema: Option<&DynIden>) -> UpdateStatement {
    let mut entries = entries_with_stream(source, schema);
    entries.column((S, TemporalAttributeStreams::StreamKey));
    for (column, value) in attribute_entry_values(entry) {
        entries.expr_as(value, column);
    }
    let rows = Query::select().from_subquery(entries, Ah).take();
    shape_growth_statement(qualified(schema, TemporalAttributeStreams::Table), rows)
}

/// The Scope entries of Entities with a Temporal Evolution, events and
/// assertions alike.
fn scope_entries(source: &StagedSource<'_>, schema: Option<&DynIden>) -> SelectStatement {
    entries_with_evolution(
        source,
        schema,
        entry_kind_in(&[TemporalEntryKind::Scope.code(), TemporalEntryKind::ScopeAssertion.code()]),
    )
}

/// The `scope_history` row of every Scope entry the application records
/// (clause 4.18), with the values a temporal read of the live branch projects
/// from the entry while it is still queued: every event, and every assertion
/// of a Scope not already in force at its write.
///
/// The conflict target is the write identity, which is what names a Scope
/// row: clause 4.5.6 gives the temporal Scope no `instanceId`. An entry
/// recorded once is never recorded twice.
pub(crate) fn scope_history_statement(source: &StagedSource<'_>, schema: Option<&DynIden>) -> Result<InsertStatement, SeaQueryError> {
    let (value_columns, values): (Vec<ScopeHistory>, Vec<SimpleExpr>) = scope_entry_values(entry).into_iter().unzip();
    let mut select = scope_entries(source, schema);
    select
        .cond_where(recorded_scope_entry(source, schema))
        .expr(intent(TemporalAppendIntents::RecordedAt))
        .column((Te, Entities::EntityKey))
        .expr(intent(TemporalAppendIntents::WriteId))
        .expr(write_ordinal())
        .exprs(values);
    let mut statement = Query::insert();
    statement
        .into_table(qualified(schema, ScopeHistory::Table))
        .columns(
            [
                ScopeHistory::RecordedAt,
                ScopeHistory::EntityKey,
                ScopeHistory::WriteId,
                ScopeHistory::WriteOrdinal,
            ]
            .into_iter()
            .chain(value_columns),
        )
        .select_from(select)?
        .on_conflict(
            OnConflict::columns([ScopeHistory::RecordedAt, ScopeHistory::WriteId, ScopeHistory::WriteOrdinal])
                .do_nothing()
                .to_owned(),
        );
    Ok(statement)
}
