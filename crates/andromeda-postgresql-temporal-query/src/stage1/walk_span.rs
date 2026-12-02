//! A bounded stretch of the Evolution walk of a gated page, probed for every
//! filter.
//!
//! The Evolutions are cut under an inner `LIMIT` before any filter tests
//! them, so the walk visits that many Evolutions at most whatever they match,
//! and PostgreSQL plans it as a nested loop over the Evolutions in the
//! window's order, probing each.

use crate::stage1::selected_ids;
use andromeda_ngsi_ld_query::{
    page_window::{PageStart, PageWindow},
    read_order::ReadOrder,
};
use andromeda_postgresql_query::{entity_ordering::sql_order, page_window::apply_identifier_window};
use andromeda_postgresql_schema::current::{E, Entities};
use sea_query::{Asterisk, Condition, Expr, IntoIden, Query, SelectStatement, SimpleExpr, TableRef};

/// Which Evolutions a bounded walk visits, counted in the window's order from
/// where the walk starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct WalkSpan {
    /// How many it passes over unprobed.
    pub(super) skipped: u32,
    /// How many it visits after them.
    pub(super) visited: u32,
}

/// The identifiers, as `entity_id`, of the Evolutions of `evolutions` within
/// `span` that `conditions` and the step S1 `window_match` keep, in the
/// window's order, at most `cap` of them, and that order; a `window_match` of
/// `None` is one `conditions` already require.
///
/// An offset page is walked from the start of the selection, since its need
/// counts every Evolution the offset skips; a cursor page from its cursor.
pub(super) fn span_matches(
    evolutions: TableRef,
    conditions: Condition,
    window_match: Option<SimpleExpr>,
    window: &PageWindow,
    span: WalkSpan,
    cap: u64,
) -> (SelectStatement, ReadOrder) {
    let (start, past_cursor) = match &window.start {
        PageStart::Offset(_) => (PageStart::Offset(span.skipped), 0),
        PageStart::Cursor(cursor) => (PageStart::Cursor(cursor.clone()), span.skipped),
    };
    let mut walk = Query::select();
    walk.column(Asterisk).from(evolutions);
    let read_order = apply_identifier_window(&mut walk, Expr::col((E, Entities::Id)), &PageWindow { limit: span.visited, start });
    if past_cursor > 0 {
        walk.offset(u64::from(past_cursor));
    }
    let mut matches = selected_ids(TableRef::SubQuery(Box::new(walk.take()), E.into_iden()), conditions, window_match);
    matches.order_by((E, Entities::Id), sql_order(read_order.into())).limit(cap);
    (matches, read_order)
}
