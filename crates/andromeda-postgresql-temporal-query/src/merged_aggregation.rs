//! Aggregating an Entity held in several parts, once a store has staged the
//! instances of every part in copies of the history relations (clause 5.7.4.4).
//!
//! What an aggregate of the merged Entity is of are the instances a listing of
//! it has, and those depend on when the request's filters and `datasetId`s are
//! applied. Where every holder narrows its own part, this broker's is narrowed
//! before the answered instances join it ([`set_filtered_apart`]), and the
//! filters are not read again, since they would then read the other parts:
//! `speed==1|brand=="x"` keeps every `speed` beside the brand, and a holder
//! without the brand kept only the `speed` of 1. Where the filters are applied
//! after the merge, whether each of their leaves holds over the merged Entity is
//! known by then, and the rows held here are narrowed by that
//! ([`set_unmet_apart`]) as the answered instances are.
//!
//! Either way the filters are read over the staged part and not as it is copied.
//! They test each row by a probe of the Entity's rows, which PostgreSQL hashes
//! once where a relation holds nothing else, and repeats for every row over the
//! recorded and the queued rows of a branch. The rows they leave out take a
//! write identity of their own, so the aggregation reads the rest without
//! reading a filter.

use crate::{
    alias::Ah,
    history::{aggregated_history, concerned_instances, instances_of_every_dataset},
    represented_filters::met_beside,
    returned_instances::{instances_the_filters_keep, of_returned_attributes},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::{split_filter::LeafTruths, temporal::compiled::CompiledTemporalQuery};
use andromeda_postgresql_query::{
    error::RenderError,
    history_source::{HistoryBranch, HistoryOf, attribute_rows::attribute_rows},
    one_time_gate::among,
    query_names::QueryNames,
};
use andromeda_postgresql_schema::temporal::AttributeHistory;
use andromeda_postgresql_seaquery::{boolean_test::boolean_test, branch::qualified, unnest::UnnestAliased};
use sea_query::{Condition, Expr, ExprTrait, Query, SelectStatement, SimpleExpr, UpdateStatement};
use std::slice;

/// The history rows under [`Ah`] an aggregate is of, before the filters are
/// read: those of the Attributes and the datasets the request names, of an
/// Attribute the response holds.
#[must_use]
pub fn aggregated_instances(compiled: &CompiledTemporalQuery, names: &QueryNames) -> Condition {
    of_returned_attributes(concerned_instances(compiled, names), compiled, names)
}

/// The history rows under [`Ah`] that join those of the other parts where the
/// filters and the `datasetId`s are applied after the merge: a version in a
/// dataset the request does not name can be the one that stands.
#[must_use]
pub fn instances_to_merge(compiled: &CompiledTemporalQuery, names: &QueryNames) -> Condition {
    of_returned_attributes(instances_of_every_dataset(compiled, names), compiled, names)
}

/// Give the write identity `apart` to every row `joined` admits under [`Ah`] of
/// the part of `entity_id` staged in `branch` that the filters of `compiled`
/// leave out; `None` when they narrow nothing.
///
/// # Errors
///
/// Returns [`RenderError`] as rendering the geo-query does.
pub fn set_filtered_apart(
    branch: &HistoryBranch,
    entity_id: &Identifier,
    compiled: &CompiledTemporalQuery,
    names: &QueryNames,
    joined: SimpleExpr,
    apart: SimpleExpr,
) -> Result<Option<UpdateStatement>, RenderError> {
    let of = HistoryOf::Entity(Expr::val(entity_id.as_str()));
    let kept = instances_the_filters_keep(branch, &of, compiled, names)?;
    Ok(kept.map(|kept| set_apart(branch, &of, kept, joined, apart)))
}

/// Give the write identity `apart` to every row `joined` admits under [`Ah`] of
/// the part of `entity_id` staged in `branch` that the filters of `compiled`
/// leave out of the merged Entity, over which their leaves hold as `entity`
/// says; `None` when they leave out none that a statement here can tell. The
/// instances of a Relationship a filter follows are none it can.
///
/// # Errors
///
/// Returns [`RenderError`] as rendering the geo-query does.
pub fn set_unmet_apart(
    branch: &HistoryBranch,
    entity_id: &Identifier,
    (compiled, names): (&CompiledTemporalQuery, &QueryNames),
    entity: &LeafTruths,
    joined: SimpleExpr,
    apart: SimpleExpr,
) -> Result<Option<UpdateStatement>, RenderError> {
    let of = HistoryOf::Entity(Expr::val(entity_id.as_str()));
    let met = met_beside(branch, &of, compiled, names, entity)?;
    Ok(met.map(|met| set_apart(branch, &of, met, joined, apart)))
}

/// Give the write identity `apart` to every row `joined` admits under [`Ah`] of
/// the history of `of` staged in `branch` that `kept` does not.
///
/// The rows left out are hashed and looked up. The staging has no statistics, so
/// joined to them the rows are compared with each other: 48,000 rows of which a
/// filter kept one took 54 seconds, and 70 milliseconds hashed.
fn set_apart(branch: &HistoryBranch, of: &HistoryOf, kept: Condition, joined: SimpleExpr, apart: SimpleExpr) -> UpdateStatement {
    let identity = [AttributeHistory::RecordedAt, AttributeHistory::WriteId, AttributeHistory::WriteOrdinal];
    let left_out = Query::select()
        .columns(identity.map(|column| (Ah, column)))
        .from(attribute_rows(branch, of, Ah))
        .and_where(joined)
        .and_where(boolean_test(SimpleExpr::from(kept)).not())
        .take();
    Query::update()
        .table(qualified(branch.schema(), AttributeHistory::Table))
        .value(AttributeHistory::WriteId, apart)
        .and_where(among(Expr::tuple(identity.map(|column| SimpleExpr::from(Expr::col(column)))), left_out))
        .take()
}

/// The aggregates `compiled` asks for of the Entity `entity_id`, over the
/// merged instances staged in `branch`; `joined` admits, under [`Ah`], the rows
/// that are among them, and every other row keys their groups alone.
#[must_use]
pub fn build_merged_aggregation_query(
    branch: &HistoryBranch,
    entity_id: &Identifier,
    compiled: &CompiledTemporalQuery,
    names: &QueryNames,
    joined: SimpleExpr,
) -> UnnestAliased<SelectStatement> {
    let merged = aggregated_instances(compiled, names).add(joined);
    aggregated_history(branch, slice::from_ref(entity_id), compiled, &merged, names)
}

#[cfg(test)]
mod tests;
