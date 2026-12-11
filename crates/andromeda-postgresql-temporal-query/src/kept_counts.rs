//! How many instances of each attribute stream of a page of Entities a
//! response's common cut keeps (clause 6.3.10), read before any value.
//!
//! A backward page answers a `lastN` the broker's maximum narrowed, and the
//! request that continues it asks for the rest of the client's `lastN`, which
//! the sparsest stream decides. Each stream's instances on the kept side of
//! the cut are counted up to a cap, the client's `lastN`, past which the
//! continuation owes nothing more.

use crate::{
    alias::{Ah, An},
    capped_count::{InstanceCount, counted_instances},
    entity_reads::{each_entity, in_page_order, read_entity_of},
    history::{HISTORY_REFERENCE_READING, represented_instances},
    stream_page::Walk,
    stream_parts::{St, entity_streams},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::temporal::{compiled::CompiledTemporalQuery, instance_page::PageDirection};
use andromeda_postgresql_query::{
    error::RenderError,
    history_source::{HistoryBranch, HistoryOf, axis::axis_bound},
    query_names::QueryNames,
};
use andromeda_postgresql_schema::name_dictionary::AttributeNames;
use andromeda_postgresql_seaquery::unnest::UnnestAliased;
use andromeda_postgresql_stored_form::history_grain::HistoryGrain;
use chrono::{DateTime, Utc};
use sea_query::{Alias, Asterisk, Condition, Expr, Iden, Order, Query, SelectStatement, SimpleExpr};

/// The column each row holds the instances its stream keeps under.
pub const KEPT: &str = "kept";

/// Alias `kept_counts`: the rows the read of one Entity answers.
#[derive(Iden, Clone, Copy)]
#[iden = "kept_counts"]
struct KeptCounts;

/// The instances on the kept side of `cut` of every stream of each of
/// `entity_ids`, counted up to `cap`, beside the identifier of its Entity, the
/// Entities in the order of `entity_ids`: forwards the instances at or before
/// the cut, backwards those at or after it, as `direction` says.
///
/// # Errors
///
/// Returns [`RenderError`] as rendering the geo-query does.
pub fn build_kept_counts_query(
    branch: &HistoryBranch,
    entity_ids: &[Identifier],
    compiled: &CompiledTemporalQuery,
    names: &QueryNames,
    direction: PageDirection,
    (cut, cap): (DateTime<Utc>, u64),
) -> Result<UnnestAliased<SelectStatement>, RenderError> {
    let condition = represented_instances(branch, &read_entity_of(), compiled, names, HISTORY_REFERENCE_READING)?;
    let kept_side = axis_bound(Ah, compiled.window.timeproperty, |instant| {
        Walk::of(direction).held_side(instant, Expr::val(cut))
    });
    let mut select = each_entity(entity_ids, KeptCounts, |of| kept_counts(branch, of, &condition, &kept_side, cap));
    select
        .expr(Expr::col((KeptCounts, Asterisk)))
        .order_by((KeptCounts, Alias::new("attribute_name")), Order::Asc)
        .order_by((KeptCounts, HistoryGrain::DatasetKey), Order::Asc);
    Ok(in_page_order(select))
}

/// The instances every stream the Entity `of` names holds on `kept_side`,
/// counted up to `cap`.
fn kept_counts(branch: &HistoryBranch, of: &HistoryOf, condition: &Condition, kept_side: &SimpleExpr, cap: u64) -> SelectStatement {
    let mut select = Query::select();
    select
        .expr_as(Expr::col((An, AttributeNames::Name)), Alias::new("attribute_name"))
        .expr(Expr::col((St, HistoryGrain::DatasetKey)))
        .expr_as(
            counted_instances(branch, condition, Some(kept_side), InstanceCount::UpTo(cap)),
            Alias::new(KEPT),
        );
    entity_streams(&mut select, branch, of);
    select
}
