//! The candidates a batch delete locks, and what it answers for each.
//!
//! The delete reads each candidate's identity row under the lock it takes,
//! so the row's latest instant and whether it keeps the row are the ones the
//! writer it waited on left, and its answer carries the system attributes the
//! clause 5.6.10 notification needs, which it cannot read once the rows are
//! gone.

use crate::entity::write::{
    latest_instant::{LatestInstant, latest_instant, latest_where_refused},
    staging::{Staged, StagedColumn},
    statement_ctes::Doomed,
    version_guard::expectation,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_postgresql_branch::table_of;
use andromeda_postgresql_schema::current::{E, Entities};
use andromeda_postgresql_seaquery::clock::now;
use andromeda_postgresql_stored_form::entity_sides::{holds_current_state, holds_evolution};
use sea_query::{Alias, Expr, ExprTrait, FunctionCall, Iden, IntoIden, JoinType, LockType, Query, SelectStatement, SimpleExpr};

/// The column the delete answers its transaction timestamp under.
pub(super) const COMMITTED_AT: &str = "committed_at";

/// Whether a doomed Entity keeps its identity row, for its Temporal Evolution
/// or its queued history, `kept`, a column of `doomed`.
#[derive(Iden, Clone, Copy)]
#[iden = "kept"]
pub(super) struct Kept;

/// The latest instant a doomed Entity holds, `latest`, a column of `doomed`.
#[derive(Iden, Clone, Copy)]
#[iden = "latest"]
pub(super) struct Latest;

/// The delete's candidates, `doomed`: each identity row `staging` names that
/// holds a current state and still stands as its expectation states, locked,
/// with the system attributes the notification needs, whether the delete
/// keeps the row, and the latest instant it holds.
///
/// The lock reads each row as the writer it waited on left it, so its latest
/// instant is the one the deletion is compared with, and an enqueue committed
/// while the statement waited keeps the row.
pub(super) fn doomed_candidates(target: &ContextTarget, staging: FunctionCall) -> SelectStatement {
    Query::select()
        .expr(Expr::col((E, Entities::EntityKey)))
        .expr(Expr::col((E, Entities::Id)))
        .expr(Expr::col((E, Entities::CreatedAt)))
        .expr(Expr::col((E, Entities::ModifiedAt)))
        .expr(Expr::col((E, Entities::ExpiresAt)))
        .expr_as(holds_evolution(E).or(Expr::col((E, Entities::DeletedOrQueuedAt)).is_not_null()), Kept)
        .expr_as(latest_instant(E), Latest)
        .from_function(staging, Staged)
        .join_as(
            JoinType::Join,
            table_of(target, Entities::Table),
            E,
            Expr::col((E, Entities::Id)).equals((Staged, StagedColumn::Id)),
        )
        .and_where(holds_current_state(E))
        .cond_where(expectation(Staged, E))
        .lock_with_tables(LockType::Update, [E.into_iden()])
        .take()
}

/// What the delete answers for every candidate: its system attributes, the
/// transaction timestamp, and its latest instant where `refused` left it
/// standing.
pub(super) fn deletion_answer(refused: SimpleExpr) -> SelectStatement {
    Query::select()
        .columns([
            Entities::Id.into_iden(),
            Entities::CreatedAt.into_iden(),
            Entities::ModifiedAt.into_iden(),
            Entities::ExpiresAt.into_iden(),
        ])
        .expr_as(now(), Alias::new(COMMITTED_AT))
        .expr_as(latest_where_refused(refused, Expr::col(Latest)), LatestInstant)
        .from(Doomed)
        .take()
}
