//! A clause 6.3.10 page of one Entity's history, or its `lastN`, read stream
//! by stream.
//!
//! Every part of every attribute stream is read ordered on the requested axis
//! and limited, so the stream-led axis index returns the page and stops: a
//! page costs the instances it keeps, not every instance in the window.
//!
//! A forward or backward page keeps the group of instances sharing the instant
//! at its edge whole, so a client resuming from the `Content-Range` end neither
//! skips nor splits it. The read finds the edge first, the instant of the
//! page's last counted instance, and then keeps every instance up to it. A
//! stream holding instances beyond the edge was cut, which the page reports
//! beside its rows as `stream_continues`. A read that pages no stream projects
//! the same column as `FALSE`, so every history row says whether its stream was
//! cut and a reader never infers it from a column that is missing.
//!
//! Every represented instance carries an instant on the requested axis, so the
//! stream-led index a part is ordered and bounded on serves every read here,
//! and a page, a walk over every page and the last `n` instances all hold the
//! same instances (clauses 5.7.3.4 and 6.3.10).

use crate::{
    alias::Ah,
    history::project_base_columns,
    stream_bound::StreamBound,
    stream_parts::{admitted, entity_streams, in_any_part, over_parts},
};
use andromeda_ngsi_ld_query::temporal::{
    compiled::CompiledTemporalQuery,
    instance_page::{InstancePage, PageDirection},
    period_budget::PeriodBudget,
    window::TimeInterval,
};
use andromeda_postgresql_query::history_source::{
    HistoryBranch,
    HistoryOf,
    axis::{axis_bound, axis_column, axis_order},
};
use andromeda_postgresql_schema::temporal::AttributeHistory;
use andromeda_postgresql_seaquery::{
    literal::{false_literal, int_literal},
    open_instant::{or_end_of_time, or_start_of_time},
};
use chrono::{DateTime, Utc};
use sea_query::{Alias, Asterisk, Condition, Expr, ExprTrait, Iden, IntoIden, JoinType, Order, Query, SelectStatement, SimpleExpr};
use std::num::NonZeroU32;

/// Alias `edge_candidates`: the instants each part could place a page's edge
/// at.
#[derive(Iden, Clone, Copy)]
#[iden = "edge_candidates"]
struct EdgeCandidates;

/// Alias `edge_row`: the instant at the edge of a stream's page.
#[derive(Iden, Clone, Copy)]
#[iden = "edge_row"]
struct EdgeRow;

/// Alias `stream_edge`: the edge of a stream's page and whether the stream
/// runs on beyond it.
#[derive(Iden, Clone, Copy)]
#[iden = "stream_edge"]
pub(crate) struct StreamEdge;

/// Alias `page`: the instances one stream's page keeps.
#[derive(Iden, Clone, Copy)]
#[iden = "page"]
struct Page;

/// Alias `latest`: the most recent instances of every part before the last
/// `n` of them are taken.
#[derive(Iden, Clone, Copy)]
#[iden = "latest"]
struct Latest;

/// Column `edge`: the instant on the axis of a page's last counted instance.
#[derive(Iden, Clone, Copy)]
#[iden = "edge"]
pub(crate) struct Edge;

/// Column `stream_continues`: whether the stream holds instances in the window
/// beyond its page.
#[derive(Iden, Clone, Copy)]
#[iden = "stream_continues"]
pub(crate) struct StreamContinues;

/// The direction a page walks a stream in (clause 6.3.10).
#[derive(Clone, Copy)]
pub(crate) enum Walk {
    /// Without `lastN`: from the least recent instant.
    Forward,
    /// With a `lastN` above the broker's maximum: from the most recent instant.
    Backward,
}

impl Walk {
    /// The walk a page running in `direction` makes of each stream.
    pub(crate) const fn of(direction: PageDirection) -> Walk {
        match direction {
            PageDirection::Forward => Walk::Forward,
            PageDirection::Backward { .. } => Walk::Backward,
        }
    }

    /// The axis order the walk reads a stream in.
    pub(crate) const fn order(self) -> Order {
        match self {
            Walk::Forward => Order::Asc,
            Walk::Backward => Order::Desc,
        }
    }

    /// The instant whose instances the walk reads over `interval` without
    /// counting them: the inclusive lower bound of `after` and `between`
    /// (clause 4.11) forwards, `None` over any other interval and backwards.
    pub(crate) const fn uncounted_bound(self, interval: TimeInterval) -> Option<DateTime<Utc>> {
        match (self, interval) {
            (Walk::Forward, TimeInterval::After(lower) | TimeInterval::Between { from: lower, .. }) => Some(lower),
            (Walk::Forward, TimeInterval::Unbounded | TimeInterval::Before(_)) | (Walk::Backward, _) => None,
        }
    }

    /// The bound a walk keeps the instances on the held side of `edge` by:
    /// forwards those at or before it, backwards those at or after it.
    pub(crate) fn held_side(self, axis: SimpleExpr, edge: SimpleExpr) -> SimpleExpr {
        match self {
            Walk::Forward => axis.lte(edge),
            Walk::Backward => axis.gte(edge),
        }
    }
}

/// Which instances of each stream an instance read keeps.
#[derive(Clone, Copy)]
pub(crate) enum StreamPaging {
    /// Every instance in the window.
    Whole,
    /// The last `n` instances, the whole answer to a `lastN` within the
    /// broker's maximum.
    LastN(NonZeroU32),
    /// A page walked in the direction given, counting the instances given.
    Walked(Walk, u32),
}

impl StreamPaging {
    /// How `page` keeps each stream; a page of periods, which an instance
    /// representation never compiles to, counts its periods as instances.
    pub(crate) const fn of(page: InstancePage) -> StreamPaging {
        match page {
            InstancePage::Whole => StreamPaging::Whole,
            InstancePage::LastN { n } => StreamPaging::LastN(n),
            InstancePage::Forward { size }
            | InstancePage::Periods {
                budget: PeriodBudget { periods: size, .. },
            } => StreamPaging::Walked(Walk::Forward, size),
            InstancePage::Backward { size, .. }
            | InstancePage::PeriodsBackward {
                budget: PeriodBudget { periods: size, .. },
                ..
            } => StreamPaging::Walked(Walk::Backward, size),
        }
    }
}

/// The edge of the page of `size` the stream under `st` is walked to, and
/// whether the stream runs on beyond it; no row when the stream's instances
/// fill no page.
///
/// A forward page leaves the instances on the inclusive lower bound of
/// `after` and `between` (clause 4.11) uncounted: they are the group the
/// previous page ended on, and counting them could stall a resumed walk on
/// that one instant.
pub(crate) fn stream_edge(branch: &HistoryBranch, compiled: &CompiledTemporalQuery, condition: &Condition, walk: Walk, size: u32) -> SelectStatement {
    let timeproperty = compiled.window.timeproperty;
    let candidates = over_parts(branch, |part| {
        let mut candidate = admitted(part, condition);
        candidate.expr_as(Expr::col((Ah, axis_column(timeproperty))), Edge);
        if let Some(lower) = walk.uncounted_bound(compiled.window.interval) {
            candidate.and_where(axis_bound(Ah, timeproperty, |instant| instant.gt(lower)));
        }
        candidate.order_by_expr(axis_order(Ah, timeproperty), walk.order()).limit(u64::from(size));
        candidate
    });
    let mut edge_row = Query::select();
    edge_row
        .expr(Expr::col((EdgeCandidates, Edge)))
        .from_subquery(candidates, EdgeCandidates)
        .order_by((EdgeCandidates, Edge), walk.order())
        .offset(u64::from(size.saturating_sub(1)))
        .limit(1);

    let edge = Expr::col((EdgeRow, Edge));
    let beyond = in_any_part(branch, |part| {
        let mut beyond = admitted(part, condition);
        beyond.expr(int_literal(1)).and_where(axis_bound(Ah, timeproperty, |instant| match walk {
            Walk::Forward => instant.gt(edge.clone()),
            Walk::Backward => instant.lt(edge.clone()),
        }));
        beyond
    });

    let mut select = Query::select();
    select.expr_as(edge, Edge).expr_as(beyond, StreamContinues).from_subquery(edge_row, EdgeRow);
    select
}

/// The edge `stream_edge` holds for the stream under `st`, open on the far
/// side when the stream fills no page.
pub(crate) fn own_edge(walk: Walk) -> SimpleExpr {
    let edge = Expr::col((StreamEdge, Edge));
    match walk {
        Walk::Forward => or_end_of_time(edge),
        Walk::Backward => or_start_of_time(edge),
    }
}

/// The instances the page of the stream under `st` keeps: every instance on
/// the held side of `edge`, or every instance when there is none.
///
/// The read ends in `OFFSET 0`, so PostgreSQL keeps it a subquery rather than
/// pulling it up into the outer join. Pulled up, its bound on the edge becomes
/// a join filter, and a planner that estimates a stream to hold a few rows in
/// the window (most streams of a broker beside a few dense ones) reads the
/// stream's rows first and finds the edge again for every one of them.
fn kept_instances(branch: &HistoryBranch, compiled: &CompiledTemporalQuery, condition: &Condition, walk: Walk, edge: Option<&SimpleExpr>) -> SelectStatement {
    let mut kept = over_parts(branch, |part| {
        let mut rows = admitted(part, condition);
        project_base_columns(&mut rows);
        if let Some(edge) = edge {
            rows.and_where(axis_bound(Ah, compiled.window.timeproperty, |instant| walk.held_side(instant, edge.clone())));
        }
        rows
    });
    kept.offset(0);
    kept
}

/// Project that `select` answers every stream whole: a read that pages no
/// stream cuts none.
pub(crate) fn project_whole_streams(select: &mut SelectStatement) {
    select.expr_as(false_literal(), StreamContinues);
}

/// Order the history rows under `rows` as the reconstruction reads them: by
/// attribute, then on the axis, ties broken on the write that recorded each
/// row: write ids rise in the order their writes commit to a stream, and the
/// ordinal tells apart the rows of one write.
pub(crate) fn in_rendering_order(select: &mut SelectStatement, rows: impl IntoIden, axis: AttributeHistory) {
    let rows = rows.into_iden();
    select
        .order_by((rows.clone(), Alias::new("attribute_name")), Order::Asc)
        .order_by((rows.clone(), axis), Order::Asc)
        .order_by((rows.clone(), AttributeHistory::WriteId), Order::Asc)
        .order_by((rows, AttributeHistory::WriteOrdinal), Order::Asc);
}

/// Clause 6.3.10: the page of `size` instances of every stream the Entity
/// `of` names holds, walked in the direction `walk` and kept as `bound` says.
pub(crate) fn walked_history(
    branch: &HistoryBranch,
    of: &HistoryOf,
    compiled: &CompiledTemporalQuery,
    condition: &Condition,
    (walk, size): (Walk, u32),
    bound: StreamBound,
) -> SelectStatement {
    let mut select = Query::select();
    select.expr(Expr::col((Page, Asterisk)));
    match bound {
        StreamBound::OwnEdge => {
            select.expr_as(Expr::col((StreamEdge, StreamContinues)), StreamContinues);
            entity_streams(&mut select, branch, of);
            select
                .join_lateral(
                    JoinType::LeftJoin,
                    stream_edge(branch, compiled, condition, walk, size),
                    StreamEdge,
                    SimpleExpr::from(true),
                )
                .join_lateral(
                    JoinType::Join,
                    kept_instances(branch, compiled, condition, walk, Some(&own_edge(walk))),
                    Page,
                    SimpleExpr::from(true),
                );
        }
        StreamBound::CommonCut(cut) => {
            project_whole_streams(&mut select);
            entity_streams(&mut select, branch, of);
            let cut = cut.map(Expr::val);
            select.join_lateral(
                JoinType::Join,
                kept_instances(branch, compiled, condition, walk, cut.as_ref()),
                Page,
                SimpleExpr::from(true),
            );
        }
    }
    select
}

/// Order `select` on `instant` in the order `order`, and then on the columns
/// under `alias`, ties broken on the write that recorded each row in the same
/// order, so two instances sharing an instant are kept or dropped the same
/// way on every execution. A write id and its ordinal name one row.
fn in_write_order(select: &mut SelectStatement, alias: impl IntoIden, instant: SimpleExpr, order: Order) {
    let alias = alias.into_iden();
    select
        .order_by_expr(instant, order.clone())
        .order_by((alias.clone(), AttributeHistory::WriteId), order.clone())
        .order_by((alias, AttributeHistory::WriteOrdinal), order);
}

/// The first `limit` instances of the stream under `st` on the held side of
/// `bound`, taken in the order `order` on the axis and then on the write that
/// recorded each, each with the columns `project` projects, read under
/// `alias`.
pub(crate) fn first_instances(
    branch: &HistoryBranch,
    compiled: &CompiledTemporalQuery,
    condition: &Condition,
    (alias, order, limit): (impl IntoIden, Order, u64),
    bound: Option<&SimpleExpr>,
    project: impl Fn(&mut SelectStatement),
) -> SelectStatement {
    let alias = alias.into_iden();
    let timeproperty = compiled.window.timeproperty;
    let candidates = over_parts(branch, |part| {
        let mut first = admitted(part, condition);
        project(&mut first);
        if let Some(bound) = bound {
            first.and_where(bound.clone());
        }
        in_write_order(&mut first, Ah, axis_order(Ah, timeproperty), order.clone());
        first.limit(limit);
        first
    });
    let mut first = Query::select();
    first.expr(Expr::col((alias.clone(), Asterisk))).from_subquery(candidates, alias.clone());
    in_write_order(&mut first, alias.clone(), Expr::col((alias, axis_column(timeproperty))), order);
    first.limit(limit);
    first
}

/// The last `n` instances of the stream under `st`, "the last n timestamps
/// (in descending ordering) of the temporal property" of clauses 5.7.3.4 and
/// 5.7.4.4, each with the columns `project` projects.
pub(crate) fn latest_instances(
    branch: &HistoryBranch,
    compiled: &CompiledTemporalQuery,
    condition: &Condition,
    n: NonZeroU32,
    project: fn(&mut SelectStatement),
) -> SelectStatement {
    first_instances(branch, compiled, condition, (Latest, Order::Desc, u64::from(n.get())), None, project)
}

/// Clauses 5.7.3.4 and 5.7.4.4: a `lastN` the broker answers in full is
/// exactly the last `n` instances of every stream the Entity `of` names.
pub(crate) fn last_n_history(
    branch: &HistoryBranch,
    of: &HistoryOf,
    compiled: &CompiledTemporalQuery,
    condition: &Condition,
    n: NonZeroU32,
) -> SelectStatement {
    let mut select = Query::select();
    select.expr(Expr::col((Page, Asterisk)));
    project_whole_streams(&mut select);
    entity_streams(&mut select, branch, of);
    select.join_lateral(
        JoinType::Join,
        latest_instances(branch, compiled, condition, n, project_base_columns),
        Page,
        SimpleExpr::from(true),
    );
    select
}
