//! Writing the Temporal Evolutions, the missing streams, the attribute history
//! and the Scope rows of a source in one statement.
//!
//! A commit whose entity writes established the evolution of every Entity its
//! intents state types for, whose every attribute entry belongs to an intent
//! stating types and none of whose entries carries a client-supplied
//! `instanceId`, has nothing for the statements between the evolutions and
//! the history to decide, so one statement writes what the evolution
//! statement and the recording statement write one after the other. The
//! history rows are read from the evolutions the statement reads, never from
//! the identity rows a second time, and each takes the key of the stream the
//! statement's snapshot holds for its grain, else of the stream the statement
//! inserts for it.
//!
//! That needs every stream the statement does not insert in its snapshot. The
//! commit holds the identity row of each established evolution from its
//! entity write to its commit, and every statement inserting a stream into a
//! branch a commit writes runs in an application holding the identity row of
//! the stream's Entity, so no other transaction inserts a stream of these
//! Entities while the statement runs. A stream the snapshot lacked would leave
//! its history row without a stream, which the history's own constraint
//! refuses. A stream the statement inserts is seeded complete, so the growth,
//! which reads the catalogue as the snapshot holds it, leaves it alone.

use crate::intent_application::{
    evolution_upsert::{changed_evolutions, with_evolutions},
    history_statements::with_scope_history,
    intent_source::StagedSource,
    recorded_entries::{FoundStream, evolved_rows},
    recording_statement::{Recorded, history_insert, rows_of, with_recording_writes},
    stream_insertion::{inserted_streams, with_missing_streams},
};
use andromeda_postgresql_schema::temporal::{AttributeHistory, TemporalAttributeStreams};
use sea_query::{
    Asterisk,
    CommonTableExpression,
    Condition,
    DynIden,
    Expr,
    ExprTrait,
    Func,
    Iden,
    JoinType,
    Query,
    SelectStatement,
    WithClause,
    WithQuery,
    error::Error as SeaQueryError,
};

/// The recorded rows each beside the key of its stream, `keyed`.
#[derive(Iden, Clone, Copy)]
#[iden = "keyed"]
struct Keyed;

/// The streams the statement inserted, as their keys and grains, `inserted`.
#[derive(Iden, Clone, Copy)]
#[iden = "inserted"]
struct Inserted;

/// The history insert, `recorded_history`, whose only purpose is to run.
#[derive(Iden, Clone, Copy)]
#[iden = "recorded_history"]
struct RecordedHistory;

/// The Temporal Evolutions, the streams the entries lack and the attribute
/// history of `source` in one statement, returning each evolution it created
/// or gave a type as the evolution statement returns it
/// ([`changed_evolutions`]).
///
/// The evolutions and their memberships ([`with_evolutions`]) come first,
/// then the recorded rows of the evolved Entities, materialized once
/// ([`evolved_rows`]), the streams of the grains among them the snapshot
/// holds none of ([`with_missing_streams`]), the rows keyed by the stream
/// found or inserted, and the writes of the recording over the keyed rows
/// ([`with_recording_writes`], [`history_insert`]), and the Scope rows
/// ([`with_scope_history`]).
///
/// # Errors
///
/// Returns [`SeaQueryError`] when a write cannot be built.
pub(crate) fn fused_statement(source: &StagedSource<'_>, schema: Option<&DynIden>) -> Result<WithQuery, SeaQueryError> {
    let mut with = WithClause::new();
    with_evolutions(&mut with, source, schema)?;
    with.cte(
        CommonTableExpression::new()
            .table_name(Recorded)
            .query(evolved_rows(source, schema))
            .materialized(true)
            .to_owned(),
    );
    with_missing_streams(&mut with, rows_of(Recorded), schema)?;
    with.cte(CommonTableExpression::new().table_name(Keyed).query(keyed_rows()).materialized(true).to_owned());
    with_recording_writes(&mut with, Keyed, schema)?;
    with.cte(
        CommonTableExpression::new()
            .table_name(RecordedHistory)
            .query(history_insert(schema, rows_of(Keyed))?)
            .to_owned(),
    );
    with_scope_history(&mut with, source, schema)?;
    Ok(with.query(changed_evolutions()))
}

/// Every recorded row beside the key of the stream of its grain: the one the
/// snapshot holds, else the one the statement inserted.
fn keyed_rows() -> SelectStatement {
    let grain = |column: TemporalAttributeStreams| Expr::col((Inserted, column)).equals((Recorded, column));
    Query::select()
        .column((Recorded, Asterisk))
        .expr_as(
            Func::coalesce([Expr::col((Recorded, FoundStream)), Expr::col((Inserted, TemporalAttributeStreams::StreamKey))]),
            AttributeHistory::StreamKey,
        )
        .from(Recorded)
        .join_subquery(
            JoinType::LeftJoin,
            inserted_streams(),
            Inserted,
            Condition::all()
                .add(grain(TemporalAttributeStreams::EntityKey))
                .add(grain(TemporalAttributeStreams::AttributeNameKey))
                .add(grain(TemporalAttributeStreams::DatasetKey)),
        )
        .take()
}
