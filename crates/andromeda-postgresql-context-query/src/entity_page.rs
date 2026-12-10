//! The first stage of a paginated entity query: the page is cut from the
//! matching entities on its own, and the head of each Entity it kept is read
//! for the rows it kept. The Entities' `current_attributes` rows are the second
//! stage, read by the keys this one returns.
//!
//! PostgreSQL evaluates a statement's select list below its `LIMIT`, so a
//! column projected beside `LIMIT n OFFSET m` is read for all `m + n` rows the
//! window walks, not for the `n` it returns. The page therefore projects the
//! entity key, the total and its sort keys, and the statement around it looks
//! each kept row's `entities` and `entity_search` rows up by key, reading the
//! head ([`EntityHead`]), which carries the clause 4.8 system attributes a
//! `sysAttrs` answer writes. The lookup is a lateral subquery capped at one
//! row, which PostgreSQL never flattens into a join of its own: it runs once
//! per kept row on the two primary keys, never as a scan of either relation.
//! Rows read out of a derived table have no order of their own, so the outer
//! statement restates the page's order on the columns the page projected its
//! keys under: clause 4.23.1 returns the entities sorted, and clause 5.5.9
//! pages over that order.

use crate::entity_head::{EntityHead, select_head};
use andromeda_ngsi_ld_query::count_policy::CountPolicy;
use andromeda_postgresql_query::{
    entity_row_refs::EntityRowRefs,
    sort_key::{KeyOrder, SortKey},
};
use andromeda_postgresql_schema::current::{Entities, EntitySearch};
use andromeda_postgresql_seaquery::{aggregate::count_over_all, branch::qualified, scalar_subquery::scalar_subquery};
use derive_more::TryFrom;
use sea_query::{Alias, Condition, DynIden, Expr, ExprTrait, IntoIden, JoinType, OrderedStatement, Query, SelectStatement, SimpleExpr};

/// Column name the total of a counted query is read back under.
///
/// A plain page carries the total on every row as [`PageTotal`] says, a gated
/// page on the rows of the branch that read every candidate, and the head
/// statement carries it through to each row. The entity repository reads it
/// back under this name, so the two have to agree; it is a constant rather
/// than a literal for exactly that reason.
pub const TOTAL_COUNT_COLUMN: &str = "total_count";

/// Column name a gated page's rows name the step that answered it under.
pub const GATED_STEP_COLUMN: &str = "gated_step";

/// Column name the heads of a page narrowed to a horizon say under whether
/// the distance each is sorted by lies within it; `NULL` for a head measured
/// at no distance.
pub const WITHIN_HORIZON_COLUMN: &str = "within_horizon";

/// The step of a gated page that answered it, as its rows name it under
/// [`GATED_STEP_COLUMN`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, TryFrom)]
#[try_from(repr)]
#[repr(i16)]
pub enum GatedStep {
    /// The short walk filled the page: the matches are dense where the
    /// selection starts.
    ShortWalk = 1,
    /// The candidates numbered at most the bound and the page was cut from
    /// them.
    Candidates = 2,
    /// More candidates qualified and the selection was walked.
    FullWalk = 3,
    /// The short walk fell short and the walk on past it filled the page:
    /// the matches are sparser where the selection starts than a short walk
    /// fills a page from.
    ContinuedWalk = 4,
}

/// What the rows of a plain page carry as the clause 6.3.13 total.
#[derive(Debug, Clone)]
pub enum PageTotal {
    /// No total.
    Omitted,
    /// `COUNT(*) OVER ()`, which PostgreSQL evaluates over every row the
    /// page's filters keep, buffering them all, before the window cuts the
    /// page.
    Windowed,
    /// The count statement, run once as a scalar subquery of the page, which
    /// then reads no more of its selection than its window does.
    Counted(Box<SelectStatement>),
}

impl PageTotal {
    /// Whether the page's rows carry a total.
    #[must_use]
    pub const fn carried(&self) -> CountPolicy {
        match self {
            PageTotal::Omitted => CountPolicy::Omit,
            PageTotal::Windowed | PageTotal::Counted(_) => CountPolicy::Emit,
        }
    }
}

/// Whether a page's rows name the step of a gated page that answered it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepColumn {
    /// Each row carries the step under [`GATED_STEP_COLUMN`].
    Named,
    /// The rows carry no step.
    Unnamed,
}

/// The name the head statement reads the page under.
const PAGE: &str = "page";

/// The name the lookup reads each kept row's search row under.
const SEARCH: &str = "s";

/// The name the lookup reads each kept row's identity row under.
const IDENTITY: &str = "e";

/// The name the head statement reads one kept row's lookup under.
const LOOKUP: &str = "stored";

/// A page projecting its entity key and its sort keys, and the order it is
/// read in.
#[derive(Debug, Clone)]
pub struct ProjectedPage {
    /// The page statement.
    pub select: SelectStatement,
    /// Each sort key's column and direction, in the order they decide.
    pub order: Vec<(Alias, KeyOrder)>,
}

/// Project `page`'s entity key, its total as `total` says, and each of
/// `keys` under `sort_<n>`, and order it by those columns.
#[must_use]
pub fn projected_page(mut page: SelectStatement, rows: &EntityRowRefs, keys: Vec<SortKey>, total: PageTotal) -> ProjectedPage {
    page.expr(rows.entity_key_column());
    match total {
        PageTotal::Omitted => {}
        PageTotal::Windowed => {
            page.expr_as(count_over_all(), Alias::new(TOTAL_COUNT_COLUMN));
        }
        PageTotal::Counted(count) => {
            page.expr_as(scalar_subquery(*count), Alias::new(TOTAL_COUNT_COLUMN));
        }
    }
    let order = keys
        .into_iter()
        .enumerate()
        .map(|(position, key)| {
            let column = sort_column(position);
            let (expression, order) = key.into_parts();
            page.expr_as(expression, column.clone());
            order.order_by(&mut page, Expr::col(column.clone()));
            (column, order)
        })
        .collect();
    ProjectedPage { select: page, order }
}

/// The column a page projects its key in `position` under.
#[must_use]
pub fn sort_column(position: usize) -> Alias {
    Alias::new(format!("sort_{position}"))
}

/// `column` of the page, as the statement [`heads_over`] builds reads it.
pub(crate) fn page_column(column: Alias) -> SimpleExpr {
    Expr::col((Alias::new(PAGE), column))
}

/// The order a page's heads are read in: each sort key by the column the page
/// projects it under, beside the order the key runs in, in the order the keys
/// decide.
#[derive(Debug, Clone)]
pub struct PageOrder(Vec<(Alias, KeyOrder)>);

impl PageOrder {
    /// Select each key beside the head on `heads`, a statement
    /// [`heads_over`] built, under the column the page projects it under, so
    /// a statement reading `heads` restates the page's order on those
    /// columns.
    pub fn project_onto(&self, heads: &mut SelectStatement) {
        for (column, _) in &self.0 {
            // clone: the order keeps its columns for each statement it orders
            heads.expr_as(page_column(column.clone()), column.clone());
        }
    }

    /// Order `statement`, a select or a window, by each key in its order, the
    /// key read as the column of `relation` the page projects it under.
    pub fn order_by<S: OrderedStatement>(&self, statement: &mut S, relation: &DynIden) {
        for (column, key_order) in &self.0 {
            // clone: the order keeps its columns for each statement it orders, all reading one relation
            key_order.order_by(statement, Expr::col((relation.clone(), column.clone())));
        }
    }
}

/// Read the head of every Entity a projected `page` keeps, in its order,
/// with the total `count` says the page carries and the gated step `step`
/// says it names, beside that order.
#[must_use]
pub fn heads_over(page: ProjectedPage, rows: &EntityRowRefs, count: CountPolicy, step: StepColumn) -> (SelectStatement, PageOrder) {
    let ProjectedPage { select: page, order } = page;
    let mut heads = Query::select();
    // The page carries no search row of its own beyond what its filters
    // joined; the head is read by the key the page projected.
    for member in EntityHead::ALL {
        heads.column((Alias::new(LOOKUP), member));
    }
    match count {
        CountPolicy::Emit => {
            heads.expr_as(Expr::col((Alias::new(PAGE), Alias::new(TOTAL_COUNT_COLUMN))), Alias::new(TOTAL_COUNT_COLUMN));
        }
        CountPolicy::Omit => {}
    }
    match step {
        StepColumn::Named => {
            heads.expr_as(Expr::col((Alias::new(PAGE), Alias::new(GATED_STEP_COLUMN))), Alias::new(GATED_STEP_COLUMN));
        }
        StepColumn::Unnamed => {}
    }
    heads
        .from_subquery(page, Alias::new(PAGE))
        .join_lateral(JoinType::InnerJoin, stored_head_lookup(rows), Alias::new(LOOKUP), Condition::all());
    let order = PageOrder(order);
    order.order_by(&mut heads, &Alias::new(PAGE).into_iden());
    (heads.take(), order)
}

/// The identity and search rows of the page row the lookup is lateral to,
/// read by their shared key.
///
/// The `LIMIT 1` is what keeps the lookup a per-row probe: PostgreSQL pulls a
/// plain subquery up into the join above it, where the planner may hash the
/// whole relation for a hundred kept rows, but never one that limits its rows.
/// The key is unique, so the limit drops nothing.
fn stored_head_lookup(rows: &EntityRowRefs) -> SelectStatement {
    let (identity, search) = (Alias::new(IDENTITY), Alias::new(SEARCH));
    let mut lookup = Query::select();
    select_head(&mut lookup, identity.clone(), search.clone());
    lookup
        .from_as(qualified(rows.schema(), Entities::Table), identity.clone())
        .join_as(
            JoinType::InnerJoin,
            qualified(rows.schema(), EntitySearch::Table),
            search.clone(),
            Expr::col((search, EntitySearch::EntityKey)).equals((identity.clone(), Entities::EntityKey)),
        )
        .and_where(Expr::col((identity, Entities::EntityKey)).equals((Alias::new(PAGE), Entities::EntityKey)))
        .limit(1)
        .take()
}

#[cfg(test)]
mod tests {
    use crate::entity_page::{PageTotal, StepColumn, heads_over, projected_page};
    use andromeda_ngsi_ld_query::ordering::sort_direction::SortDirection;
    use andromeda_postgresql_query::{
        entity_row_refs::EntityRowRefs,
        sort_key::{KeyOrder, NullPlacement, SortKey},
    };
    use andromeda_postgresql_schema::current::Entities;
    use andromeda_postgresql_seaquery::{aggregate::count_all, assert_statement_snapshot};
    use sea_query::{Alias, IntoIden, Query, SelectStatement};

    fn windowed_page() -> SelectStatement {
        Query::select().from(Entities::Table).limit(100).offset(5000).take()
    }

    /// The heads of the Entities `page` keeps, in the order `keys` sorts
    /// them, carrying `total`.
    fn heads_of(page: SelectStatement, rows: &EntityRowRefs, keys: Vec<SortKey>, total: PageTotal) -> SelectStatement {
        let carried = total.carried();
        heads_over(projected_page(page, rows, keys, total), rows, carried, StepColumn::Unnamed).0
    }

    fn by_id(rows: &EntityRowRefs) -> Vec<SortKey> {
        vec![SortKey::new(
            rows.identity_column(Entities::Id),
            KeyOrder::new(SortDirection::Ascending, NullPlacement::Unstated),
        )]
    }

    /// The heads are read for the page's rows alone, outside the window, and
    /// the page's order is restated on the column it projected its key under.
    #[test]
    fn the_heads_are_read_outside_the_window_in_the_pages_order() {
        let rows = EntityRowRefs::unaliased(None);
        let heads = heads_of(windowed_page(), &rows, by_id(&rows), PageTotal::Omitted);
        assert_statement_snapshot!("entity-page-the-heads-are-read-outside-the-window-in-the-pages-order", heads);
    }

    /// The total counts the matching entities inside the page, before the
    /// window cuts it, and is carried out under the name the store reads.
    #[test]
    fn the_total_is_counted_inside_the_page_and_carried_out() {
        let rows = EntityRowRefs::unaliased(None);
        let heads = heads_of(windowed_page(), &rows, by_id(&rows), PageTotal::Windowed);
        assert_statement_snapshot!("entity-page-the-total-is-counted-inside-the-page-and-carried-out", heads);
    }

    /// A total counted on its own is read once beside the page, as a scalar
    /// subquery of it, and carried out under the same name.
    #[test]
    fn a_counted_total_is_read_once_beside_the_page_and_carried_out() {
        let rows = EntityRowRefs::unaliased(None);
        let count = Query::select().expr(count_all()).from(Entities::Table).take();
        let heads = heads_of(windowed_page(), &rows, by_id(&rows), PageTotal::Counted(Box::new(count)));
        assert_statement_snapshot!("entity-page-a-counted-total-is-read-once-beside-the-page-and-carried-out", heads);
    }

    /// Every key keeps its direction and its null placement at both levels.
    #[test]
    fn each_key_is_restated_with_its_direction_and_null_placement() {
        let rows = EntityRowRefs::unaliased(None);
        let keys = vec![
            SortKey::new(
                rows.identity_column(Entities::CreatedAt),
                KeyOrder::new(SortDirection::Descending, NullPlacement::Last),
            ),
            SortKey::new(
                rows.identity_column(Entities::Id),
                KeyOrder::new(SortDirection::Ascending, NullPlacement::Unstated),
            ),
        ];
        let heads = heads_of(windowed_page(), &rows, keys, PageTotal::Omitted);
        assert_statement_snapshot!("entity-page-each-key-is-restated-with-its-direction-and-null-placement", heads);
    }

    /// A Snapshot branch's heads are looked up in the branch's own schema.
    #[test]
    fn a_branch_page_looks_its_heads_up_in_the_branch_schema() {
        let rows = EntityRowRefs::unaliased(Some(Alias::new("snap_5").into_iden()));
        let heads = heads_of(windowed_page(), &rows, by_id(&rows), PageTotal::Omitted);
        assert_statement_snapshot!("entity-page-a-branch-page-looks-its-heads-up-in-the-branch-schema", heads);
    }
}
