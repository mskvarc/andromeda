//! The Scope in force at each aggregated instant, for the `aggrGroupBy` key
//! `scope`.
//!
//! Clause 4.18 has a Scope valid "from the time it has been set until the time
//! it has been explicitly removed", so each event of an Entity's Scope history
//! opens a span the next one closes. The spans are read once for the statement
//! of an Entity, and an instance falls under the one its instant lies in.
//!
//! An event stands at its instant on the axis of the query, and one without an
//! instant there opens no span, as a `scopeQ` reads it. Events at one instant are
//! one: clause 4.18 gives an Entity at most one `scope` and has the values of
//! several representations merged. The merged value names a group where it is one
//! Scope. It names none where it is a removal alone, and several Scopes are no
//! one text.
//!
//! A Scope is the place its levels name, whichever of the two spellings of
//! clause 4.18 it was written in, so `Madrid` and `/Madrid` are one group. The
//! group has the spelling the Scope was written in, and the one with the leading
//! `/` where it was written in both.

use crate::{alias::Ah, group_key_form::GroupKeyForm, group_key_term::ValueKeyColumns};
use andromeda_ngsi_ld_query::temporal::window::TemporalWindow;
use andromeda_postgresql_query::{
    history_source::{HistoryBranch, HistoryOf, scope_rows::scope_rows},
    scope_validity::{ScopeEvent, scope_history_axis},
};
use andromeda_postgresql_schema::temporal::{AttributeHistory, ScopeHistory};
use andromeda_postgresql_seaquery::{
    aggregate::{count_distinct, lead},
    literal::int_literal,
};
use sea_query::{
    Alias,
    CaseStatement,
    CommonTableExpression,
    Condition,
    Expr,
    ExprTrait,
    Func,
    Iden,
    JoinType,
    Order,
    Query,
    SelectStatement,
    WindowStatement,
};

/// The CTE of the spans, one row for each instant the Scope changes at.
#[derive(Iden, Clone, Copy)]
#[iden = "scope_in_force"]
struct ScopeInForce;

/// Alias `placed_event`: an event at its place on the axis.
#[derive(Iden, Clone, Copy)]
#[iden = "placed_event"]
struct PlacedEvent;

/// Column `set_at`: the instant a span opens at.
#[derive(Iden, Clone, Copy)]
#[iden = "set_at"]
struct SetAt;

/// Column `superseded_at`: the instant the next span opens at, NULL for the
/// last one.
#[derive(Iden, Clone, Copy)]
#[iden = "superseded_at"]
struct SupersededAt;

/// Column `spelling`: the text a Scope is named by, NULL for a removal.
#[derive(Iden, Clone, Copy)]
#[iden = "spelling"]
struct Spelling;

/// Column `form`: the [`GroupKeyForm`] of a span.
#[derive(Iden, Clone, Copy)]
#[iden = "form"]
struct Form;

/// The spans of the Scope history of the Entity `of` names, those of the events
/// placed before `window` ends: a Scope set later is in force at none of its
/// instants.
pub(crate) fn scope_in_force(branch: &HistoryBranch, of: &HistoryOf, window: TemporalWindow) -> CommonTableExpression {
    let placed = || Expr::col((PlacedEvent, SetAt));
    let several = count_distinct(Expr::col((PlacedEvent, ScopeHistory::ScopePath))).gt(int_literal(1));
    let mut spans = Query::select();
    spans
        .expr(placed())
        .expr_window_as(lead(placed()), WindowStatement::new().order_by_expr(placed(), Order::Asc).take(), SupersededAt)
        .expr_as(Func::min(Expr::col((PlacedEvent, Spelling))), Spelling)
        .expr_as(
            CaseStatement::new()
                .case(several, GroupKeyForm::Structured.literal())
                .finally(GroupKeyForm::Text.literal()),
            Form,
        )
        .from_subquery(placed_events(branch, of, window), PlacedEvent)
        .add_group_by([placed()]);
    CommonTableExpression::new()
        .query(spans.take())
        .table_name(ScopeInForce)
        .materialized(true)
        .to_owned()
}

/// Every event placed before `window` ends, with its Scope and the spelling that
/// names it. The spelling with the leading `/` is the least of the two in the
/// collation of the column, which compares bytes: a level opens with a letter,
/// and every letter sorts after `/`.
fn placed_events(branch: &HistoryBranch, of: &HistoryOf, window: TemporalWindow) -> SelectStatement {
    let event = |column: ScopeHistory| Expr::col((ScopeEvent, column));
    let placed = event(scope_history_axis(window.timeproperty));
    let mut events = Query::select();
    events
        .expr_as(placed.clone(), SetAt)
        .expr(event(ScopeHistory::ScopePath))
        .expr_window_as(
            Func::min(event(ScopeHistory::VerbatimScopePath)),
            WindowStatement::partition_by((ScopeEvent, ScopeHistory::ScopePath)),
            Spelling,
        )
        .from(scope_rows(branch, of, ScopeEvent))
        .and_where(match window.interval.closing() {
            Some(closing) => placed.lt(*closing),
            None => placed.is_not_null(),
        });
    events
}

/// Join the span the instant of each aggregated row lies in under `alias`, and
/// answer the key it gives the row, SQL `NULL` where it lies in none.
pub(crate) fn join_scope_in_force(select: &mut SelectStatement, alias: Alias, axis: AttributeHistory) -> ValueKeyColumns {
    let instant = || Expr::col((Ah, axis));
    let span = |column| Expr::col((alias.clone(), column));
    let superseded = || Expr::col((alias.clone(), SupersededAt));
    select.join_as(
        JoinType::LeftJoin,
        ScopeInForce,
        alias.clone(),
        Condition::all()
            .add(instant().gte(span(SetAt)))
            .add(Condition::any().add(superseded().is_null()).add(instant().lt(superseded()))),
    );
    ValueKeyColumns {
        text: Expr::col((alias.clone(), Spelling)),
        form: Expr::col((alias, Form)),
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        alias::Ah,
        scope_in_force::{join_scope_in_force, scope_in_force},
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
        let key = join_scope_in_force(&mut select, Alias::new("gk0"), axis_column(timeproperty));
        select
            .expr(key.text)
            .expr(key.form)
            .with_cte(WithClause::new().cte(scope_in_force(&HistoryBranch::live_recorded(), &of, window)).to_owned())
            .take()
    }

    /// Clause 4.18: a span runs from the instant its Scope is set at up to the
    /// next event, and the last one has no end.
    #[test]
    fn an_instant_lies_in_the_span_of_the_latest_event_not_after_it() {
        assert_statement_snapshot!(
            "scope-in-force-an-instant-lies-in-the-span-of-the-latest-event-not-after-it",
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
}
