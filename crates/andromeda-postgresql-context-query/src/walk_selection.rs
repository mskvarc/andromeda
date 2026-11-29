//! The Entities a walk of a gated page visits before it probes any: a span of
//! the selection in page order, or of the carriers of the ordered Attribute in
//! the order of its value index.
//!
//! A walk starts where the page's window starts: from the start of the
//! selection for an offset window, whose offset the page cuts outside the
//! walk, or from the window's cursor. A bounded walk visits the first Entities
//! from there, or the next ones past those, which the `OFFSET` of its read
//! passes over unprobed. The full walk visits every Entity, in page order.
//!
//! In page order the read is the page's own: its selection by the selectors
//! alone, ordered and projected as the page is cut. In value order it is the
//! carriers of one column a value index orders ([`ValueOrder::carriers`]),
//! read only while the column holds every instance of the Attribute, under the
//! same selectors and projected under the same sort columns, so the walk's
//! rows order as the page's do.

use crate::{
    entity_page::{PageTotal, ProjectedPage},
    entity_relations::EntityRelations,
    gated_page::PageSource,
    value_order::ValueOrder,
    walk_streams::streamed_page,
    walked_column::WalkedColumn,
};
use andromeda_ngsi_ld_query::{
    page_window::{PageStart, PageWindow},
    read_order::ReadOrder,
};
use andromeda_postgresql_query::error::RenderError;
use sea_query::Condition;

/// The order a walk visits the Entities of its selection in.
pub(crate) enum WalkOrder {
    /// The order the page is cut in.
    Page,
    /// The order of the ordered Attribute's value index, one read per column
    /// a value index orders.
    Value(ValueOrder),
}

/// Which Entities a bounded walk visits, in its order from where it starts.
#[derive(Clone, Copy)]
pub(crate) enum WalkSpan {
    /// The first this many.
    First(u32),
    /// `visited` of them past the first `skipped`.
    Past {
        /// How many the walk passes over unprobed.
        skipped: u32,
        /// How many it visits after them.
        visited: u32,
    },
}

/// Where a walk of a page over `window` starts: the start of the selection for
/// an offset window, whose offset the page cuts outside the walk, or the
/// window's cursor.
pub(crate) fn walk_start(window: &PageWindow) -> PageStart {
    match &window.start {
        PageStart::Offset(_) => PageStart::Offset(0),
        PageStart::Cursor(cursor) => PageStart::Cursor(cursor.clone()),
    }
}

/// The Entities `span` names of the selection `relations` read under
/// `selectors`, in page order from `start`, and the order they come back in.
///
/// The read is a subquery behind its `LIMIT`. A type walk of several
/// alternatives is read stream by stream, each up to the end of the span
/// ([`streamed_page`]).
///
/// # Errors
///
/// Fails as rendering the page's sort keys fails: a reference geometry with no
/// EWKB spelling, or a distance ordering with no reference geometry.
pub(crate) fn in_page_order(
    source: &PageSource<'_>,
    relations: EntityRelations,
    selectors: Condition,
    start: PageStart,
    span: WalkSpan,
) -> Result<(ProjectedPage, ReadOrder), RenderError> {
    match span {
        WalkSpan::First(limit) => streamed_page(source, relations, selectors, &PageWindow { limit, start }, 0, PageTotal::Omitted),
        WalkSpan::Past { skipped, visited } => streamed_page(
            source,
            relations,
            selectors,
            &PageWindow { limit: visited, start },
            u64::from(skipped),
            PageTotal::Omitted,
        ),
    }
}

/// Every Entity of the selection `relations` read under `selectors`, in page
/// order from `start`, behind `OFFSET 0`, and the order they come back in.
///
/// # Errors
///
/// Fails as rendering the page's sort keys fails: a reference geometry with no
/// EWKB spelling, or a distance ordering with no reference geometry.
pub(crate) fn every_in_page_order(
    source: &PageSource<'_>,
    relations: EntityRelations,
    selectors: Condition,
    start: PageStart,
) -> Result<(ProjectedPage, ReadOrder), RenderError> {
    let (mut every, read_order) = source.page_through(relations, selectors, &PageWindow { limit: 0, start }, PageTotal::Omitted)?;
    every.select.reset_limit().offset(0);
    Ok((every, read_order))
}

/// The carriers `span` names of `order`'s Attribute held in `column`, in its
/// value order from the start of the selection, among the Entities
/// `relations` read under `selectors`.
pub(crate) fn in_value_order(
    source: &PageSource<'_>,
    order: &ValueOrder,
    column: WalkedColumn,
    relations: EntityRelations,
    selectors: Condition,
    span: WalkSpan,
) -> ProjectedPage {
    match span {
        WalkSpan::First(visited) => order.carriers(source, column, relations, selectors, u64::from(visited), None),
        WalkSpan::Past { skipped, visited } => order.carriers(source, column, relations, selectors, u64::from(visited), Some(u64::from(skipped))),
    }
}

#[cfg(test)]
mod tests {
    use crate::walk_selection::walk_start;
    use andromeda_ngsi_ld_query::{
        cursor::PageCursor,
        page_window::{PageStart, PageWindow},
    };
    use pretty_assertions::assert_eq;

    /// Clause 5.5.9.2: the page skips its offset outside the walk, so the walk
    /// reads the selection from its start.
    #[test]
    fn a_walk_of_an_offset_window_starts_at_the_start_of_the_selection() {
        assert_eq!(walk_start(&PageWindow::offset(101, 2000)), PageStart::Offset(0));
    }

    /// Clause 5.5.9.1: a cursor page continues past its cursor, so its walk
    /// does as well.
    #[test]
    fn a_walk_of_a_cursor_window_starts_at_its_cursor() {
        let boundary = "urn:ngsi-ld:Sensor:s1".parse().expect("valid URI");
        assert_eq!(
            walk_start(&PageWindow::after(101, boundary)),
            PageStart::Cursor(Some(PageCursor::After("urn:ngsi-ld:Sensor:s1".parse().expect("valid URI"))))
        );
    }
}
