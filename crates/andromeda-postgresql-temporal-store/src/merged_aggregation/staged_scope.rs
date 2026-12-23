//! Staging the Scope history of an Entity whose groups are keyed by the Scope in
//! force (temporal aggregation grouping extension).
//!
//! The Scope is a fact of the Entity whichever part holds it (clause 4.18), so
//! the events held here join the answered ones even where the merged Entity
//! leaves the local part out. Only the events in force in the window are staged,
//! however long the history is. No event displaces another: those at one instant
//! are merged where the statement reads them, so an event two holders state
//! counts once.

use crate::{
    error::TemporalStoreError,
    intent_application::{intent_source::IntentSource, record_scope_in_tx},
    merged_aggregation::{
        StagedWrites,
        copied_history::source_branch,
        staging_statements::{branch_schema, temporary, temporary_schema},
    },
    repo::TemporalRepository,
    temporal_entry_record::{TemporalEntryRecord, TemporalIntentRecord, scope_entry::placed_scope_entries},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::temporal::{compiled::CompiledTemporalQuery, grouping::compiled_grouping::CompiledGrouping, window::TemporalWindow};
use andromeda_postgresql_query::{
    history_source::{HistoryOf, scope_rows::scope_rows},
    scope_validity::ScopeEvent,
};
use andromeda_postgresql_schema::temporal::ScopeHistory;
use andromeda_postgresql_seaquery::{command::Command, statement::Statement, temporary_table::TemporaryCopy};
use andromeda_postgresql_stored_form::history_entry_values::scope_value_columns;
use andromeda_postgresql_temporal_query::scope_in_force::events_in_force;
use andromeda_temporal::{
    answered_scope::AnsweredScope,
    error::TemporalError,
    merged_instances::AnsweredInstances,
    merged_parts::{LocalPart, MergedEntity},
};
use sea_query::{DynIden, Expr, InsertStatement, IntoIden, Query, error::Error as SeaQueryError};
use sqlx::PgConnection;

/// The columns that name an event, ahead of those its value is held in.
const EVENT_COLUMNS: [ScopeHistory; 3] = [ScopeHistory::RecordedAt, ScopeHistory::WriteId, ScopeHistory::WriteOrdinal];

impl TemporalRepository {
    /// Stage the Scope events the branch `snapshot` names holds of `entity`, and
    /// those `answered` states, where the grouping of `compiled` reads them.
    /// Answers why an answered event was left out, when one was.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalStoreError`] when a statement or a dictionary lookup
    /// fails.
    pub(super) async fn stage_scope(
        &self,
        tx: &mut PgConnection,
        snapshot: Option<&DynIden>,
        entity: MergedEntity<'_>,
        compiled: &CompiledTemporalQuery,
        answered: &AnsweredInstances,
        writes: &StagedWrites,
    ) -> Result<Option<TemporalError>, TemporalStoreError> {
        if !compiled.representation.grouping.as_ref().is_some_and(CompiledGrouping::keys_on_the_scope) {
            return Ok(None);
        }
        scope_table(&branch_schema(snapshot.cloned())).to_query().execute(&mut *tx).await?; // clone: the statement owns the schema it names
        let entity_key = self.staged_entity(tx, entity).await?;
        match entity.local {
            LocalPart::Excluded => {}
            LocalPart::Included | LocalPart::KeysAlone(_) => {
                copy_scope(snapshot, entity.entity_id, entity_key, compiled.window)?
                    .to_query()
                    .execute(&mut *tx)
                    .await?;
            }
        }
        let timeproperty = compiled.window.timeproperty;
        let AnsweredScope { events, refusal } = answered.scope_on(timeproperty);
        let entries: Vec<Vec<TemporalEntryRecord>> = events
            .iter()
            .map(|event| placed_scope_entries(event, timeproperty))
            .collect::<Result<_, TemporalStoreError>>()?;
        if !entries.is_empty() {
            let entries = entries.into_iter().flatten().collect();
            let intents = [TemporalIntentRecord::reaching(String::from(entity.entity_id.as_str()), Vec::new(), 0, entries)];
            let source = IntentSource::Bound {
                record: &writes.apart,
                intents: &intents,
                established: &[],
            };
            record_scope_in_tx(tx, &source, &temporary_schema()).await?;
        }
        Ok(refusal)
    }
}

/// The temporary copy of the shape of the Scope history of `branch`.
fn scope_table(branch: &DynIden) -> TemporaryCopy {
    TemporaryCopy::new(ScopeHistory::Table, (branch.clone(), ScopeHistory::Table.into_iden()))
}

/// Copy the Scope events the branch `snapshot` names holds of `entity_id`, its
/// queued ones included, that are in force in `window` to the staged Entity keyed
/// `entity_key`.
///
/// # Errors
///
/// Returns [`SeaQueryError`] when the statement cannot be assembled.
fn copy_scope(snapshot: Option<&DynIden>, entity_id: &Identifier, entity_key: i64, window: TemporalWindow) -> Result<InsertStatement, SeaQueryError> {
    let columns = || EVENT_COLUMNS.into_iter().chain(scope_value_columns());
    let (branch, of) = (source_branch(snapshot), HistoryOf::Entity(Expr::val(entity_id.as_str())));
    let mut select = Query::select();
    select
        .expr(Expr::val(entity_key))
        .exprs(columns().map(|column| Expr::col((ScopeEvent, column))))
        .from(scope_rows(&branch, &of, ScopeEvent))
        .cond_where(events_in_force(&branch, &of, window));
    let mut insert = Query::insert();
    insert
        .into_table(temporary(ScopeHistory::Table))
        .columns([ScopeHistory::EntityKey].into_iter().chain(columns()))
        .select_from(select)?;
    Ok(insert.take())
}

#[cfg(test)]
mod tests {
    use crate::merged_aggregation::staged_scope::copy_scope;
    use andromeda_ngsi_ld_lexicon::time_prop::TimeProp;
    use andromeda_ngsi_ld_query::temporal::window::{TemporalWindow, TimeInterval};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, IntoIden};

    /// The live branch's queued events are copied beside its recorded ones, from
    /// the live schema the temporary copies shadow; a Snapshot has no queue. Of
    /// those before the window the latest alone is copied.
    #[test]
    fn the_scope_events_of_an_entity_are_copied_to_the_staged_one() {
        let opening = "2026-11-06T08:00:00Z".parse().expect("a valid instant");
        let window = TemporalWindow::builder()
            .timeproperty(TimeProp::Observed)
            .interval(TimeInterval::After(opening))
            .build();
        let vehicle = "urn:ngsi-ld:Vehicle:1".parse().expect("a valid identifier");
        let snapshot = Alias::new("snap_7").into_iden();
        for (index, branch) in [None, Some(&snapshot)].into_iter().enumerate() {
            assert_statement_snapshot!(
                format!("staged-scope-the-scope-events-of-an-entity-are-copied-to-the-staged-one-{}", index + 1),
                copy_scope(branch, &vehicle, 9, window).expect("the copy builds")
            );
        }
    }
}
