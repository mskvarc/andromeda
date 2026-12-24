//! The value in effect at each aggregated instant, for an `aggrGroupBy` key that
//! reads the value of an attribute.
//!
//! What is in effect changes only where an instance of the attribute is placed, so
//! the values divide the time into spans ([`crate::key_spans`]). The instances are
//! read once for the statement of the Entity ([`crate::key_history`]), and the
//! rule of [`crate::in_effect_order`] is applied at each instant one is placed at,
//! in two steps:
//!
//! 1. Of the instances of a dataset placed at one instant one stands, until the
//!    next instant the dataset has an instance at. Those placed before the window
//!    are placed where it opens, so the last of them stands there.
//! 2. Of what stands in the datasets one is in effect. Where a value is placed, it
//!    is one placed there, since it was placed last. Where nothing but deletions
//!    is, it is the last of the values still standing, so those are compared at
//!    the deletions they outlast and nowhere else.
//!
//! The first step sorts the instances, and the second sorts them again with the
//! values that stand at each such deletion, at most one of each dataset. Neither
//! grows with the instances the value is looked up for.
//!
//! The path of the key is applied to the instance ([`PathTarget`]) and not to the
//! choice: an instance holding nothing at the path is in effect all the same, and
//! names no group.

use crate::{
    group_key_term::ValueKeyColumns,
    in_effect_order::{HasValue, PlacedAt, in_effect_first, placed_on, standing_first},
    key_history::instances_in_force,
    key_spans::{KeyForm, KeySpans, KeyText, OpensAt},
};
use andromeda_ngsi_ld_query::temporal::{grouping::term_names::TermNames, window::TemporalWindow};
use andromeda_postgresql_query::{
    history_source::{HistoryBranch, HistoryOf, axis::axis_column},
    q_predicate::{path_target::PathTarget, resolved_filter::ResolvedTerm},
};
use andromeda_postgresql_seaquery::{
    aggregate::{array_agg_ordered, bool_or, lead},
    catalog_function::generate_series,
    literal::int_literal,
    open_instant::or_end_of_time,
    pg_array::{array_subscript, width_bucket},
    scalar_subquery::scalar_subquery,
};
use andromeda_postgresql_stored_form::{history_grain::HistoryGrain, tombstone::carries_a_value};
use sea_query::{
    Asterisk,
    ColumnRef,
    CommonTableExpression,
    DynIden,
    Expr,
    ExprTrait,
    Func,
    Iden,
    IntoColumnRef,
    IntoIden,
    JoinType,
    Order,
    OverStatement,
    Query,
    SelectStatement,
    SimpleExpr,
    UnionType,
    WindowStatement,
    WithClause,
};

/// Alias `ahk`: an instance of the key attribute, or the target of the path in it.
#[derive(Iden, Clone, Copy)]
#[iden = "ahk"]
struct KeyInstance;

/// Alias `key`: what an instance keys its group by.
#[derive(Iden, Clone, Copy)]
#[iden = "key"]
struct Key;

/// CTE `standing`: the instance of each dataset that stands from each instant the
/// dataset has one at.
#[derive(Iden, Clone, Copy)]
#[iden = "standing"]
struct Standing;

/// Column `closes_at`: the instant the dataset has its next instance at, SQL
/// `NULL` for the last one.
#[derive(Iden, Clone, Copy)]
#[iden = "closes_at"]
struct ClosesAt;

/// CTE `deletions`: the instants nothing but deletions are placed at, in one array.
#[derive(Iden, Clone, Copy)]
#[iden = "deletions"]
struct Deletions;

/// Alias `outlasted`: a deletion a value stands at.
#[derive(Iden, Clone, Copy)]
#[iden = "outlasted"]
struct Outlasted;

/// Column `position`: the place of a deletion in the array of [`Deletions`].
#[derive(Iden, Clone, Copy)]
#[iden = "position"]
struct Position;

/// What one value key reads of the instance in effect.
pub(crate) struct ValueReading<'k> {
    /// The path of the key with its names resolved, `None` when one of them was
    /// never recorded, so that nothing is in effect at it anywhere.
    pub(crate) path: Option<ResolvedTerm<'k>>,
    /// The vocabulary terms keyed by their name.
    pub(crate) term_names: &'k TermNames,
}

/// The spans of the value the grouping term `index` keys on.
pub(crate) fn value_spans(index: usize) -> KeySpans {
    KeySpans::named(&format!("value_in_effect_{index}"))
}

/// The CTE of [`value_spans`]: those of the history of the Entity `of` names that
/// hold at an instant of `window`.
pub(crate) fn value_in_effect(
    index: usize,
    reading: &ValueReading<'_>,
    branch: &HistoryBranch,
    of: &HistoryOf,
    window: TemporalWindow,
) -> CommonTableExpression {
    let once = |name: DynIden, query: SelectStatement| CommonTableExpression::new().query(query).table_name(name).materialized(true).to_owned();
    let read_once = WithClause::new()
        .cte(once(Standing.into_iden(), standing(reading, branch, of, window)))
        .cte(once(Deletions.into_iden(), deletions()))
        .to_owned();
    let mut changes = Query::select();
    changes
        .distinct_on([(Standing, OpensAt)])
        .column((Standing, OpensAt))
        .column((Standing, KeyText))
        .column((Standing, KeyForm))
        .from_subquery(at_each_change(), Standing)
        .order_by((Standing, OpensAt), Order::Asc);
    in_effect_first(&mut changes, Standing);
    changes.with_cte(read_once);
    value_spans(index).opened_by(changes)
}

/// The rows of [`Standing`].
fn standing(reading: &ValueReading<'_>, branch: &HistoryBranch, of: &HistoryOf, window: TemporalWindow) -> SelectStatement {
    let axis = axis_column(window.timeproperty);
    let target = reading.path.as_ref().and_then(PathTarget::below_the_row);
    let row: DynIden = if target.is_some() {
        PathTarget::row_alias().into_iden()
    } else {
        KeyInstance.into_iden()
    };
    let placed = || placed_on(row.clone(), axis);
    let opens_at = window
        .interval
        .opening()
        .map_or_else(placed, |opening| Func::greatest([placed(), Expr::val(*opening)]).into());
    let attribute = reading.path.as_ref().map(ResolvedTerm::attribute);
    let mut last_placed = Query::select();
    last_placed
        .column((row.clone(), Asterisk))
        .expr_as(placed(), PlacedAt)
        .expr_as(opens_at, OpensAt)
        .distinct_on::<ColumnRef, _>([(row.clone(), HistoryGrain::DatasetKey).into_column_ref(), OpensAt.into_column_ref()])
        .from_subquery(instances_in_force(branch, of, attribute, window.timeproperty, &window.interval), row.clone())
        .order_by((row.clone(), HistoryGrain::DatasetKey), Order::Asc)
        .order_by(OpensAt, Order::Asc);
    standing_first(&mut last_placed, &row, axis);

    let mut of_the_dataset = WindowStatement::new();
    of_the_dataset
        .add_partition_by(Expr::col((row.clone(), HistoryGrain::DatasetKey)))
        .order_by((row.clone(), OpensAt), Order::Asc);
    let mut standing = Query::select();
    standing
        .column((row.clone(), HistoryGrain::DatasetKey))
        .column((row.clone(), OpensAt))
        .column((row.clone(), PlacedAt))
        .expr_as(carries_a_value(row.clone()), HasValue)
        .expr_window_as(lead(Expr::col((row.clone(), OpensAt))), of_the_dataset, ClosesAt)
        .column((Key, KeyText))
        .column((Key, KeyForm))
        .from_subquery(last_placed, row.clone())
        .join_lateral(JoinType::LeftJoin, key_of(row, target, reading.term_names), Key, SimpleExpr::from(true));
    standing
}

/// The key of the instance under `row`, no row for a deletion and for an instance
/// holding nothing at the path `target` reads.
fn key_of(row: DynIden, target: Option<PathTarget>, term_names: &TermNames) -> SelectStatement {
    let mut of_a_value = Query::select();
    of_a_value.and_where(carries_a_value(row.clone()));
    let (mut key, holder) = match target {
        Some(target) => {
            let mut read = Query::select();
            read.from_subquery(target.read_from(of_a_value), KeyInstance);
            (read, KeyInstance.into_iden())
        }
        None => (of_a_value, row),
    };
    let ValueKeyColumns { text, form } = ValueKeyColumns::of(holder, term_names);
    key.expr_as(text, KeyText).expr_as(form, KeyForm);
    key
}

/// The row of [`Deletions`].
fn deletions() -> SelectStatement {
    let mut instants = Query::select();
    instants
        .column((Standing, OpensAt))
        .from(Standing)
        .add_group_by([Expr::col((Standing, OpensAt))])
        .and_having(bool_or(Expr::col((Standing, HasValue))).not());
    let instant = || Expr::col((Deletions, OpensAt));
    let mut deletions = Query::select();
    deletions
        .expr_as(array_agg_ordered(instant(), instant()), OpensAt)
        .from_subquery(instants, Deletions);
    deletions
}

/// What stands at each instant the value in effect may change at: every instance
/// at the instant it stands from, and a value at every deletion it outlasts too.
fn at_each_change() -> SelectStatement {
    let deleted_at = || {
        let mut instants = Query::select();
        instants.column(OpensAt).from(Deletions);
        scalar_subquery(instants)
    };
    let standing = |opens_at: ColumnRef| {
        let mut standing = Query::select();
        standing
            .column(opens_at)
            .column((Standing, PlacedAt))
            .column((Standing, HasValue))
            .column((Standing, HistoryGrain::DatasetKey))
            .column((Standing, KeyText))
            .column((Standing, KeyForm))
            .from(Standing);
        standing
    };
    let closes_at = || or_end_of_time(Expr::col((Standing, ClosesAt)));
    let after_it_opens = width_bucket(Expr::col((Standing, OpensAt)), deleted_at()).add(int_literal(1));
    let until_it_closes = width_bucket(closes_at(), deleted_at());
    let mut outlasted = Query::select();
    outlasted
        .expr_as(array_subscript(deleted_at(), Expr::col(Position)), OpensAt)
        .from_function(generate_series(after_it_opens, until_it_closes), Position);
    let mut values = standing((Outlasted, OpensAt).into_column_ref());
    values
        .join_lateral(JoinType::Join, outlasted, Outlasted, SimpleExpr::from(true))
        .and_where(Expr::col((Standing, HasValue)))
        .and_where(Expr::col((Outlasted, OpensAt)).lt(closes_at()));
    standing((Standing, OpensAt).into_column_ref()).union(UnionType::All, values).to_owned()
}
