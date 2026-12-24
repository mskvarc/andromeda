//! The clause 4.18 validity interval of one stored scope event.
//!
//! Clause 4.18: "For the Temporal Evolution a given Scope is considered valid
//! from the time it has been set until the time it has been explicitly removed
//! by an update or delete operation (for an example see annex C, clause
//! C.5.16)." A `scope_history` row is therefore not a point on the time axis
//! but the left end of an interval that runs until the entity's next scope
//! event, and every temporal reading of scope history, the `scopeQ` of clause
//! 4.19 and the reified scope of clause 4.5.6 alike, asks about that interval
//! rather than about the instant.
//!
//! The right end is never stored. Clause 4.18 gives an Entity at most one
//! instance of the scope Property, so every write replaces the whole value and
//! any later event closes the one before it; the interval is reconstructed from
//! that rather than from a column, which is also why a removal need not name
//! the scope it ended, and why `chk_scope_history_value_presence` can forbid
//! it from naming one.
//!
//! One write may state several events, which then share their `createdAt` and
//! their `modifiedAt`, though the Entity was in one Scope after the other. On
//! these two axes the event observed last closes the others at the instant they
//! share: they are valid at no instant of the axis, so a `scopeQ` does not match
//! them. A listing holds them as it holds every instance of its window (clause
//! 4.5.7), and carries in the one in force when the window opens alone.

use crate::{
    history_source::{HistoryBranch, HistoryOf, scope_rows::scope_rows},
    window_reach::WindowReach,
};
use andromeda_ngsi_ld_lexicon::time_prop::TimeProp;
use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
use andromeda_postgresql_schema::temporal::ScopeHistory;
use andromeda_postgresql_seaquery::{open_instant::or_start_of_time, scalar_subquery::scalar_subquery};
use chrono::{DateTime, Utc};
use sea_query::{Condition, Expr, ExprTrait, Func, Iden, IntoIden, Query, SelectStatement, SimpleExpr};

/// The `scope_history` alias one scope event is read under.
///
/// Both readings correlate a nested supersession probe to the row they stand
/// on, so the outer alias is part of the shared vocabulary rather than each
/// statement's own choice.
#[derive(Iden, Clone, Copy)]
#[iden = "sh"]
pub struct ScopeEvent;

/// The `scope_history` alias the supersession probe reads under, which names
/// the events that could have ended the one [`ScopeEvent`] stands on.
#[derive(Iden, Clone, Copy)]
#[iden = "sh_next"]
struct SupersedingScopeEvent;

/// The `scope_history` column a `timeproperty` positions a scope event on.
///
/// Clause 5.2.21 admits the four Temporal Properties and clause 4.5.6 gives the
/// reified scope every one of them, so each axis answers from its own column.
/// `deletedAt` is carried by removals alone, which makes it the degenerate
/// axis: a removal names no scope path, so no scope pattern can be matched on
/// it and no scope is reported as valid over it.
#[must_use]
pub const fn scope_history_axis(timeproperty: TimeProp) -> ScopeHistory {
    match timeproperty {
        TimeProp::Observed => ScopeHistory::ObservedAt,
        TimeProp::Created => ScopeHistory::CreatedAt,
        TimeProp::Modified => ScopeHistory::ModifiedAt,
        TimeProp::Deleted => ScopeHistory::DeletedAt,
    }
}

/// Whether the scope event is positioned on `axis` at all.
///
/// An event carrying no instant on the requested axis has no place in the
/// reconstruction: it neither opens an interval nor closes one, rather than
/// sorting as though it were the earliest event the entity has.
#[must_use]
pub fn positioned_on_axis(axis: ScopeHistory) -> SimpleExpr {
    Expr::col((ScopeEvent, axis)).is_not_null()
}

/// When the Scope event under `row` was observed, a removal carrying no
/// `observedAt` when it was deleted, and SQL `NULL` for an event with neither:
/// what tells apart the events at one instant of another axis, the last of which is
/// the one in force from there on. An event with neither comes before every other.
#[must_use]
pub fn observed_instant(row: impl IntoIden) -> SimpleExpr {
    let row = row.into_iden();
    Func::coalesce([Expr::col((row.clone(), ScopeHistory::ObservedAt)), Expr::col((row, ScopeHistory::DeletedAt))]).into()
}

/// Whether the scope event is among the ones the representation of `interval`
/// holds: those inside it, and the ones in force when it opens (annex C, clause
/// C.5.16).
///
/// `branch` is the branch whose scope history is read, so a temporal query over a
/// Snapshot branch reads that branch's own events, and one over the live branch
/// its queued Scope entries too. `of` names the one Entity the event under
/// [`ScopeEvent`] is of.
#[must_use]
pub fn listed_in_window(timeproperty: TimeProp, interval: TimeInterval, branch: &HistoryBranch, of: &HistoryOf) -> Condition {
    let axis = scope_history_axis(timeproperty);
    let listed = before_the_end(axis, interval);
    let Some(from) = interval.opening() else {
        return listed;
    };
    // `of` names the Entity, so the latest event is found once and not for each one.
    let mut latest = Query::select();
    latest
        .expr(Func::max(Expr::col((SupersedingScopeEvent, axis))))
        .from(scope_rows(branch, of, SupersedingScopeEvent))
        .and_where(Expr::col((SupersedingScopeEvent, axis)).lte(*from));
    let in_force_since = Func::coalesce([scalar_subquery(latest), Expr::val(*from)]);
    let listed = listed.add(Expr::col((ScopeEvent, axis)).gte(in_force_since));
    // An event inside the window is one of its instances, superseded there or not.
    let before_the_opening = Expr::col((ScopeEvent, axis)).lt(*from);
    match superseded_at_its_instant(timeproperty, branch, of) {
        Some(mut superseded) => listed.add(Expr::exists(superseded.and_where(before_the_opening).take()).not()),
        None => listed,
    }
}

/// Whether the Entity was in the Scope of the event at some instant of
/// `interval`.
///
/// The event at `T` is valid over `[T, next)`, so it overlaps a window
/// `[from, to)` exactly when `T < to` and nothing superseded it at or before
/// `from` or at `T` itself. An open end of the window drops the predicate that
/// would have bounded it: a window with no closing instant admits an event of any
/// age, and a window with no opening instant cannot have been preceded by
/// anything.
///
/// Read with [`WindowReach::Inside`], only the events at or after `from`
/// count: the Scope in force when the window opens is the latest event before
/// it across every part of a split entity (clause 5.7.4.4), which this part
/// does not decide alone.
///
/// `branch` is read as by [`listed_in_window`]. `of` is whose history the event
/// under [`ScopeEvent`] was read from, so the supersession probe names the same
/// Evolution by what that source projects.
#[must_use]
pub fn valid_in_window(timeproperty: TimeProp, interval: TimeInterval, reach: WindowReach, branch: &HistoryBranch, of: &HistoryOf) -> Condition {
    let axis = scope_history_axis(timeproperty);
    let mut valid = before_the_end(axis, interval);
    if let Some(from) = interval.opening() {
        valid = valid.add(match reach {
            WindowReach::Inside => Expr::col((ScopeEvent, axis)).gte(*from),
            WindowReach::InsideAndInEffect => superseded_by_the_opening(axis, *from, branch, of).not(),
        });
    }
    match superseded_at_its_instant(timeproperty, branch, of) {
        Some(superseded) => valid.add(Expr::exists(superseded).not()),
        None => valid,
    }
}

/// Whether the scope event lies before `interval` closes on `axis`.
fn before_the_end(axis: ScopeHistory, interval: TimeInterval) -> Condition {
    match interval.closing() {
        Some(to) => Condition::all().add(Expr::col((ScopeEvent, axis)).lt(*to)),
        None => Condition::all(),
    }
}

/// Whether an event of the same entity, later on `axis`, falls at or before
/// `opening`.
///
/// Clause 4.18 gives an Entity at most one instance of the scope Property, so
/// any later event replaces the whole value and ends the interval the outer
/// event opened, whatever paths it names, and whether it names any at all. The
/// comparison against the outer event is strict, which is what stops the
/// several rows one multi-path write lands at a single instant from ending each
/// other's interval and collapsing it to zero length.
fn superseded_by_the_opening(axis: ScopeHistory, opening: DateTime<Utc>, branch: &HistoryBranch, of: &HistoryOf) -> SimpleExpr {
    let mut probe = other_events(branch, of);
    probe
        .and_where(Expr::col((SupersedingScopeEvent, axis)).gt(Expr::col((ScopeEvent, axis))))
        .and_where(Expr::col((SupersedingScopeEvent, axis)).lte(opening));
    Expr::exists(probe)
}

/// The events of the same entity at the instant of the scope event on
/// `timeproperty` that were observed after it; `None` where events of one instant
/// have nothing to tell them apart, on `observedAt` itself and on `deletedAt`,
/// which removals alone have.
///
/// The instants are compared for equality, which PostgreSQL hashes, so the events
/// of a long history are not compared with one another.
fn superseded_at_its_instant(timeproperty: TimeProp, branch: &HistoryBranch, of: &HistoryOf) -> Option<SelectStatement> {
    match timeproperty {
        TimeProp::Observed | TimeProp::Deleted => None,
        TimeProp::Created | TimeProp::Modified => {
            let axis = scope_history_axis(timeproperty);
            let mut probe = other_events(branch, of);
            probe
                .and_where(Expr::col((SupersedingScopeEvent, axis)).eq(Expr::col((ScopeEvent, axis))))
                .and_where(observed_instant(SupersedingScopeEvent).gt(or_start_of_time(observed_instant(ScopeEvent))));
            Some(probe)
        }
    }
}

/// The probe of the events of the entity the scope event is of, under
/// [`SupersedingScopeEvent`].
fn other_events(branch: &HistoryBranch, of: &HistoryOf) -> SelectStatement {
    let mut probe = Query::select();
    probe
        .expr(Expr::val(1))
        .from(scope_rows(branch, &of.same_evolution_as(ScopeEvent), SupersedingScopeEvent));
    probe
}

#[cfg(test)]
mod tests {
    use crate::{
        history_source::{EvolutionColumns, HistoryBranch, HistoryOf},
        scope_validity::{ScopeEvent, listed_in_window, positioned_on_axis, scope_history_axis, valid_in_window},
        window_reach::WindowReach,
    };
    use andromeda_ngsi_ld_lexicon::{time::date_time::NgsiLdDateTime, time_prop::TimeProp};
    use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
    use andromeda_postgresql_schema::temporal::ScopeHistory;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use chrono::{DateTime, Utc};
    use sea_query::{Alias, Condition, Expr, Iden, Query, SelectStatement};

    fn instant(raw: &str) -> DateTime<Utc> {
        raw.parse::<NgsiLdDateTime>().expect("valid instant").get()
    }

    fn render(condition: Condition) -> SelectStatement {
        Query::select()
            .expr(Expr::val(1))
            .from_as(ScopeHistory::Table, ScopeEvent)
            .cond_where(condition)
            .to_owned()
    }

    #[test]
    fn each_time_property_positions_a_scope_event_on_its_own_column() {
        let expected = [
            (TimeProp::Observed, "observed_at"),
            (TimeProp::Created, "created_at"),
            (TimeProp::Modified, "modified_at"),
            (TimeProp::Deleted, "deleted_at"),
        ];
        for (timeproperty, column) in expected {
            pretty_assertions::assert_eq!(Iden::to_string(&scope_history_axis(timeproperty)), column);
        }
    }

    /// Clause 4.18: a scope set before the window and never removed is valid
    /// throughout it, so a `between` window never tests the event instant for
    /// membership of the window. Annex C clause C.5.16's Vehicle B9211 is
    /// exactly that entity.
    #[test]
    fn a_between_window_admits_an_event_that_started_before_it() {
        let statement = render(valid_in_window(
            TimeProp::Observed,
            TimeInterval::Between {
                from: instant("2018-08-01T12:00:00Z"),
                to: instant("2018-08-01T13:00:00Z"),
            },
            WindowReach::InsideAndInEffect,
            &HistoryBranch::live(),
            &HistoryOf::EveryEntity,
        ));
        assert_statement_snapshot!("scope-validity-a-between-window-admits-an-event-that-started-before-it", statement);
    }

    #[test]
    fn an_unbounded_window_constrains_nothing() {
        let statement = render(valid_in_window(
            TimeProp::Observed,
            TimeInterval::Unbounded,
            WindowReach::InsideAndInEffect,
            &HistoryBranch::live(),
            &HistoryOf::EveryEntity,
        ));
        assert_statement_snapshot!("scope-validity-an-unbounded-window-constrains-nothing", statement);
    }

    #[test]
    fn a_before_window_bounds_only_the_start_of_the_interval() {
        let statement = render(valid_in_window(
            TimeProp::Observed,
            TimeInterval::Before(instant("2018-08-01T13:00:00Z")),
            WindowReach::InsideAndInEffect,
            &HistoryBranch::live(),
            &HistoryOf::EveryEntity,
        ));
        assert_statement_snapshot!("scope-validity-a-before-window-bounds-only-the-start-of-the-interval", statement);
    }

    #[test]
    fn an_after_window_bounds_only_the_end_of_the_interval() {
        let statement = render(valid_in_window(
            TimeProp::Observed,
            TimeInterval::After(instant("2018-08-01T12:00:00Z")),
            WindowReach::InsideAndInEffect,
            &HistoryBranch::live(),
            &HistoryOf::EveryEntity,
        ));
        assert_statement_snapshot!("scope-validity-an-after-window-bounds-only-the-end-of-the-interval", statement);
    }

    /// Clause 5.7.4.4: read inside only, an event counts when it lies at or
    /// after the window's opening, and no supersession is probed.
    #[test]
    fn an_inside_reach_admits_only_events_inside_the_window() {
        let statement = render(valid_in_window(
            TimeProp::Observed,
            TimeInterval::Between {
                from: instant("2018-08-01T12:00:00Z"),
                to: instant("2018-08-01T13:00:00Z"),
            },
            WindowReach::Inside,
            &HistoryBranch::live(),
            &HistoryOf::EveryEntity,
        ));
        assert_statement_snapshot!("scope-validity-an-inside-reach-admits-only-events-inside-the-window", statement);
    }

    /// The supersession probe compares strictly later events and stays inside
    /// the entity the outer event belongs to.
    #[test]
    fn supersession_is_strict_and_confined_to_one_entity() {
        let statement = render(valid_in_window(
            TimeProp::Observed,
            TimeInterval::After(instant("2018-08-01T12:00:00Z")),
            WindowReach::InsideAndInEffect,
            &HistoryBranch::live(),
            &HistoryOf::EveryEntity,
        ));
        assert_statement_snapshot!("scope-validity-supersession-is-strict-and-confined-to-one-entity", statement);
    }

    /// An event read for an Evolution by key carries the key and no
    /// identifier, so over recorded rows alone the supersession probe names
    /// the same Evolution by the key, and over a queue by the identifier.
    #[test]
    fn supersession_names_the_evolution_by_what_the_event_source_projects() {
        let of = HistoryOf::Evolution(EvolutionColumns {
            id: Expr::col((Alias::new("e"), Alias::new("id"))),
            key: Expr::col((Alias::new("e"), Alias::new("entity_key"))),
        });
        let after = TimeInterval::After(instant("2018-08-01T12:00:00Z"));
        let recorded = render(valid_in_window(
            TimeProp::Observed,
            after,
            WindowReach::InsideAndInEffect,
            &HistoryBranch::live_recorded(),
            &of,
        ));
        assert_statement_snapshot!("scope-validity-supersession-names-the-evolution-by-what-the-event-source-projects-1", recorded);
        let queued = render(valid_in_window(
            TimeProp::Observed,
            after,
            WindowReach::InsideAndInEffect,
            &HistoryBranch::live(),
            &of,
        ));
        assert_statement_snapshot!("scope-validity-supersession-names-the-evolution-by-what-the-event-source-projects-2", queued);
    }

    /// The events of one write share their `createdAt`. The one observed last is
    /// the one valid from there on, wherever the window opens.
    #[test]
    fn an_event_superseded_at_its_own_instant_is_valid_at_none() {
        let from = instant("2018-08-01T12:00:00Z");
        let to = instant("2018-08-01T13:00:00Z");
        for (index, (interval, reach)) in [
            (TimeInterval::Unbounded, WindowReach::InsideAndInEffect),
            (TimeInterval::Between { from, to }, WindowReach::InsideAndInEffect),
            (TimeInterval::Between { from, to }, WindowReach::Inside),
        ]
        .into_iter()
        .enumerate()
        {
            let statement = render(valid_in_window(
                TimeProp::Created,
                interval,
                reach,
                &HistoryBranch::live_recorded(),
                &HistoryOf::EveryEntity,
            ));
            assert_statement_snapshot!(
                format!("scope-validity-an-event-superseded-at-its-own-instant-is-valid-at-none-{}", index + 1),
                statement
            );
        }
    }

    /// A listing holds every event of its window, and before it the one that is in
    /// force as it opens.
    #[test]
    fn a_listing_holds_every_event_inside_and_the_one_in_force_as_it_opens() {
        for (index, timeproperty) in [TimeProp::Observed, TimeProp::Modified].into_iter().enumerate() {
            let statement = render(listed_in_window(
                timeproperty,
                TimeInterval::After(instant("2018-08-01T12:00:00Z")),
                &HistoryBranch::live_recorded(),
                &HistoryOf::Entity(Expr::val("urn:ngsi-ld:Vehicle:1")),
            ));
            assert_statement_snapshot!(
                format!(
                    "scope-validity-a-listing-holds-every-event-inside-and-the-one-in-force-as-it-opens-{}",
                    index + 1
                ),
                statement
            );
        }
    }

    #[test]
    fn an_event_carrying_no_instant_on_the_axis_is_excluded() {
        let statement = render(Condition::all().add(positioned_on_axis(ScopeHistory::ObservedAt)));
        assert_statement_snapshot!("scope-validity-an-event-carrying-no-instant-on-the-axis-is-excluded", statement);
    }
}
