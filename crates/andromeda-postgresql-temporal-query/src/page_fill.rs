//! How far every attribute stream of a page of Entities fills the page (clause
//! 6.3.10), found by one ordered scan of each stream.
//!
//! A stream holding fewer instances in the window than the page counts has no
//! edge, and a page of such streams is cut nowhere. One scan of a stream,
//! limited to the instances the page counts, then finds all its edge record
//! says: its first instant and, on a forward page, the instances on the
//! window's inclusive lower bound. The read of the edges
//! ([`page_edges`](crate::page_edges)) reads the instants of such a stream
//! again to find it has no edge, with a probe for its first instant and the
//! counts of its groups beside them, so it is left to a page holding a stream
//! that fills it. No value column is read.

use crate::{
    alias::An,
    entity_reads::{each_entity, in_page_order},
    page_edges::{FIRST_INSTANT, LOWER_GROUP, no_instances},
    returned_instances::returned_instances,
    stream_page::Walk,
    stream_parts::{St, entity_streams},
    stream_probes::{Instant, StreamProbes},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::temporal::{compiled::CompiledTemporalQuery, instance_page::DirectedPage};
use andromeda_postgresql_query::{
    error::RenderError,
    history_source::{HistoryBranch, HistoryOf},
    query_names::QueryNames,
};
use andromeda_postgresql_schema::name_dictionary::AttributeNames;
use andromeda_postgresql_seaquery::{
    aggregate::{count_all, count_filtered},
    literal::int_literal,
    unnest::UnnestAliased,
};
use andromeda_postgresql_stored_form::history_grain::HistoryGrain;
use sea_query::{Alias, Asterisk, Condition, Expr, ExprTrait, Iden, JoinType, Order, Query, SelectStatement, SimpleExpr};

/// The column each row holds the instances its stream's scan found under, at
/// least as many as the page counts when the stream holds that many.
pub const HELD: &str = "held";

/// Alias `stream_fills`: the rows the read of one Entity answers.
#[derive(Iden, Clone, Copy)]
#[iden = "stream_fills"]
struct StreamFills;

/// Alias `scanned`: the instants the scan of one stream found.
#[derive(Iden, Clone, Copy)]
#[iden = "scanned"]
struct Scanned;

/// Alias `fill`: what the scan of one stream found of it.
#[derive(Iden, Clone, Copy)]
#[iden = "fill"]
struct Fill;

/// How far every stream of each of `entity_ids` holding an instance the query
/// represents in its window fills the page walked as `page` walks it, beside
/// the identifier of its Entity, the Entities in the order of `entity_ids`.
///
/// # Errors
///
/// Returns [`RenderError`] as rendering the geo-query does.
pub fn build_page_fill_query(
    branch: &HistoryBranch,
    entity_ids: &[Identifier],
    compiled: &CompiledTemporalQuery,
    names: &QueryNames,
    page: DirectedPage,
) -> Result<UnnestAliased<SelectStatement>, RenderError> {
    let condition = returned_instances(branch, compiled, names)?;
    let mut select = each_entity(entity_ids, StreamFills, |of| stream_fills(branch, of, compiled, &condition, page));
    select
        .expr(Expr::col((StreamFills, Asterisk)))
        .order_by((StreamFills, Alias::new("attribute_name")), Order::Asc)
        .order_by((StreamFills, HistoryGrain::DatasetKey), Order::Asc);
    Ok(in_page_order(select))
}

/// What the scan of every stream the Entity `of` names finds of the instances
/// `condition` admits, walked as `page` walks it.
fn stream_fills(branch: &HistoryBranch, of: &HistoryOf, compiled: &CompiledTemporalQuery, condition: &Condition, page: DirectedPage) -> SelectStatement {
    let probes = StreamProbes { branch, compiled, condition };
    let walk = Walk::of(page.direction);
    let instant = || Expr::col((Scanned, Instant));
    let mut fill = Query::select();
    fill.expr_as(
        match walk {
            Walk::Forward => instant().min(),
            Walk::Backward => instant().max(),
        },
        Alias::new(FIRST_INSTANT),
    )
    .expr_as(count_all(), Alias::new(HELD))
    .expr_as(lower_group(compiled, walk, &instant()), Alias::new(LOWER_GROUP))
    .from_subquery(probes.instants(walk, None, u64::from(page.size)), Scanned)
    .and_having(count_all().gt(int_literal(0)));
    let mut select = Query::select();
    select
        .expr_as(Expr::col((An, AttributeNames::Name)), Alias::new("attribute_name"))
        .expr(Expr::col((St, HistoryGrain::DatasetKey)))
        .expr(Expr::col((Fill, Asterisk)));
    entity_streams(&mut select, branch, of);
    select.join_lateral(JoinType::Join, fill, Fill, SimpleExpr::from(true));
    select
}

/// How many of the scanned instants, each read as `instant`, lie on the
/// inclusive lower bound of `after` and `between` (clause 4.11), which a
/// forward page reads and does not count; 0 on every other page.
fn lower_group(compiled: &CompiledTemporalQuery, walk: Walk, instant: &SimpleExpr) -> SimpleExpr {
    walk.uncounted_bound(compiled.window.interval)
        .map_or_else(no_instances, |lower| count_filtered(instant.clone().eq(lower)))
}
