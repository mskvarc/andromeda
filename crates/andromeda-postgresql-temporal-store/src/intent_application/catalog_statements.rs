//! The temporal catalogue an application establishes before it records
//! history: the Temporal Evolutions, and the refusal of an observation no
//! evolution can carry. The streams the entries extend are inserted by the
//! statement recording them, the only one reading their values.

use crate::intent_application::{
    evolution_upsert::{changed_evolutions, with_evolutions},
    intent_source::{E, I, intent},
    staged_source::{StagedSource, source_intents},
};
use andromeda_postgresql_schema::{current::Entities, queue::TemporalAppendIntents};
use andromeda_postgresql_seaquery::{branch::qualified, pg_array::has_elements, unnest::unnest_of};
use andromeda_postgresql_stored_form::{
    entity_sides::holds_evolution,
    tombstone::{entry_carries_a_value, entry_ends_the_scope},
};
use andromeda_postgresql_temporal_query::alias::Te;
use sea_query::{Cond, DynIden, Expr, ExprTrait, Order, Query, SelectStatement, WithClause, WithQuery, error::Error as SeaQueryError};

/// The Temporal Evolution of every Entity an intent states types for, created
/// when it is missing and given every type those intents state that it lacks,
/// with the type memberships a temporal type selection walks
/// ([`with_evolutions`]), returning each evolution it created or gave a type,
/// with whether it created it and the types an existing one gained
/// ([`changed_evolutions`]).
///
/// It reads what identifies each entry and the entry's instants, never its
/// value: an evolution it creates is minted with the activity horizon its
/// attribute entries reach.
///
/// The types an existing evolution gained are counted over all its streams
/// once the statement has run, when every stream another writer committed
/// before the upsert locked the row is visible
/// ([`gained_types_census`](crate::stream_census::gained_types_census)). The
/// recording runs after that, in a snapshot of its own, so it finds those
/// streams too and inserts only the ones still missing.
pub(crate) fn evolutions_and_memberships_statement(source: &StagedSource, schema: Option<&DynIden>) -> Result<WithQuery, SeaQueryError> {
    let mut with = WithClause::new();
    with_evolutions(&mut with, source, schema)?;
    Ok(with.query(changed_evolutions()))
}

/// The intents that observe an Entity which has no Temporal Evolution and
/// state no type to create one with, each with its Entity.
///
/// Read after the evolutions are written, so an intent the same source gives
/// an evolution through an earlier typed intent is not among them. An intent
/// observes when it holds no entry or any entry that ends neither an instance
/// nor the Scope: clause 4.5.1 requires only `id` and `type` of an Entity, so a
/// write observing one with no attribute still extends its evolution.
pub(crate) fn untyped_observations_statement(source: &StagedSource, schema: Option<&DynIden>) -> SelectStatement {
    let mut extending = Query::select();
    extending
        .expr(Expr::val(1))
        .from_function(unnest_of(intent(TemporalAppendIntents::Entries)), E)
        .and_where(entry_carries_a_value(E))
        .and_where(entry_ends_the_scope(E).not());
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
                .add(Expr::exists(extending)),
        )
        .and_where(Expr::exists(evolution).not())
        .order_by((I, TemporalAppendIntents::IntentKey), Order::Asc);
    statement
}
