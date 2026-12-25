//! How PostgreSQL plans a statement the store executes, and the settings that
//! make it plan one with the values bound to it, or once without them.
//!
//! A prepared statement may run on a generic plan, made once without its
//! parameter values. Under the default `plan_cache_mode = auto` PostgreSQL
//! switches to it after five executions when its estimated cost is not above
//! the custom plans' average, and `force_generic_plan` uses it always. The
//! setting applies to an unnamed statement as much as to a named one, so
//! sending a statement unnamed does not escape it; setting
//! `force_custom_plan` for the statement's session or transaction does.
//!
//! A statement of branches gated by one-time filters runs one branch, but a
//! `Gather` planned under a branch whose gate fails still launches its
//! workers: they start with the executor and only then read the gate. Such a
//! statement runs without parallel workers, and so does a merge of streams
//! each read up to a bound, whose `Gather` under a stream starts its workers
//! for rows the merge never takes.
//!
//! The settings are in force either for a session opened with them or for a
//! transaction of the statement's own, whose opening the driver sends and
//! waits on before the statement.

use crate::{
    setting::Setting,
    transaction::{Isolation, TransactionStart},
};

/// How PostgreSQL may plan a statement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatementPlanning {
    /// Any plan the plan cache chooses serves it, generic or custom.
    Cached,
    /// Planned with its bound values on every execution: its best access
    /// path depends on them, and a generic plan, which cannot estimate them,
    /// takes another.
    BoundValues,
    /// Planned with its bound values, and run without parallel workers: a
    /// `UNION ALL` of branches each gated by a one-time filter, or a merge of
    /// bounded streams whose best access path depends on the values.
    GatedBranches,
    /// Planned once per connection without its values, and run without
    /// parallel workers: a statement each of whose reads takes one access path
    /// whatever values are bound, so a plan made with them would cost its
    /// planning on every execution and buy nothing, and which a worker would
    /// only slow. That is a `UNION ALL` of gated branches, a walk of the
    /// identifiers an in-memory index named, a lookup of the few rows an
    /// index finds, or a statement of a write reaching its rows by key or
    /// through `UNNEST` of bound arrays. A custom plan costs `UNNEST` from the
    /// array it is given, one element mostly, and a generic plan as ten
    /// elements, so under `auto` the generic plan never looks as cheap as the
    /// custom plans before it and the write is planned again on every
    /// execution.
    GenericSerial,
    /// Any plan the plan cache chooses serves it, run without parallel
    /// workers: a merge of streams each read in order up to a bound. The
    /// planner prices a stream for every row of its bound and gives it a
    /// `Gather`, whose workers start before the merge takes the few rows it
    /// reads from that stream: among the members of two GTFS types a page
    /// of 100 past 1 000 is answered in 17.7 ms that way and in 4.5 ms
    /// serially.
    BoundedStreams,
}

/// One setting a statement's planning puts in force, at the value it takes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlanningSetting {
    /// The setting.
    pub setting: Setting,
    /// Its value, as `SET` and a connection's startup options take it.
    pub value: &'static str,
}

/// Every statement planned with its bound values.
const CUSTOM_PLANS: PlanningSetting = PlanningSetting {
    setting: Setting::PlanCacheMode,
    value: "force_custom_plan",
};

/// Every statement planned once without its values.
const GENERIC_PLANS: PlanningSetting = PlanningSetting {
    setting: Setting::PlanCacheMode,
    value: "force_generic_plan",
};

/// No parallel workers under any `Gather`.
const SERIAL: PlanningSetting = PlanningSetting {
    setting: Setting::MaxParallelWorkersPerGather,
    value: "0",
};

impl StatementPlanning {
    /// The settings a statement planned this way runs under, whatever the
    /// server, database or role sets; none when it runs on the pool as it
    /// comes.
    #[must_use]
    pub const fn settings(self) -> &'static [PlanningSetting] {
        match self {
            StatementPlanning::Cached => &[],
            StatementPlanning::BoundedStreams => &[SERIAL],
            StatementPlanning::BoundValues => &[CUSTOM_PLANS],
            StatementPlanning::GatedBranches => &[CUSTOM_PLANS, SERIAL],
            StatementPlanning::GenericSerial => &[GENERIC_PLANS, SERIAL],
        }
    }

    /// The transaction that puts [`settings`](StatementPlanning::settings) in
    /// force for a statement run on a session opened without them; `None` when
    /// it needs none.
    #[must_use]
    pub fn transaction(self) -> Option<TransactionStart> {
        match self.settings() {
            [] => None,
            [_, ..] => Some(self.transaction_at(Isolation::ReadCommitted)),
        }
    }

    /// The transaction at `isolation` that puts
    /// [`settings`](StatementPlanning::settings) in force for every statement
    /// run in it.
    #[must_use]
    pub fn transaction_at(self, isolation: Isolation) -> TransactionStart {
        self.settings().iter().fold(TransactionStart::at(isolation), |start, planning| {
            start.with_local(planning.setting, planning.value)
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::{command::rendering::RenderedCommand, statement_planning::StatementPlanning, transaction::Isolation};
    use pretty_assertions::assert_eq;

    /// A read of several statements over one snapshot begins at its isolation
    /// level with the planning's settings in the same command.
    #[test]
    fn a_planned_transaction_at_an_isolation_level_begins_there_with_the_planning_s_settings() {
        assert_eq!(
            StatementPlanning::Cached.transaction_at(Isolation::RepeatableRead).rendered(),
            "BEGIN ISOLATION LEVEL REPEATABLE READ"
        );
        assert_eq!(
            StatementPlanning::GenericSerial.transaction_at(Isolation::RepeatableRead).rendered(),
            "BEGIN ISOLATION LEVEL REPEATABLE READ; SET LOCAL plan_cache_mode = 'force_generic_plan'; SET LOCAL max_parallel_workers_per_gather = '0'"
        );
    }

    /// The settings travel in the message that begins the write, so they cost
    /// the write no exchange of their own.
    #[test]
    fn a_write_begins_planned_generically_in_its_begin_command() {
        assert_eq!(
            StatementPlanning::GenericSerial.transaction_at(Isolation::ReadCommitted).rendered(),
            "BEGIN; SET LOCAL plan_cache_mode = 'force_generic_plan'; SET LOCAL max_parallel_workers_per_gather = '0'"
        );
    }

    #[test]
    fn a_cached_statement_runs_outside_a_transaction_of_its_own() {
        assert_eq!(StatementPlanning::Cached.transaction(), None);
        assert_eq!(StatementPlanning::Cached.settings(), &[]);
    }

    #[test]
    fn generic_serial_planning_opens_a_session_planned_generically_and_serially() {
        assert_eq!(
            StatementPlanning::GenericSerial
                .settings()
                .iter()
                .map(|planning| format!("{}={}", planning.setting, planning.value))
                .collect::<Vec<_>>(),
            vec!["plan_cache_mode=force_generic_plan", "max_parallel_workers_per_gather=0"]
        );
    }

    #[test]
    fn bounded_streams_keep_the_cached_plan_and_run_serially() {
        assert_eq!(
            StatementPlanning::BoundedStreams.transaction().map(|start| start.rendered()).as_deref(),
            Some("BEGIN; SET LOCAL max_parallel_workers_per_gather = '0'")
        );
    }

    #[test]
    fn bound_value_planning_forces_custom_plans_for_its_transaction_alone() {
        assert_eq!(
            StatementPlanning::BoundValues.transaction().map(|start| start.rendered()).as_deref(),
            Some("BEGIN; SET LOCAL plan_cache_mode = 'force_custom_plan'")
        );
    }

    #[test]
    fn gated_branches_are_planned_with_their_values_and_run_serially() {
        assert_eq!(
            StatementPlanning::GatedBranches.transaction().map(|start| start.rendered()).as_deref(),
            Some("BEGIN; SET LOCAL plan_cache_mode = 'force_custom_plan'; SET LOCAL max_parallel_workers_per_gather = '0'")
        );
    }

    #[test]
    fn generic_serial_planning_keeps_the_generic_plan_and_runs_serially() {
        assert_eq!(
            StatementPlanning::GenericSerial.transaction().map(|start| start.rendered()).as_deref(),
            Some("BEGIN; SET LOCAL plan_cache_mode = 'force_generic_plan'; SET LOCAL max_parallel_workers_per_gather = '0'")
        );
    }
}
