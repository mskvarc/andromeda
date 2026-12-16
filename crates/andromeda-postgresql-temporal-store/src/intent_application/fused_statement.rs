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
//! inserts for it, as the recording statement keys them.

use crate::intent_application::{
    evolution_upsert::{changed_evolutions, with_evolutions},
    history_statements::with_scope_history,
    recorded_entries::evolved_rows,
    recording_statement::{Recorded, RecordedHistory, keyed_history_insert, with_keyed_recording},
    staged_source::StagedSource,
};
use sea_query::{CommonTableExpression, DynIden, WithClause, WithQuery, error::Error as SeaQueryError};

/// The Temporal Evolutions, the streams the entries lack and the attribute
/// history of `source` in one statement, returning each evolution it created
/// or gave a type as the evolution statement returns it
/// ([`changed_evolutions`]).
///
/// The evolutions and their memberships ([`with_evolutions`]) come first,
/// then the recorded rows of the evolved Entities, materialized once
/// ([`evolved_rows`]), the streams the grains among them lack, the rows keyed
/// by stream and the writes of the recording ([`with_keyed_recording`]), the
/// history insert ([`keyed_history_insert`]), and the Scope rows
/// ([`with_scope_history`]). A guarded statement answers whether an intent
/// of its Entities is queued before each evolution
/// ([`QueueGuard::answered`](crate::intent_application::queue_guard::QueueGuard::answered)).
///
/// # Errors
///
/// Returns [`SeaQueryError`] when a write cannot be built.
pub(crate) fn fused_statement(source: &StagedSource, schema: Option<&DynIden>) -> Result<WithQuery, SeaQueryError> {
    let mut with = WithClause::new();
    with_evolutions(&mut with, source, schema)?;
    with.cte(
        CommonTableExpression::new()
            .table_name(Recorded)
            .query(evolved_rows(source, schema))
            .materialized(true)
            .to_owned(),
    );
    with_keyed_recording(&mut with, schema)?;
    with.cte(
        CommonTableExpression::new()
            .table_name(RecordedHistory)
            .query(keyed_history_insert(schema)?)
            .to_owned(),
    );
    with_scope_history(&mut with, source, schema)?;
    let answer = changed_evolutions();
    Ok(with.query(match source.guard() {
        Some(guard) => guard.answered(Some(answer)),
        None => answer,
    }))
}
