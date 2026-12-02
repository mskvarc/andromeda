//! The fences a walk keeps each Entity it yields behind: the filters it
//! tests on the Entity's search row and the probe of its own instances, each
//! a lateral subquery behind `OFFSET 0`, one row when the Entity passes.
//!
//! The planner can neither merge a fenced subquery into the walk nor turn it
//! into a join, so the walk visits its Entities in order, tests each in turn
//! and stops once the statement has its rows.

use crate::{
    entity_conditions::all_of,
    page_walk::{Walked, walked_rows},
};
use andromeda_postgresql_query::{entity_row_refs::EntityRowRefs, sort_key::KeyOrder};
use andromeda_postgresql_schema::current::EntitySearch;
use andromeda_postgresql_seaquery::literal::int_literal;
use sea_query::{Alias, Asterisk, Condition, Expr, ExprTrait, Iden, JoinType, Query, SelectStatement, SimpleExpr};

/// The name of the probe a walk joins to each Entity it visits, one row when
/// the Entity passes and none otherwise.
#[derive(Iden, Clone, Copy)]
#[iden = "kept"]
struct Kept;

/// The name of the filters a walk tests each Entity it yields by, one row
/// when the Entity passes and none otherwise.
#[derive(Iden, Clone, Copy)]
#[iden = "filtered"]
struct Filtered;

/// Each Entity `selection` yields, kept when `tested` and `probe` hold over
/// the [`walked_rows`] of `rows` and each of `gates` holds, ordered by the
/// sort columns `ordered_by` names.
///
/// `selection` is read as a subquery behind its `LIMIT`, or behind `OFFSET 0`
/// without one, and the filters and the probe as lateral subqueries behind
/// `OFFSET 0`, which keeps the planner from merging any into another: it
/// visits the Entities in order, tests each in turn, and stops once the
/// statement has its rows.
pub(crate) fn probed<'k>(
    rows: &EntityRowRefs,
    selection: SelectStatement,
    ordered_by: impl IntoIterator<Item = &'k (Alias, KeyOrder)>,
    tested: Vec<Condition>,
    probe: Condition,
    gates: Vec<SimpleExpr>,
) -> SelectStatement {
    let mut matches = Query::select();
    matches.column((Walked, Asterisk)).from_subquery(selection, Walked);
    if !tested.is_empty() {
        matches.join_lateral(JoinType::InnerJoin, searched(&walked_rows(rows), all_of(tested)), Filtered, Condition::all());
    }
    matches.join_lateral(JoinType::InnerJoin, fenced(probe), Kept, Condition::all());
    for gate in gates {
        matches.and_where(gate);
    }
    for (column, key_order) in ordered_by {
        key_order.order_by(&mut matches, Expr::col((Walked, column.clone())));
    }
    matches.take()
}

/// `SELECT 1` when `condition` holds, behind `OFFSET 0`, which the planner can
/// neither merge into the statement it is joined to nor turn into a join.
fn fenced(condition: Condition) -> SelectStatement {
    let mut fence = Query::select();
    fence.expr(int_literal(1)).cond_where(condition).offset(0);
    fence.take()
}

/// `SELECT 1` from the search row of the Entity `walked` names, looked up by
/// its key, when `condition` holds over it, behind `OFFSET 0` as [`fenced`].
fn searched(walked: &EntityRowRefs, condition: Condition) -> SelectStatement {
    let mut fence = Query::select();
    fence
        .expr(int_literal(1))
        .from(walked.table(EntitySearch::Table))
        .cond_where(
            Condition::all()
                .add(walked.search_column(EntitySearch::EntityKey).eq(walked.entity_key_column()))
                .add(condition),
        )
        .offset(0);
    fence.take()
}
