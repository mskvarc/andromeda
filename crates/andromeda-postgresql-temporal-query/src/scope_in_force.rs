//! The Scope in force at each aggregated instant, for the `aggrGroupBy` key
//! `scope`.
//!
//! Clause 4.18 has a Scope valid "from the time it has been set until the time
//! it has been explicitly removed", so each event of an Entity's Scope history
//! opens a span the next one closes ([`crate::key_spans`]).
//!
//! An event stands at its instant on the axis of the query, and a removal without
//! one there at the instant it was deleted, as the deletion of a value does. Any
//! other event without an instant there opens no span. A request that states a
//! whole history gives its events one `createdAt` and one `modifiedAt`, though the
//! Entity was in one Scope after the other. Of the events at one instant of the
//! axis the ones observed last are therefore the ones in force from there on.
//!
//! Events observed at one instant are one event: clause 4.18 gives an Entity at
//! most one `scope` and has the values of several representations merged. The
//! merged value names a group where it is one Scope. It names none where it is a
//! removal alone, and several Scopes are no one text.
//!
//! A Scope is the place its levels name, whichever of the two spellings of
//! clause 4.18 it was written in, so `Madrid` and `/Madrid` are one group. The
//! group has the spelling with the leading `/` whatever the history holds, so its
//! name does not depend on which part of the history a statement reads.

use crate::{
    group_key_form::GroupKeyForm,
    key_spans::{KeyForm, KeySpans, KeyText, OpensAt},
};
use andromeda_ngsi_ld_query::temporal::window::TemporalWindow;
use andromeda_postgresql_query::{
    history_source::{HistoryBranch, HistoryOf, scope_rows::scope_rows},
    scope_validity::{ScopeEvent, scope_history_axis},
};
use andromeda_postgresql_schema::temporal::ScopeHistory;
use andromeda_postgresql_seaquery::{
    aggregate::{count_distinct, rank},
    literal::{int_literal, text_literal},
    open_instant::or_start_of_time,
    operator::regex_substring,
    pg_operator::PgBinaryOperator,
    scalar_subquery::scalar_subquery,
};
use sea_query::{
    CaseStatement,
    CommonTableExpression,
    Condition,
    Expr,
    ExprTrait,
    Func,
    Iden,
    IntoIden,
    NullOrdering,
    Order,
    OverStatement,
    Query,
    SelectStatement,
    SimpleExpr,
    WindowStatement,
};

/// Alias `placed_event`: an event at its place on the axis.
#[derive(Iden, Clone, Copy)]
#[iden = "placed_event"]
struct PlacedEvent;

/// Alias `earlier_event`: an event placed by the time the window opens.
#[derive(Iden, Clone, Copy)]
#[iden = "earlier_event"]
struct EarlierEvent;

/// Column `recency`: the rank of an event among those at its instant of the
/// axis, 1 for the ones observed last.
#[derive(Iden, Clone, Copy)]
#[iden = "recency"]
struct Recency;

/// The spans of the Scope history of an Entity.
pub(crate) fn scope_spans() -> KeySpans {
    KeySpans::named("scope_in_force")
}

/// The CTE of [`scope_spans`]: those of the Scope history of the Entity `of`
/// names that hold at an instant of `window`.
pub(crate) fn scope_in_force(branch: &HistoryBranch, of: &HistoryOf, window: TemporalWindow) -> CommonTableExpression {
    let several = count_distinct(Expr::col((PlacedEvent, ScopeHistory::ScopePath))).gt(int_literal(1));
    let mut changes = Query::select();
    changes
        .column((PlacedEvent, OpensAt))
        .expr_as(Func::min(Expr::col((PlacedEvent, KeyText))), KeyText)
        .expr_as(
            CaseStatement::new()
                .case(several, GroupKeyForm::Structured.literal())
                .finally(GroupKeyForm::Text.literal()),
            KeyForm,
        )
        .from_subquery(placed_events(branch, of, window), PlacedEvent)
        .and_where(Expr::col((PlacedEvent, Recency)).eq(int_literal(1)))
        .add_group_by([Expr::col((PlacedEvent, OpensAt))]);
    scope_spans().opened_by(changes.take())
}

/// The events [`events_in_force`] admits, each with its Scope, the text that
/// names it and its recency.
fn placed_events(branch: &HistoryBranch, of: &HistoryOf, window: TemporalWindow) -> SelectStatement {
    let event = |column: ScopeHistory| Expr::col((ScopeEvent, column));
    let placed = || placed_on(ScopeEvent, scope_history_axis(window.timeproperty));
    let mut latest_first = WindowStatement::new();
    latest_first
        .add_partition_by(placed())
        .order_by_expr_with_nulls(placed_on(ScopeEvent, ScopeHistory::ObservedAt), Order::Desc, NullOrdering::Last);
    let mut events = Query::select();
    events
        .expr_as(placed(), OpensAt)
        .expr(event(ScopeHistory::ScopePath))
        .expr_as(from_the_root(event(ScopeHistory::VerbatimScopePath)), KeyText)
        .expr_window_as(rank(), latest_first, Recency)
        .from(scope_rows(branch, of, ScopeEvent))
        .cond_where(events_in_force(branch, of, window));
    events
}

/// Where the Scope event under `row` is placed on `axis`, SQL `NULL` where it has
/// no place there.
fn placed_on(row: impl IntoIden, axis: ScopeHistory) -> SimpleExpr {
    let row = row.into_iden();
    Func::coalesce([Expr::col((row.clone(), axis)), Expr::col((row, ScopeHistory::DeletedAt))]).into()
}

/// `scope` in the spelling with the leading `/`, whichever it was written in.
fn from_the_root(scope: SimpleExpr) -> SimpleExpr {
    text_literal("/").concat_text(regex_substring(scope, text_literal("^/?(.*)$")))
}

/// The Scope events of the Entity `of` names under [`ScopeEvent`] that are in
/// force at an instant of `window`: those placed inside it, and the latest one
/// placed by the time it opens. The rest of a long history says nothing of the
/// window.
#[must_use]
pub fn events_in_force(branch: &HistoryBranch, of: &HistoryOf, window: TemporalWindow) -> Condition {
    let axis = scope_history_axis(window.timeproperty);
    let placed = || placed_on(ScopeEvent, axis);
    let mut in_force = Condition::all();
    in_force = match window.interval.closing() {
        Some(closing) => in_force.add(placed().lt(*closing)),
        None => in_force.add(placed().is_not_null()),
    };
    match window.interval.opening() {
        Some(opening) => {
            let earlier = || placed_on(EarlierEvent, axis);
            let mut latest = Query::select();
            latest
                .expr(Func::max(earlier()))
                .from(scope_rows(branch, of, EarlierEvent))
                .and_where(earlier().lte(*opening));
            in_force.add(placed().gte(or_start_of_time(scalar_subquery(latest.take()))))
        }
        None => in_force,
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        alias::Ah,
        scope_in_force::{scope_in_force, scope_spans},
    };
    use andromeda_ngsi_ld_lexicon::time_prop::TimeProp;
    use andromeda_ngsi_ld_query::temporal::window::{TemporalWindow, TimeInterval};
    use andromeda_postgresql_query::history_source::{HistoryBranch, HistoryOf, axis::axis_column};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Expr, Query, SelectStatement, WithClause};

    /// Rows on the axis `timeproperty`, each beside the key the Scope of one
    /// Entity gives it over `interval`.
    fn keyed(timeproperty: TimeProp, interval: TimeInterval) -> SelectStatement {
        let window = TemporalWindow::builder().timeproperty(timeproperty).interval(interval).build();
        let of = HistoryOf::Entity(Expr::val("urn:ngsi-ld:Van:1"));
        let mut select = Query::select();
        select.from_as(Alias::new("rows"), Ah);
        let group = scope_spans().join(&mut select, &Alias::new("gk0"), Expr::col((Ah, axis_column(timeproperty))));
        select
            .expr(group.text)
            .expr(group.form)
            .with_cte(WithClause::new().cte(scope_in_force(&HistoryBranch::live_recorded(), &of, window)).to_owned())
            .take()
    }

    /// Clause 4.18: a span runs from the instant its Scope is set at up to the
    /// next event, and the last one has no end.
    #[test]
    fn every_event_opens_a_span_in_a_window_without_bounds() {
        assert_statement_snapshot!(
            "scope-in-force-every-event-opens-a-span-in-a-window-without-bounds",
            keyed(TimeProp::Observed, TimeInterval::Unbounded)
        );
    }

    /// An event at the end of the window or later is in force at no instant of it.
    #[test]
    fn an_event_past_the_window_opens_no_span() {
        let closing = "2026-11-06T12:00:00Z".parse().expect("a valid instant");
        assert_statement_snapshot!(
            "scope-in-force-an-event-past-the-window-opens-no-span",
            keyed(TimeProp::Modified, TimeInterval::Before(closing))
        );
    }

    /// The Scope in force when the window opens was set by the latest event placed
    /// by then, and an earlier one is in force at no instant of it.
    #[test]
    fn of_the_events_before_the_window_the_latest_alone_opens_a_span() {
        let [from, to] = ["2026-11-06T08:00:00Z", "2026-11-06T12:00:00Z"].map(|instant| instant.parse().expect("a valid instant"));
        assert_statement_snapshot!(
            "scope-in-force-of-the-events-before-the-window-the-latest-alone-opens-a-span",
            keyed(TimeProp::Observed, TimeInterval::Between { from, to })
        );
    }
}
