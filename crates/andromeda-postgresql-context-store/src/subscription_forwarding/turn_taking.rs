//! Reading what is overdue so that the registrations take turns.
//!
//! A pass reads a page of what is due, and one source that does not answer can
//! owe more rows than a page holds, all of them longer overdue than what the
//! others are owed. So the longest overdue row of each registration comes before
//! the second of any, whatever the backlog of one.

use andromeda_postgresql_seaquery::aggregate::row_number;
use sea_query::{Alias, ColumnRef, Expr, IntoColumnRef, Order, Query, SelectStatement, WindowStatement};

/// The relation the overdue rows are ranked in.
const OVERDUE: &str = "overdue";

/// The place of a row among the overdue ones of its registration.
const TURN: &str = "turn";

/// The instant a row fell due.
const DUE: &str = "due";

/// The first `limit` of the rows `overdue` reads, answering its columns
/// `answered`, the registrations taking turns by `registration` and the longest
/// overdue row of each going first by `due`.
pub(crate) fn taking_turns<const N: usize>(
    mut overdue: SelectStatement,
    answered: [String; N],
    registration: impl IntoColumnRef,
    due: impl IntoColumnRef,
    limit: u32,
) -> SelectStatement {
    let due: ColumnRef = due.into_column_ref();
    let mut turn = WindowStatement::partition_by(registration.into_column_ref());
    turn.order_by(due.clone(), Order::Asc);
    overdue
        .expr_as(Expr::col(due), Alias::new(DUE))
        .expr_window_as(row_number(), turn, Alias::new(TURN));
    let relation = Alias::new(OVERDUE);
    Query::select()
        .columns(answered.map(|column| (relation.clone(), Alias::new(column))))
        .from_subquery(overdue, relation.clone())
        .order_by((relation.clone(), Alias::new(TURN)), Order::Asc)
        .order_by((relation, Alias::new(DUE)), Order::Asc)
        .limit(u64::from(limit))
        .to_owned()
}
