//! The family of the first instance of each attribute stream's page of a page
//! of Entities (clause 6.3.10), read without its value.
//!
//! A stream every instance of which lies beyond a response's common cut is
//! read no further than its edge, yet the response still names its attribute
//! with no instance, in the family the first instance of its page records
//! (clause 4.5.9). That instance is the stream's least recent in the window
//! on a forward page, and its least recent at or after its edge on a backward
//! one. The rows come in the order the history read hands an Entity's rows
//! over, by attribute and then on the axis and the write that recorded each,
//! so the first row of an attribute is the first instance its page holds.

use crate::{
    alias::{Ah, An},
    entity_reads::{each_entity, in_page_order, read_entity_of},
    history::{HISTORY_REFERENCE_READING, represented_instances},
    stream_page::{StreamEdge, Walk, first_instances, in_rendering_order, own_edge, stream_edge},
    stream_parts::{St, entity_streams},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::temporal::{
    compiled::CompiledTemporalQuery,
    instance_page::{DirectedPage, PageDirection},
};
use andromeda_postgresql_query::{
    error::RenderError,
    history_source::{
        HistoryBranch,
        HistoryOf,
        axis::{axis_bound, axis_column},
    },
    query_names::QueryNames,
};
use andromeda_postgresql_schema::{name_dictionary::AttributeNames, temporal::AttributeHistory};
use andromeda_postgresql_seaquery::unnest::UnnestAliased;
use andromeda_postgresql_stored_form::history_grain::HistoryGrain;
use sea_query::{Alias, Asterisk, Condition, Expr, ExprTrait, Iden, JoinType, Order, Query, SelectStatement, SimpleExpr};

/// Alias `stream_openings`: the rows the read of one Entity answers.
#[derive(Iden, Clone, Copy)]
#[iden = "stream_openings"]
struct StreamOpenings;

/// Alias `opening_row`: the first instance of a stream's page.
#[derive(Iden, Clone, Copy)]
#[iden = "opening_row"]
struct OpeningRow;

/// The family of the first instance of the page of every stream of each of
/// `entity_ids` holding an instance the query represents in its window,
/// beside the identifier of its Entity, the Entities in the order of
/// `entity_ids` and the rows of each in the order its history is read.
///
/// # Errors
///
/// Returns [`RenderError`] as rendering the geo-query does.
pub fn build_stream_openings_query(
    branch: &HistoryBranch,
    entity_ids: &[Identifier],
    compiled: &CompiledTemporalQuery,
    names: &QueryNames,
    page: DirectedPage,
) -> Result<UnnestAliased<SelectStatement>, RenderError> {
    let condition = represented_instances(branch, &read_entity_of(), compiled, names, HISTORY_REFERENCE_READING)?;
    let mut select = each_entity(entity_ids, StreamOpenings, |of| stream_openings(branch, of, compiled, &condition, page));
    in_rendering_order(&mut select, StreamOpenings, axis_column(compiled.window.timeproperty));
    select.expr(Expr::col((StreamOpenings, Asterisk)));
    Ok(in_page_order(select))
}

/// The first instance of the page `page` makes of every stream the Entity
/// `of` names: the least recent of the window forwards, and backwards the
/// least recent at or after the stream's edge.
fn stream_openings(branch: &HistoryBranch, of: &HistoryOf, compiled: &CompiledTemporalQuery, condition: &Condition, page: DirectedPage) -> SelectStatement {
    let counted_back = match page.direction {
        PageDirection::Backward { .. } => Some(page.size),
        PageDirection::Forward => None,
    };
    let mut select = Query::select();
    select
        .expr_as(Expr::col((An, AttributeNames::Name)), Alias::new("attribute_name"))
        .expr(Expr::col((St, HistoryGrain::DatasetKey)))
        .expr(Expr::col((OpeningRow, Asterisk)));
    entity_streams(&mut select, branch, of);
    let mut bound = None;
    if let Some(size) = counted_back {
        select.join_lateral(
            JoinType::LeftJoin,
            stream_edge(branch, compiled, condition, Walk::Backward, size),
            StreamEdge,
            SimpleExpr::from(true),
        );
        bound = Some(axis_bound(Ah, compiled.window.timeproperty, |instant| instant.gte(own_edge(Walk::Backward))));
    }
    let bound = bound;
    let axis = axis_column(compiled.window.timeproperty);
    let project = |opening: &mut SelectStatement| {
        for column in [AttributeHistory::AttributeKind, axis, AttributeHistory::WriteId, AttributeHistory::WriteOrdinal] {
            opening.expr(Expr::col((Ah, column)));
        }
    };
    let opening = first_instances(branch, compiled, condition, (OpeningRow, Order::Asc, 1), bound.as_ref(), project);
    select.join_lateral(JoinType::Join, opening, OpeningRow, SimpleExpr::from(true));
    select
}
