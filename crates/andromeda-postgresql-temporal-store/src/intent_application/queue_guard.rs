//! Holding a commit's history back while an intent of its Entities waits in
//! the queue, inside the statement that records it.
//!
//! Clauses 4.5.7, 4.5.8 and 4.8 read an Entity's history in the order its
//! writes committed, so a live synchronous commit records inline only the
//! history no queued history of its Entities precedes. Its first history
//! statement runs after its entity statements locked the row of every Entity
//! it records history for: that statement's snapshot holds every intent the
//! Entities' earlier writers committed, an intent a drain is applying but has
//! not committed is still seen queued, and no writer queues another before the
//! commit ends. A guarded statement reads the queue itself. When an intent of
//! any of the Entities is queued, every relation it reads the commit's intents
//! and established evolutions from is empty, so it writes nothing, and it
//! answers that one is. When none is, it records as it would unguarded, and
//! the statements after it need no guard.

use andromeda_postgresql_schema::queue::TemporalAppendIntents;
use andromeda_postgresql_seaquery::{
    literal::{int_literal, true_literal},
    statement_arguments::StatementArguments,
    supplied_membership::{SuppliedMembership, is_member_of},
};
use sea_query::{Asterisk, CaseStatement, Expr, Iden, JoinType, Keyword, Query, SelectStatement, SimpleExpr};

/// Whether an intent of the guarded Entities is queued, `queued`, the first
/// column of a guarded statement's answer.
#[derive(Iden, Clone, Copy)]
#[iden = "queued"]
struct Queued;

/// The single row a guarded statement answers from, `g`.
#[derive(Iden, Clone, Copy)]
#[iden = "g"]
struct GuardRow;

/// The answer of the statement the guard wraps, `o`.
#[derive(Iden, Clone, Copy)]
#[iden = "o"]
struct GuardedAnswer;

/// The Entities whose queued intents hold a statement's writes back, as
/// supplied to its run.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct QueueGuard {
    /// The identifiers of the Entities.
    entities: SuppliedMembership,
}

impl QueueGuard {
    /// Guard the Entities `entity_ids` names, each once, supplied to
    /// `arguments`.
    pub(crate) fn supplied<'a>(arguments: &mut StatementArguments<'a>, entity_ids: Vec<&'a str>) -> QueueGuard {
        QueueGuard {
            entities: arguments.membership(entity_ids),
        }
    }

    /// Whether an intent of the guarded Entities is queued:
    /// `EXISTS (SELECT 1 FROM temporal_append_intents WHERE entity_id = ANY($ids))`.
    ///
    /// The subquery names nothing of the statement around it, so PostgreSQL
    /// reads it once per place it appears, each time from the statement's
    /// snapshot.
    pub(crate) fn holds(self) -> SimpleExpr {
        let mut queued = Query::select();
        queued
            .expr(int_literal(1))
            .from(TemporalAppendIntents::Table)
            .and_where(is_member_of(Expr::col(TemporalAppendIntents::EntityId), self.entities));
        Expr::exists(queued)
    }

    /// `value` unless an intent of the guarded Entities is queued, else NULL:
    /// `CASE WHEN <holds> THEN NULL ELSE <value> END`. An array a statement
    /// unnests reads as no row at all where the guard holds.
    pub(crate) fn admitted(self, value: SimpleExpr) -> SimpleExpr {
        CaseStatement::new().case(self.holds(), Keyword::Null).finally(value).into()
    }

    /// The query of a guarded statement: one row per row of `answer`, else
    /// one row of NULLs, each led by whether the guard held.
    ///
    /// ```sql
    /// SELECT <holds> AS queued, o.* FROM (SELECT 1) AS g LEFT JOIN (<answer>) AS o ON TRUE
    /// ```
    ///
    /// Where the guard held the statement wrote nothing, so `answer` is empty
    /// and the one row says only that.
    pub(crate) fn answered(self, answer: Option<SelectStatement>) -> SelectStatement {
        let mut query = Query::select();
        query.expr_as(self.holds(), Queued);
        if let Some(answer) = answer {
            query
                .column((GuardedAnswer, Asterisk))
                .from_subquery(Query::select().expr(int_literal(1)).take(), GuardRow)
                .join_subquery(JoinType::LeftJoin, answer, GuardedAnswer, true_literal());
        }
        query
    }
}
