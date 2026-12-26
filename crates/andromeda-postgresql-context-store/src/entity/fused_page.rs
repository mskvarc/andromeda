//! A settled page's heads and the rows of the heads it keeps, read in one
//! statement.
//!
//! A page whose heads need nothing between their read and their rows reads
//! both in one statement, so one snapshot answers the page's selection, every
//! head's version and every row, over one round trip. The page's heads
//! statement is numbered in the order it reads its heads and every head it
//! read is counted; each head's rows are read in a subquery lateral to it
//! while its position lies within the page:
//!
//! ```sql
//! SELECT p.<head>, [p.total_count,] p.read_position, p.read_heads, ca.*
//! FROM (
//!   SELECT w.*, ROW_NUMBER() OVER (ORDER BY w.<sort keys>) AS read_position,
//!          COUNT(*) OVER () AS read_heads
//!   FROM (<heads statement, its sort keys selected>) AS w
//!   [ORDER BY read_position DESC]
//! ) AS p
//! LEFT JOIN LATERAL (
//!   SELECT <row columns> FROM current_attributes ca
//!   WHERE ca.entity_key = p.entity_key [AND <selection>] AND p.read_position <= $limit
//!   OFFSET 0
//! ) AS ca ON TRUE
//! ORDER BY p.<sort keys> | p.read_position DESC
//! ```
//!
//! The head past the page's limit, read to tell whether the collection
//! continues, reads no row: it arrives as one row of its own whose row columns
//! are null. So does every head of a page cut from a prefix of an in-memory
//! index's candidates that comes back short of its limit and the head past
//! it, since that page may continue past the prefix's last candidate: its rows
//! are read only `AND p.read_heads > $limit`. Every row carries how many heads
//! the page read, so the first one settles the page's reach before any Entity
//! is read; the count waits for every head, which the page reads before its
//! first row in any case.
//!
//! A page read ascending is ordered by the heads' own sort keys, which the
//! window's input already sorts, so the rows arrive in that order through a
//! nested loop and nothing is sorted; ordered by the position the window
//! numbers, which PostgreSQL does not know follows the keys, every row of the
//! page would be sorted. A page read descending, a backward cursor's or the
//! from-end page, is presented ascending: its heads are sorted back by their
//! position before any row is read, which sorts the page's heads and none of
//! its rows.

use crate::{
    column_contract,
    current_attribute::read::{LateralRows, RowSelection, RowStatement},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    geo::read_through::ReadThrough,
    projection::instance_system_times::InstanceSystemTimes,
    read_order::ReadOrder,
};
use andromeda_postgresql_context_query::{
    entity_head::EntityHead,
    entity_page::{PageOrder, TOTAL_COUNT_COLUMN},
};
use andromeda_postgresql_seaquery::aggregate::{count_over_all, row_number};
use sea_query::{Alias, Asterisk, Expr, ExprTrait, Iden, IntoIden, Order, Query, SelectStatement, SimpleExpr, WindowStatement};
use std::convert;

/// The heads statement as the window numbering it reads it.
#[derive(Iden, Clone, Copy)]
#[iden = "w"]
struct Heads;

/// The numbered heads as the statement reads them.
#[derive(Iden, Clone, Copy)]
#[iden = "p"]
struct Positioned;

/// The columns a fused page's statement numbers and counts its heads under,
/// selected one after the other.
#[derive(Iden, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadPositions {
    /// The head's place among the heads in the order the page reads them,
    /// from 1.
    #[iden = "read_position"]
    Position,
    /// How many heads the page read, the head past its limit included.
    #[iden = "read_heads"]
    Heads,
}

column_contract! {
    ReadPositions named ReadPositions, by convert::identity;
    'r {
        /// The head's place in the order the page reads its heads, from 1.
        Position => read_position: i64,
        /// How many heads the page read.
        Heads => read_heads: i64,
    }
}

/// A settled page's heads statement, and how the statement around it reads
/// the page.
#[derive(Debug)]
pub struct FusedPage<'a> {
    /// The heads statement, as the page's query built it.
    pub heads: SelectStatement,
    /// The keys `heads` orders the heads by.
    pub order: &'a PageOrder,
    /// The order `heads` reads the heads in.
    pub read_order: ReadOrder,
    /// Whether the rows of `heads` carry the total.
    pub total: CountPolicy,
    /// How many heads the page keeps, the first this many `heads` reads.
    pub limit: u32,
    /// How far `heads` reads through the matches: a page that stops at the
    /// last candidate of a prefix reads its rows only when it also read the
    /// head past its limit.
    pub read_through: ReadThrough,
}

impl FusedPage<'_> {
    /// The statement reading the page's heads beside the rows `selection`
    /// takes of each head the page keeps, in the branch `target` names, each
    /// instance's own system times selected as `instance_times` asks, the
    /// heads presented ascending whichever way `heads` reads them.
    #[must_use]
    pub fn statement(self, target: &ContextTarget, selection: &RowSelection, instance_times: InstanceSystemTimes) -> RowStatement {
        let FusedPage {
            mut heads,
            order,
            read_order,
            total,
            limit,
            read_through,
        } = self;
        order.project_onto(&mut heads);
        let mut window = WindowStatement::new();
        order.order_by(&mut window, &Heads.into_iden());
        let mut positioned = Query::select();
        positioned
            .column((Heads, Asterisk))
            .expr_window_as(row_number(), window, ReadPositions::Position)
            .expr_as(count_over_all(), ReadPositions::Heads)
            .from_subquery(heads, Heads);
        let mut select = Query::select();
        for member in EntityHead::ALL {
            select.column((Positioned, member));
        }
        match total {
            CountPolicy::Emit => {
                select.column((Positioned, Alias::new(TOTAL_COUNT_COLUMN)));
            }
            CountPolicy::Omit => {}
        }
        select.columns([ReadPositions::Position, ReadPositions::Heads].map(|column| (Positioned, column)));
        match read_order {
            ReadOrder::Ascending => {
                select.from_subquery(positioned.take(), Positioned);
                order.order_by(&mut select, &Positioned.into_iden());
            }
            ReadOrder::Descending => {
                positioned.order_by(ReadPositions::Position, Order::Desc);
                select
                    .from_subquery(positioned.take(), Positioned)
                    .order_by((Positioned, ReadPositions::Position), Order::Desc);
            }
        }
        let lateral = LateralRows {
            entity_key: Expr::col((Positioned, EntityHead::EntityKey)),
            selection,
            read_while: rows_read_while(limit, read_through),
        };
        RowStatement::of_lateral(select, target, lateral, instance_times)
    }
}

/// The condition on a numbered head under which its rows are read: the page of
/// `limit` heads keeps it, and the page, which reads through its matches as
/// `read_through` says, misses none of its heads.
fn rows_read_while(limit: u32, read_through: ReadThrough) -> SimpleExpr {
    let limit = i64::from(limit);
    let kept = Expr::col((Positioned, ReadPositions::Position)).lte(limit);
    match read_through {
        ReadThrough::EveryMatch => kept,
        ReadThrough::LastCandidate => kept.and(Expr::col((Positioned, ReadPositions::Heads)).gt(limit)),
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        current_attribute::read::{RowSelection, row_columns::RowColumn},
        entity::fused_page::{FusedPage, ReadPositions},
        result_columns::{
            contract_start,
            fixtures::{contract_names, selected_columns, selected_names},
        },
    };
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_query::{
        count_policy::CountPolicy,
        cursor::PageCursor,
        entity::compiled::CompiledEntityQuery,
        entity_constraint::EntityConstraint,
        entity_selection::EntitySelection,
        geo::read_through::ReadThrough,
        page_window::{PageStart, PageWindow},
        projection::instance_system_times::InstanceSystemTimes,
        type_selection::TypeSelection,
    };
    use andromeda_postgresql_context_query::{entity::build_query, entity_head::EntityHead, entity_page::TOTAL_COUNT_COLUMN};
    use andromeda_postgresql_query::{ordering::ordering_reach::OrderingReach, query_names::QueryNames};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey, resolved_names::ResolvedNames};
    use iri_rs::IriBuf;
    use pretty_assertions::assert_eq;
    use sea_query::{PostgresQueryBuilder, SelectStatement};

    /// The Vehicles, the one type every page here selects.
    fn vehicles() -> CompiledEntityQuery {
        let vehicle = IriBuf::new("https://example.com/Vehicle".to_owned()).expect("a valid IRI");
        let selection = EntitySelection::builder()
            .selectors(vec![
                EntityConstraint::builder().type_selection(Some(TypeSelection::single(vehicle.into()))).build(),
            ])
            .build();
        CompiledEntityQuery::builder().selection(selection).build()
    }

    /// `Vehicle` at type key 1.
    fn names() -> QueryNames {
        QueryNames {
            types: ResolvedNames::from_pairs([("https://example.com/Vehicle".parse().expect("a valid type name"), EntityTypeNameKey::from(1))]),
            ..QueryNames::default()
        }
    }

    /// The statement reading the page `window` selects of the Vehicles, counted
    /// as `count` asks, with the rows `selection` takes of each head it keeps.
    fn fused(window: &PageWindow, count: CountPolicy, selection: &RowSelection) -> SelectStatement {
        fused_through(ReadThrough::EveryMatch, window, count, selection)
    }

    /// [`fused`], its heads read through the matches as `read_through` says.
    fn fused_through(read_through: ReadThrough, window: &PageWindow, count: CountPolicy, selection: &RowSelection) -> SelectStatement {
        let built = build_query(
            &ContextTarget::Live,
            &vehicles(),
            &window.with_lookahead(),
            count,
            &names(),
            OrderingReach::Whole,
        )
        .expect("a valid page");
        let page = FusedPage {
            heads: built.select,
            order: &built.order,
            read_order: built.read_order,
            total: count,
            limit: window.limit,
            read_through,
        };
        page.statement(&ContextTarget::Live, selection, InstanceSystemTimes::Needed).select().clone()
    }

    /// The keys of two Attributes, so the selection binds them as one array.
    fn speed_and_brand() -> Vec<AttributeNameKey> {
        vec![AttributeNameKey::from(4), AttributeNameKey::from(7)]
    }

    /// Clause 5.5.9: one statement reads the page of 100 and the element past
    /// it, numbers the heads in the order the page reads them and counts them,
    /// and reads the rows of the first 100 alone, ordered by the heads' own
    /// key.
    #[test]
    fn a_type_page_reads_its_heads_and_rows_in_one_statement() {
        assert_statement_snapshot!(
            "fused-page-a-type-page-reads-its-heads-and-rows-in-one-statement",
            fused(&PageWindow::offset(100, 0), CountPolicy::Omit, &RowSelection::Every)
        );
    }

    /// Clause 5.5.9: a page cut from a prefix of an index's candidates may
    /// continue past the prefix, so its statement reads the rows of the first
    /// 100 heads only when it also read the head past them.
    #[test]
    fn a_page_cut_from_a_prefix_reads_rows_only_once_it_is_full() {
        assert_statement_snapshot!(
            "fused-page-a-page-cut-from-a-prefix-reads-rows-only-once-it-is-full",
            fused_through(ReadThrough::LastCandidate, &PageWindow::offset(100, 0), CountPolicy::Omit, &RowSelection::Every)
        );
    }

    /// Clause 5.7.2: `attrs` reads the rows of the named Attributes alone.
    #[test]
    fn a_narrowed_page_reads_only_the_named_attributes() {
        assert_statement_snapshot!(
            "fused-page-a-narrowed-page-reads-only-the-named-attributes",
            fused(&PageWindow::offset(100, 0), CountPolicy::Omit, &RowSelection::Named(speed_and_brand()))
        );
    }

    /// Clause 4.21: `omit` reads the rows of every Attribute but the omitted
    /// ones.
    #[test]
    fn an_omitting_page_reads_every_other_attribute() {
        assert_statement_snapshot!(
            "fused-page-an-omitting-page-reads-every-other-attribute",
            fused(&PageWindow::offset(100, 0), CountPolicy::Omit, &RowSelection::AllBut(speed_and_brand()))
        );
    }

    /// Clause 5.5.9.1: a backward cursor's page is read descending from its
    /// boundary and numbered in that order, so its lookahead is the head
    /// read last; it is presented ascending.
    #[test]
    fn a_page_read_descending_orders_its_heads_descending() {
        let boundary: Identifier = "urn:ngsi-ld:Vehicle:v0042".parse().expect("a valid identifier");
        let window = PageWindow {
            limit: 10,
            start: PageStart::Cursor(Some(PageCursor::Before(boundary))),
        };
        assert_statement_snapshot!(
            "fused-page-a-page-read-descending-orders-its-heads-descending",
            fused(&window, CountPolicy::Omit, &RowSelection::Every)
        );
    }

    /// Clause 6.3.13: the total the heads carry on every row is carried
    /// through beside each head.
    #[test]
    fn a_counted_page_carries_its_total() {
        assert_statement_snapshot!(
            "fused-page-a-counted-page-carries-its-total",
            fused(&PageWindow::offset(100, 0), CountPolicy::Emit, &RowSelection::Every)
        );
    }

    /// The statement selects the head, the total when the heads carry one and
    /// the positions in the order their readers read them, then the row its
    /// lateral subquery selects in the order the row's reader reads it.
    #[test]
    fn the_statement_selects_the_head_the_positions_and_the_row_as_their_readers_read_them() {
        for count in [CountPolicy::Omit, CountPolicy::Emit] {
            let sql = fused(&PageWindow::offset(10, 0), count, &RowSelection::Every).to_string(PostgresQueryBuilder);
            let total = match count {
                CountPolicy::Emit => vec![TOTAL_COUNT_COLUMN.to_owned()],
                CountPolicy::Omit => Vec::new(),
            };
            let expected: Vec<String> = contract_names::<EntityHead>()
                .chain(total)
                .chain(contract_names::<ReadPositions>())
                .chain(["*".to_owned()])
                .collect();
            assert_eq!(selected_names(&sql), expected);
            let (_, lateral) = sql.split_once("LEFT JOIN LATERAL (").expect("the rows are read in a lateral subquery");
            assert_eq!(contract_start::<RowColumn, _>(&selected_columns(lateral)), Ok(0));
        }
    }
}
