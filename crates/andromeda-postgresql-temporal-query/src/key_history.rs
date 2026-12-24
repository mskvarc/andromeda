//! The instances of the attributes a grouping keys on that say what is in effect
//! in a window (temporal aggregation grouping extension).
//!
//! Of each stream those are the ones placed inside the window, and the latest one
//! placed before it opens. The rest of a long history says nothing of the window.
//! An instance is placed at its instant on the axis of the query, and a deletion
//! carrying none there at the instant it was deleted
//! ([`crate::in_effect_order`]).
//!
//! The two kinds of instances are read apart, each bounded on the column that
//! places it, which a stream-led index is keyed on. The expression that places
//! either is in no index, and a bound on it would read every instance the stream
//! ever had.

use crate::{
    aggregated_page::every_column,
    alias::Ah,
    stream_parts::{St, admitted, over_parts},
    stream_probes::{Found, Instant},
};
use andromeda_ngsi_ld_lexicon::time_prop::TimeProp;
use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
use andromeda_postgresql_query::history_source::{
    HistoryBranch,
    HistoryOf,
    attribute_rows::stream_rows,
    axis::{axis_order, axis_present},
};
use andromeda_postgresql_seaquery::pg_array::is_any_of;
use andromeda_postgresql_stored_form::history_grain::HistoryGrain;
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use chrono::{DateTime, Utc};
use sea_query::{Condition, Expr, ExprTrait, Func, Iden, JoinType, Order, Query, SelectStatement, SimpleExpr, UnionType};

/// Alias `standing`: where the instance standing as the window opens is placed.
#[derive(Iden, Clone, Copy)]
#[iden = "standing"]
struct Standing;

/// The instances in effect or superseded at an instant of `interval` on
/// `timeproperty`, of the streams of `attributes` the history `of` names holds in
/// `branch`, each row with its grain. Several of one stream may be placed at one
/// instant, and every one of them is read.
///
/// An interval that closes as it opens has the instances standing right before it.
#[must_use]
pub fn instances_in_force(
    branch: &HistoryBranch,
    of: &HistoryOf,
    attributes: impl IntoIterator<Item = AttributeNameKey>,
    timeproperty: TimeProp,
    interval: &TimeInterval,
) -> SelectStatement {
    let mut in_force = Query::select();
    every_column(&mut in_force);
    in_force.from(stream_rows(branch, of, St));
    if let Some(opening) = interval.opening() {
        in_force.join_lateral(
            JoinType::Join,
            standing_before(branch, timeproperty, *opening),
            Standing,
            SimpleExpr::from(true),
        );
    }
    let rows = of_either_placement(timeproperty, |placed_by, placed| {
        over_parts(branch, |part| {
            let mut rows = admitted(part, placed);
            every_column(&mut rows);
            if let Some(opening) = interval.opening() {
                let since = Func::coalesce([Expr::col((Standing, Instant)), Expr::val(*opening)]);
                rows.and_where(axis_order(Ah, placed_by).gte(since));
            }
            if let Some(closing) = interval.closing() {
                rows.and_where(axis_order(Ah, placed_by).lt(*closing));
            }
            rows
        })
    });
    in_force.join_lateral(JoinType::Join, rows, Ah, SimpleExpr::from(true)).and_where(is_any_of(
        Expr::col((St, HistoryGrain::AttributeNameKey)),
        attributes.into_iter().map(AttributeNameKey::get),
    ));
    in_force
}

/// The instant of the latest instance of the stream under [`St`] placed before
/// `opening`, SQL `NULL` when none is: one descent of an index for each placement.
fn standing_before(branch: &HistoryBranch, timeproperty: TimeProp, opening: DateTime<Utc>) -> SelectStatement {
    let latest = of_either_placement(timeproperty, |placed_by, placed| {
        over_parts(branch, |part| {
            let mut latest = admitted(part, placed);
            latest
                .expr_as(axis_order(Ah, placed_by), Instant)
                .and_where(axis_order(Ah, placed_by).lt(opening))
                .order_by_expr(axis_order(Ah, placed_by), Order::Desc)
                .limit(1);
            latest
        })
    });
    let mut standing = Query::select();
    standing.expr_as(Func::max(Expr::col((Found, Instant))), Instant).from_subquery(latest, Found);
    standing
}

/// `read` of the instances placed by `timeproperty`, and of the deletions without
/// an instant on it, which are placed by the one they were deleted at, the two
/// reads joined. `read` is given the Temporal Property that places them and which
/// of the instances under [`Ah`] they are.
fn of_either_placement(timeproperty: TimeProp, read: impl Fn(TimeProp, &Condition) -> SelectStatement) -> SelectStatement {
    let deletions = axis_present(Ah, TimeProp::Deleted).add(axis_order(Ah, timeproperty).is_null());
    let mut joined = read(timeproperty, &axis_present(Ah, timeproperty));
    joined.union(UnionType::All, read(TimeProp::Deleted, &deletions));
    joined
}

#[cfg(test)]
mod tests {
    use crate::key_history::instances_in_force;
    use andromeda_ngsi_ld_lexicon::{time::date_time::NgsiLdDateTime, time_prop::TimeProp};
    use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
    use andromeda_postgresql_query::history_source::{HistoryBranch, HistoryOf};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
    use sea_query::{Expr, SelectStatement};

    fn in_force(keys: &[i32], timeproperty: TimeProp, interval: &TimeInterval) -> SelectStatement {
        let of = HistoryOf::Entity(Expr::val("urn:ngsi-ld:Van:1"));
        let keys = keys.iter().copied().map(AttributeNameKey::from);
        instances_in_force(&HistoryBranch::live_recorded(), &of, keys, timeproperty, interval)
    }

    /// Nothing is in effect before a history without a start, so no stream is
    /// asked what stood before it.
    #[test]
    fn every_instance_of_the_keys_is_read_in_a_window_without_bounds() {
        let statement = in_force(&[7, 8], TimeProp::Observed, &TimeInterval::Unbounded);
        assert_statement_snapshot!("key-history-every-instance-of-the-keys-is-read-in-a-window-without-bounds", statement);
    }

    /// Each read is bounded on one column, so an index of the stream serves it,
    /// and the one instance before the window is found by the first key of two of
    /// them.
    #[test]
    fn of_the_instances_before_the_window_the_latest_alone_is_read() {
        let at = |raw: &str| raw.parse::<NgsiLdDateTime>().expect("a valid instant").get();
        let interval = TimeInterval::Between {
            from: at("2026-11-06T08:00:00Z"),
            to: at("2026-11-06T09:00:00Z"),
        };
        let statement = in_force(&[7], TimeProp::Created, &interval);
        assert_statement_snapshot!("key-history-of-the-instances-before-the-window-the-latest-alone-is-read", statement);
    }
}
