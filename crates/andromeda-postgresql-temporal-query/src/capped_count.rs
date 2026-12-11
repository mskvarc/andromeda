//! Counting the instances of the stream under `st` that a bound admits, up
//! to a cap, so a count past the cap reads no further than it.

use crate::stream_parts::{admitted, over_parts};
use andromeda_postgresql_query::history_source::HistoryBranch;
use andromeda_postgresql_seaquery::{aggregate::count_all, literal::int_literal, scalar_subquery::scalar_subquery};
use sea_query::{Condition, Iden, Query, SimpleExpr};

/// How far a statement counts the instances of a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstanceCount {
    /// Up to the cap given: each part of the stream is read up to it, and so
    /// are the parts together.
    UpTo(u64),
    /// Every instance, however many.
    Exact,
}

/// Alias `held`: the instances a count reads, before the cap.
#[derive(Iden, Clone, Copy)]
#[iden = "held"]
struct Held;

/// Alias `counted`: the instances a count counts.
#[derive(Iden, Clone, Copy)]
#[iden = "counted"]
struct Counted;

/// The number of instances of the stream under `st` that `condition` and
/// `bound` admit, counted as `counting` says.
pub(crate) fn counted_instances(branch: &HistoryBranch, condition: &Condition, bound: Option<&SimpleExpr>, counting: InstanceCount) -> SimpleExpr {
    let held = over_parts(branch, |part| {
        let mut instance = admitted(part, condition);
        instance.expr(int_literal(1));
        if let Some(bound) = bound {
            instance.and_where(bound.clone());
        }
        if let InstanceCount::UpTo(cap) = counting {
            instance.limit(cap);
        }
        instance
    });
    let rows = match counting {
        InstanceCount::UpTo(cap) => {
            let mut capped = Query::select();
            capped.expr(int_literal(1)).from_subquery(held, Held).limit(cap);
            capped
        }
        InstanceCount::Exact => held,
    };
    let mut count = Query::select();
    count.expr(count_all()).from_subquery(rows, Counted);
    scalar_subquery(count)
}
