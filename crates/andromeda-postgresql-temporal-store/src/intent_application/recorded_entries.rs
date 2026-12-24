//! The entries an application records, and the history rows its attribute
//! entries become.
//!
//! Every statement reading entries joins them to their Entity's Temporal
//! Evolution, so an entry of an Entity without one records nothing; the
//! catalogue statements ran first and refused the only entries that would
//! have needed one. An entry is read only when the application records it: the
//! end of an instance or of the Scope in an evolution the application created
//! before every intent of its Entity stating types records nothing, as
//! applying the intents one after the other leaves it.
//!
//! The recorded attribute entries are read once per statement as the
//! `attribute_history` rows they become, under the column names of that
//! table, beside what the other writes of the recording need of each row: its
//! Entity, attribute and grain, the stream its grain holds, the geometry its
//! stream's extent grows by and the latest instant its Evolution's horizon has
//! to cover.

use crate::intent_application::{
    deletion_judgement::{created_by_application, ended_before_evolution},
    evolution_upsert::{Created, Evolved},
    intent_source::{E, I, attribute_entry, entry, intent, latest_entry_instant, write_ordinal},
    staged_source::{StagedSource, source_entries},
};
use andromeda_postgresql_schema::{
    current::Entities,
    queue::TemporalAppendIntents,
    temporal::{AttributeHistory, TemporalAttributeStreams},
    temporal_intent::TemporalEntry,
};
use andromeda_postgresql_seaquery::branch::qualified;
use andromeda_postgresql_stored_form::{
    entity_sides::holds_evolution,
    history_entry_values::{attribute_entry_values, recorded_extent},
};
use andromeda_postgresql_temporal_query::alias::{S, Te};
use sea_query::{DynIden, Expr, ExprTrait, Iden, JoinType, Query, SelectStatement, SimpleExpr};

/// What an entry grows its stream's extent by, its recorded great-circle
/// reach else its geometry, `extent_geometry`.
#[derive(Iden, Clone, Copy)]
#[iden = "extent_geometry"]
pub(crate) struct ExtentGeometry;

/// The latest instant an entry holds on any clause 4.11 time axis,
/// `latest_instant`.
#[derive(Iden, Clone, Copy)]
#[iden = "latest_instant"]
pub(crate) struct LatestInstant;

/// The key of the stream the statement's snapshot holds for an entry's grain,
/// NULL where it holds none, `found_stream`.
#[derive(Iden, Clone, Copy)]
#[iden = "found_stream"]
pub(crate) struct FoundStream;

/// The entries of `kinds` of Entities with a Temporal Evolution, the
/// evolution under `te`. An identity row holding a current state alone has
/// none: its Entity records no history until an intent stating types brings
/// the Evolution into being.
pub(crate) fn entries_with_evolution(source: &StagedSource, schema: Option<&DynIden>, kinds: SimpleExpr) -> SelectStatement {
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
pub(crate) fn recorded_attribute_entries(source: &StagedSource, schema: Option<&DynIden>) -> SelectStatement {
    let mut select = entries_with_evolution(source, schema, attribute_entry());
    select.and_where(ended_before_evolution(created_by_application(source)).not());
    select
}

/// The stream of the grain of the entry under `e`, of the Entity whose key is
/// `entity_key`, as a lateral subquery projecting its `stream_key`.
///
/// Each entry's stream is looked up on its own by its whole grain, behind
/// `OFFSET 0`. The planner estimates the entries of an intent at a handful
/// whatever their number, and the streams of one Entity from statistics that
/// can count a few per Entity. Merged into the statement, the lookup lets it
/// read every stream of the Entity by its key alone and test each against
/// every entry, so 50,000 instances of one attribute cost 2.5 billion
/// comparisons. Fenced, the lookup is one index probe per entry.
fn stream_lookup(schema: Option<&DynIden>, entity_key: SimpleExpr) -> SelectStatement {
    let mut stream = Query::select();
    stream
        .column((S, TemporalAttributeStreams::StreamKey))
        .from_as(qualified(schema, TemporalAttributeStreams::Table), S)
        .and_where(Expr::col((S, TemporalAttributeStreams::EntityKey)).eq(entity_key))
        .and_where(Expr::col((S, TemporalAttributeStreams::AttributeNameKey)).equals((E, TemporalEntry::AttributeNameKey)))
        .and_where(Expr::col((S, TemporalAttributeStreams::DatasetKey)).eq(entry(TemporalEntry::DatasetKey)))
        .offset(0);
    stream
}

/// Project, from the entry under `e`, the history columns it records and the
/// geometry its stream's extent grows by, each under its column's name.
fn project_entry_values(select: &mut SelectStatement) {
    for (column, value) in attribute_entry_values(entry) {
        select.expr_as(value, column);
    }
    select.expr_as(recorded_extent(entry), ExtentGeometry);
}

/// Project the `attribute_history` row the entry under `e` of the intent
/// under `i` becomes, without its stream, beside its attribute, the geometry
/// its stream's extent grows by and its latest instant.
fn project_history_row(select: &mut SelectStatement) {
    select
        .expr_as(intent(TemporalAppendIntents::RecordedAt), AttributeHistory::RecordedAt)
        .expr_as(intent(TemporalAppendIntents::WriteId), AttributeHistory::WriteId)
        .expr_as(write_ordinal(), AttributeHistory::WriteOrdinal);
    project_entry_values(select);
    select
        .expr_as(latest_entry_instant(), LatestInstant)
        .expr_as(entry(TemporalEntry::AttributeNameKey), TemporalAttributeStreams::AttributeNameKey);
}

/// The history row of every attribute entry the application records, beside
/// the key of its Entity and the key of the stream it extends, for a source
/// whose streams the caller wrote: an entry whose grain has no stream records
/// nothing.
pub(crate) fn recorded_rows(source: &StagedSource, schema: Option<&DynIden>) -> SelectStatement {
    let mut select = recorded_attribute_entries(source, schema);
    project_history_row(&mut select);
    select
        .expr_as(Expr::col((Te, Entities::EntityKey)), TemporalAttributeStreams::EntityKey)
        .expr_as(Expr::col((S, TemporalAttributeStreams::StreamKey)), AttributeHistory::StreamKey)
        .join_lateral(
            JoinType::Join,
            stream_lookup(schema, Expr::col((Te, Entities::EntityKey))),
            S,
            SimpleExpr::from(true),
        );
    select
}

/// Project, beside the history row of the entry under `e`
/// ([`project_history_row`]), what the stream insert of the statement
/// recording it reads of the row: the key of its Entity, whether the
/// application created its evolution (`created`), its grain's `datasetId`,
/// its intent's key, and the key of the stream the statement's snapshot holds
/// for its grain ([`FoundStream`]), looked up under `s`.
fn project_recorded_row(select: &mut SelectStatement, entity_key: SimpleExpr, created: SimpleExpr) {
    project_history_row(select);
    select
        .expr_as(entity_key, TemporalAttributeStreams::EntityKey)
        .expr_as(created, Created)
        .expr_as(entry(TemporalEntry::DatasetKey), TemporalAttributeStreams::DatasetKey)
        .expr_as(intent(TemporalAppendIntents::IntentKey), TemporalAppendIntents::IntentKey)
        .expr_as(Expr::col((S, TemporalAttributeStreams::StreamKey)), FoundStream);
}

/// The history row of every attribute entry of the Entities under `evolved`
/// that the application records, as [`project_recorded_row`] projects it.
///
/// Every intent of such an Entity is read, the ones stating no type among
/// them, and the end of an instance of an evolution the statement created is
/// judged by the evolution's own row ([`ended_before_evolution`]).
pub(crate) fn evolved_rows(source: &StagedSource, schema: Option<&DynIden>) -> SelectStatement {
    let created = || Expr::col((Evolved, Created));
    let mut select = Query::select();
    project_recorded_row(&mut select, Expr::col((Evolved, Entities::EntityKey)), created());
    source_entries(&mut select, source);
    select
        .from(Evolved)
        .join_lateral(
            JoinType::LeftJoin,
            stream_lookup(schema, Expr::col((Evolved, Entities::EntityKey))),
            S,
            SimpleExpr::from(true),
        )
        .and_where(Expr::col((Evolved, Entities::Id)).equals((I, TemporalAppendIntents::EntityId)))
        .and_where(attribute_entry())
        .and_where(ended_before_evolution(created()).not());
    select
}

/// The history row of every attribute entry the application records, of
/// every Entity whose identity row holds its Temporal Evolution once the
/// statements before the recording have run, as [`project_recorded_row`]
/// projects it, the evolution under `te`.
///
/// The intents stating no type are read beside the others, so one statement
/// inserts the stream of every grain any of them extends.
pub(crate) fn held_rows(source: &StagedSource, schema: Option<&DynIden>) -> SelectStatement {
    let mut select = recorded_attribute_entries(source, schema);
    project_recorded_row(&mut select, Expr::col((Te, Entities::EntityKey)), created_by_application(source));
    select.join_lateral(
        JoinType::LeftJoin,
        stream_lookup(schema, Expr::col((Te, Entities::EntityKey))),
        S,
        SimpleExpr::from(true),
    );
    select
}
