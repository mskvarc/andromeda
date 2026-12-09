//! The temporal catalogue an application establishes before it records
//! history: the Temporal Evolutions, the refusal of an observation no
//! evolution can carry, and the streams the entries extend.

use crate::{
    intent_application::{
        deletion_judgement::{created_by_application, ended_before_evolution},
        evolution_upsert::{changed_evolutions, with_evolutions},
        intent_source::{E, I, StagedSource, attribute_entry, entry, intent, source_entries, source_intents},
        recorded_entries::{evolved_rows, project_entry_values},
        stream_insertion::{GRAIN_COLUMNS, SEEDED_COLUMNS, existing_grain_kept, seeded_values, with_missing_streams},
    },
    stream_census::counted_stream_addition,
};
use andromeda_postgresql_schema::{current::Entities, queue::TemporalAppendIntents, temporal::TemporalAttributeStreams, temporal_intent::TemporalEntry};
use andromeda_postgresql_seaquery::{branch::qualified, pg_array::has_elements, unnest::unnest_of};
use andromeda_postgresql_stored_form::{entity_sides::holds_evolution, tombstone::entry_carries_a_value};
use andromeda_postgresql_temporal_query::alias::{Ah, Te};
use sea_query::{Cond, DynIden, Expr, ExprTrait, Order, Query, SelectStatement, WithClause, WithQuery, error::Error as SeaQueryError};

/// The Temporal Evolution of every Entity an intent states types for, created
/// when it is missing and given every type those intents state that it lacks,
/// beside the stream of every attribute grain the entries of those Entities
/// extend that the statement's snapshot holds no stream of, returning each
/// evolution it created or gave a type, with whether it created it and the
/// types an existing one gained.
///
/// The end of an instance of an evolution the statement created extends no
/// stream when it comes before every intent of its Entity stating types: it
/// records nothing ([`ended_before_evolution`]).
///
/// Each entry looks its grain's stream up in the statement's snapshot, and
/// only the grains holding none are aggregated and inserted
/// ([`with_missing_streams`]), so a write extending streams that exist
/// inserts no stream. The streams read the evolution's key from what the
/// evolution insert returned, so an evolution another writer committed while
/// the statement ran still gets its streams, and a stream that writer
/// committed after the snapshot is kept by the insert's arbiter. An entry of
/// an Entity no intent states types for reaches none of them:
/// [`untyped_streams_statement`] writes its stream. The evolutions and the
/// type memberships a temporal type selection walks are written first, in the
/// same statement ([`with_evolutions`]).
///
/// The types an existing evolution gained are counted over all its streams
/// once the statement has run, when every stream another writer committed
/// before the upsert locked the row is visible
/// ([`gained_types_census`](crate::stream_census::gained_types_census)).
pub(crate) fn evolutions_and_streams_statement(source: &StagedSource<'_>, schema: Option<&DynIden>) -> Result<WithQuery, SeaQueryError> {
    let mut with = WithClause::new();
    with_evolutions(&mut with, source, schema)?;
    with_missing_streams(&mut with, Query::select().from_subquery(evolved_rows(source, schema), Ah).take(), schema)?;
    Ok(with.query(changed_evolutions()))
}

/// The intents that observe an Entity which has no Temporal Evolution and
/// state no type to create one with, each with its Entity.
///
/// Read after the evolutions are written, so an intent the same source gives
/// an evolution through an earlier typed intent is not among them. An intent
/// observes when it holds no entry or any entry that does not end an
/// instance: clause 4.5.1 requires only `id` and `type` of an Entity, so a
/// write observing one with no attribute still extends its evolution.
pub(crate) fn untyped_observations_statement(source: &StagedSource<'_>, schema: Option<&DynIden>) -> SelectStatement {
    let mut ends_nothing = Query::select();
    ends_nothing
        .expr(Expr::val(1))
        .from_function(unnest_of(intent(TemporalAppendIntents::Entries)), E)
        .and_where(entry_carries_a_value(E));
    let mut evolution = Query::select();
    evolution
        .expr(Expr::val(1))
        .from_as(qualified(schema, Entities::Table), Te)
        .and_where(Expr::col((Te, Entities::Id)).equals((I, TemporalAppendIntents::EntityId)))
        .and_where(holds_evolution(Te));
    let mut statement = Query::select();
    statement
        .expr(intent(TemporalAppendIntents::IntentKey))
        .expr(intent(TemporalAppendIntents::EntityId));
    source_intents(&mut statement, source);
    statement
        .and_where(has_elements(intent(TemporalAppendIntents::EntityTypeNameKeys)).not())
        .cond_where(
            Cond::any()
                .add(has_elements(intent(TemporalAppendIntents::Entries)).not())
                .add(Expr::exists(ends_nothing)),
        )
        .and_where(Expr::exists(evolution).not())
        .order_by((I, TemporalAppendIntents::IntentKey), Order::Asc);
    statement
}

/// The stream of every attribute grain the entries of the intents stating no
/// type extend, created when it is missing.
///
/// Read after the pre-check, in a snapshot of its own, so an evolution
/// another writer committed in the meantime is found, and counted into the
/// stream census under the types the evolution holds. An entry of an Entity
/// with no Temporal Evolution reaches no stream: the join to the identity
/// rows holding one drops it, which is how the end of an instance of an
/// evolution clause 5.6.16 already deleted records nothing. Neither does the
/// end of an instance of an evolution the application created before every
/// intent of its Entity stating types ([`ended_before_evolution`]).
pub(crate) fn untyped_streams_statement(source: &StagedSource<'_>, schema: Option<&DynIden>) -> Result<WithQuery, SeaQueryError> {
    let mut entries = Query::select();
    entries
        .expr_as(Expr::col((Te, Entities::EntityKey)), TemporalAttributeStreams::EntityKey)
        .expr_as(entry(TemporalEntry::AttributeNameKey), TemporalAttributeStreams::AttributeNameKey)
        .expr_as(entry(TemporalEntry::DatasetKey), TemporalAttributeStreams::DatasetKey);
    project_entry_values(&mut entries);
    source_entries(&mut entries, source);
    entries
        .from_as(qualified(schema, Entities::Table), Te)
        .and_where(Expr::col((Te, Entities::Id)).equals((I, TemporalAppendIntents::EntityId)))
        .and_where(holds_evolution(Te))
        .and_where(has_elements(intent(TemporalAppendIntents::EntityTypeNameKeys)).not())
        .and_where(attribute_entry())
        .and_where(ended_before_evolution(created_by_application(source)).not());
    let mut select = Query::select();
    select.columns(GRAIN_COLUMNS.map(|column| (Ah, column)));
    seeded_values(&mut select);
    select.from_subquery(entries, Ah).group_by_columns(GRAIN_COLUMNS.map(|column| (Ah, column)));
    let mut statement = Query::insert();
    statement
        .into_table(qualified(schema, TemporalAttributeStreams::Table))
        .columns(GRAIN_COLUMNS.into_iter().chain(SEEDED_COLUMNS))
        .select_from(select)?
        .on_conflict(existing_grain_kept());
    counted_stream_addition(schema, statement)
}
