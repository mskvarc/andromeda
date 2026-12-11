//! The edge of every attribute stream of a page of Entities (clause 6.3.10),
//! read before any value of it.
//!
//! A page whose streams can be cut settles its common cut, its refusal of an
//! edge group too large and its range from one row per stream, so the history
//! it then reads is bounded by the cut and no stream is read past it. Each row
//! holds the stream's first instant in the window, the edge of its page and
//! whether the stream runs on beyond it, and the size of the two groups of
//! simultaneous instances a page keeps whole: the group at the edge, and on a
//! forward page the uncounted group on the window's inclusive lower bound. No
//! value column is read: every probe is a range of the stream-led axis index,
//! and each group is counted up to a cap, so a group past it costs the cap.

use crate::{
    alias::{Ah, An},
    capped_count::{InstanceCount, counted_instances},
    entity_reads::{each_entity, in_page_order, read_entity_of},
    history::{HISTORY_REFERENCE_READING, represented_instances},
    stream_page::{Edge, StreamContinues, StreamEdge, Walk, stream_edge},
    stream_parts::{St, entity_streams},
    stream_probes::{Instant, StreamProbes},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::temporal::{compiled::CompiledTemporalQuery, instance_page::DirectedPage, window::TimeInterval};
use andromeda_postgresql_query::{
    error::RenderError,
    history_source::{HistoryBranch, HistoryOf, axis::axis_bound},
    query_names::QueryNames,
};
use andromeda_postgresql_schema::name_dictionary::AttributeNames;
use andromeda_postgresql_seaquery::{cast::cast, literal::int_literal, pg_type::PostgresType, unnest::UnnestAliased};
use andromeda_postgresql_stored_form::history_grain::HistoryGrain;
use sea_query::{Alias, Asterisk, Condition, Expr, ExprTrait, Iden, JoinType, Order, Query, SelectStatement, SimpleExpr};

/// The column each row holds the stream's first instant in the window under.
pub const FIRST_INSTANT: &str = "first_instant";

/// The column each row holds the edge of the stream's page under, NULL when
/// the stream holds fewer instances than the page counts.
pub const EDGE: &str = "edge";

/// The column each row holds the size of the group at the edge under.
pub const EDGE_GROUP: &str = "edge_group";

/// The column each row holds the size of the uncounted group on the lower
/// bound under.
pub const LOWER_GROUP: &str = "lower_group";

/// Alias `stream_edges`: the rows the read of one Entity answers.
#[derive(Iden, Clone, Copy)]
#[iden = "stream_edges"]
struct StreamEdges;

/// Alias `opening`: the first instant of a stream in the window.
#[derive(Iden, Clone, Copy)]
#[iden = "opening"]
struct Opening;

/// The edge of every stream of each of `entity_ids` holding an instance the
/// query represents in its window, walked as `page` walks it, beside the
/// identifier of its Entity, the Entities in the order of `entity_ids`, each
/// group counted as `counting` says.
///
/// # Errors
///
/// Returns [`RenderError`] as rendering the geo-query does.
pub fn build_page_edges_query(
    branch: &HistoryBranch,
    entity_ids: &[Identifier],
    compiled: &CompiledTemporalQuery,
    names: &QueryNames,
    page: DirectedPage,
    counting: InstanceCount,
) -> Result<UnnestAliased<SelectStatement>, RenderError> {
    let condition = represented_instances(branch, &read_entity_of(), compiled, names, HISTORY_REFERENCE_READING)?;
    let mut select = each_entity(entity_ids, StreamEdges, |of| stream_edges(branch, of, compiled, &condition, (page, counting)));
    select
        .expr(Expr::col((StreamEdges, Asterisk)))
        .order_by((StreamEdges, Alias::new("attribute_name")), Order::Asc)
        .order_by((StreamEdges, HistoryGrain::DatasetKey), Order::Asc);
    Ok(in_page_order(select))
}

/// The edge of every stream the Entity `of` names that holds an instance
/// `condition` admits, walked as `page` walks it.
fn stream_edges(
    branch: &HistoryBranch,
    of: &HistoryOf,
    compiled: &CompiledTemporalQuery,
    condition: &Condition,
    (page, counting): (DirectedPage, InstanceCount),
) -> SelectStatement {
    let probes = StreamProbes { branch, compiled, condition };
    let walk = Walk::of(page.direction);
    let edge = Expr::col((StreamEdge, Edge));
    let at_edge = axis_bound(Ah, compiled.window.timeproperty, |instant| instant.eq(edge.clone()));
    let mut select = Query::select();
    select
        .expr_as(Expr::col((An, AttributeNames::Name)), Alias::new("attribute_name"))
        .expr(Expr::col((St, HistoryGrain::DatasetKey)))
        .expr_as(Expr::col((Opening, Instant)), Alias::new(FIRST_INSTANT));
    entity_streams(&mut select, branch, of);
    select
        .join_lateral(JoinType::Join, probes.instant(walk, None, 0), Opening, SimpleExpr::from(true))
        .expr_as(edge, Alias::new(EDGE))
        .expr_as(Expr::col((StreamEdge, StreamContinues)), StreamContinues)
        .expr_as(counted_instances(branch, condition, Some(&at_edge), counting), Alias::new(EDGE_GROUP))
        .expr_as(lower_group(branch, compiled, condition, walk, counting), Alias::new(LOWER_GROUP))
        .join_lateral(
            JoinType::LeftJoin,
            stream_edge(branch, compiled, condition, walk, page.size),
            StreamEdge,
            SimpleExpr::from(true),
        );
    select
}

/// The instances on the inclusive lower bound of `after` and `between`
/// (clause 4.11), which a forward page reads and does not count, counted only
/// for a stream whose first instant lies on it; 0 on every other page.
///
/// The column is a `bigint` on every page, the type `COUNT(*)` answers: a
/// bare `0` is an `integer`, which a reader of the count does not decode.
fn lower_group(branch: &HistoryBranch, compiled: &CompiledTemporalQuery, condition: &Condition, walk: Walk, counting: InstanceCount) -> SimpleExpr {
    match (walk, compiled.window.interval) {
        (Walk::Forward, TimeInterval::After(lower) | TimeInterval::Between { from: lower, .. }) => {
            let on_lower = axis_bound(Ah, compiled.window.timeproperty, |instant| instant.eq(lower));
            Expr::case(
                Expr::col((Opening, Instant)).eq(lower),
                counted_instances(branch, condition, Some(&on_lower), counting),
            )
            .finally(no_instances())
            .into()
        }
        (Walk::Forward, TimeInterval::Unbounded | TimeInterval::Before(_)) | (Walk::Backward, _) => no_instances(),
    }
}

/// A count of no instances, typed as a counted one is.
fn no_instances() -> SimpleExpr {
    cast(int_literal(0), PostgresType::Bigint)
}
