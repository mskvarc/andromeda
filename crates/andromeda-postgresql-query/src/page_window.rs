//! The PostgreSQL spelling of a clause 5.5.9 page window over an identifier.
//!
//! Every identifier-ordered collection the stores page (entities, temporal
//! entities, registrations, subscriptions) is cut by the same
//! [`PageWindow`]: an offset is `LIMIT`/`OFFSET`, a cursor is a keyset
//! predicate on the identifier with `LIMIT` and no `OFFSET`. A reader that
//! visits the collection from where a page starts and stops on its own takes
//! the same keyset predicate with neither. Written once here, so a collection
//! cannot page by a different reading of the window than the in-memory
//! [`PageWindow::cut`] the merged collections are cut by.

use crate::entity_ordering::sql_order;
use andromeda_ngsi_ld_query::{
    cursor::PageCursor,
    page_window::{PageStart, PageWindow},
    read_order::ReadOrder,
};
use sea_query::{Expr, ExprTrait, SelectStatement, SimpleExpr};

/// Bound `select` to the rows `window` selects of a collection ordered by
/// `identifier`, without ordering it, and return the order the rows must be
/// read in.
///
/// For a statement whose order is assembled elsewhere: a requested ordering
/// with the identifier as its tiebreaker, or a sort key restated through an
/// outer statement. A cursor's predicate compares `identifier` exactly as the
/// keyset order does, so the caller orders by the same expression in the
/// returned [`ReadOrder`].
pub fn bound_to_window(select: &mut SelectStatement, identifier: &SimpleExpr, window: &PageWindow) -> ReadOrder {
    match &window.start {
        PageStart::Offset(offset) => {
            select.offset(u64::from(*offset));
        }
        PageStart::Cursor(cursor) => past_cursor(select, identifier, cursor.as_ref()),
    }
    select.limit(u64::from(window.limit));
    window.start.read_order()
}

/// Keep `select` to the rows of a collection ordered by `identifier` from
/// where `start` begins, unbounded, order it by the identifier in the
/// direction they are read in, and return that direction.
///
/// For a reader that visits the rows in page order and stops once it holds
/// what it needs: an offset start keeps every row, since the rows the offset
/// skips count among those the reader needs, and a cursor keeps the rows
/// past its boundary.
pub fn ordered_from_start(select: &mut SelectStatement, identifier: SimpleExpr, start: &PageStart) -> ReadOrder {
    match start {
        PageStart::Offset(_) => {}
        PageStart::Cursor(cursor) => past_cursor(select, &identifier, cursor.as_ref()),
    }
    let order = start.read_order();
    select.order_by_expr(identifier, sql_order(order.into()));
    order
}

/// Keep `select` to the rows past the boundary of `cursor` in the direction
/// it reads them: every row for a fresh walk or the from-end page.
fn past_cursor(select: &mut SelectStatement, identifier: &SimpleExpr, cursor: Option<&PageCursor>) {
    match cursor {
        None | Some(PageCursor::End) => {}
        // clone: the predicate owns its copy of the key expression.
        Some(PageCursor::After(boundary)) => {
            select.and_where(identifier.clone().gt(Expr::val(boundary.as_str())));
        }
        // clone: the predicate owns its copy of the key expression.
        Some(PageCursor::Before(boundary)) => {
            select.and_where(identifier.clone().lt(Expr::val(boundary.as_str())));
        }
    }
}

/// Bound `select` to the rows `window` selects of a collection ordered by
/// `identifier`, order it by the identifier in the direction the window is
/// read in, and return that direction.
///
/// A backward or from-end page is read descending so one index scan from its
/// boundary serves it; the caller presents it ascending with
/// [`ReadOrder::present`].
pub fn apply_identifier_window(select: &mut SelectStatement, identifier: SimpleExpr, window: &PageWindow) -> ReadOrder {
    let order = bound_to_window(select, &identifier, window);
    select.order_by_expr(identifier, sql_order(order.into()));
    order
}

#[cfg(test)]
mod tests {
    use crate::page_window::{apply_identifier_window, ordered_from_start};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_query::{
        cursor::PageCursor,
        page_window::{PageStart, PageWindow},
        read_order::ReadOrder,
    };
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, Expr, Query, SelectStatement};

    /// A select over `items` windowed by `window`, and its read order.
    fn windowed(window: &PageWindow) -> (SelectStatement, ReadOrder) {
        let mut select = Query::select();
        select.column(Alias::new("id")).from(Alias::new("items"));
        let order = apply_identifier_window(&mut select, Expr::col(Alias::new("id")), window);
        (select, order)
    }

    fn boundary(id: &str) -> Identifier {
        id.parse().expect("valid URI")
    }

    /// Clause 5.5.9.2: an offset page skips in identifier order.
    #[test]
    fn offset_window_orders_by_id_with_limit_and_offset() {
        let (statement, order) = windowed(&PageWindow::offset(10, 30));
        assert_statement_snapshot!("page-window-offset-window-orders-by-id-with-limit-and-offset", statement);
        assert_eq!(order, ReadOrder::Ascending);
    }

    /// The first page of a cursor walk reads from the start, with no skip.
    #[test]
    fn fresh_cursor_window_orders_by_id_without_offset() {
        let (statement, order) = windowed(&PageWindow {
            limit: 10,
            start: PageStart::Cursor(None),
        });
        assert_statement_snapshot!("page-window-fresh-cursor-window-orders-by-id-without-offset", statement);
        assert_eq!(order, ReadOrder::Ascending);
    }

    /// Clause 5.5.9.1: a forward cursor reads past its boundary, ascending.
    #[test]
    fn after_window_filters_greater_ascending() {
        let (statement, order) = windowed(&PageWindow::after(10, boundary("urn:e:5")));
        assert_statement_snapshot!("page-window-after-window-filters-greater-ascending", statement);
        assert_eq!(order, ReadOrder::Ascending);
    }

    /// A backward cursor reads before its boundary, descending from it.
    #[test]
    fn before_window_filters_less_descending() {
        let (statement, order) = windowed(&PageWindow {
            limit: 10,
            start: PageStart::Cursor(Some(PageCursor::Before(boundary("urn:e:5")))),
        });
        assert_statement_snapshot!("page-window-before-window-filters-less-descending", statement);
        assert_eq!(order, ReadOrder::Descending);
    }

    /// The from-end cursor reads the final page, descending from the end.
    #[test]
    fn end_window_reads_descending() {
        let (statement, order) = windowed(&PageWindow {
            limit: 10,
            start: PageStart::Cursor(Some(PageCursor::End)),
        });
        assert_statement_snapshot!("page-window-end-window-reads-descending", statement);
        assert_eq!(order, ReadOrder::Descending);
    }

    /// A select over `items` ordered from `start`, and its read order.
    fn ordered(start: &PageStart) -> (SelectStatement, ReadOrder) {
        let mut select = Query::select();
        select.column(Alias::new("id")).from(Alias::new("items"));
        let order = ordered_from_start(&mut select, Expr::col(Alias::new("id")), start);
        (select, order)
    }

    /// The rows an offset skips count among those a reader from its start
    /// needs, so it skips none of them and bounds none.
    #[test]
    fn an_offset_start_orders_every_row_by_id_unbounded() {
        let (statement, order) = ordered(&PageStart::Offset(30));
        assert_statement_snapshot!("page-window-an-offset-start-orders-every-row-by-id-unbounded", statement);
        assert_eq!(order, ReadOrder::Ascending);
    }

    /// Clause 5.5.9.1: a backward cursor keeps the rows before its boundary,
    /// read descending from it.
    #[test]
    fn a_backward_cursor_start_keeps_the_rows_before_it_descending_unbounded() {
        let (statement, order) = ordered(&PageStart::Cursor(Some(PageCursor::Before(boundary("urn:e:5")))));
        assert_statement_snapshot!("page-window-a-backward-cursor-start-keeps-the-rows-before-it-descending-unbounded", statement);
        assert_eq!(order, ReadOrder::Descending);
    }
}
