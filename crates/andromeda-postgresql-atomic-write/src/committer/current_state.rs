//! Applying one commit's writes to current state: the row locks, the
//! dictionary keys, and the fused insert, update and delete statements.

use crate::{
    attempt_failure::AttemptFailure,
    columns::{EntityBinds, columns_for, expectations},
    commit_lock,
    commit_refusal::{context_store, entity_statement},
    committer::PostgresAtomicCommitter,
    entity_group::{EntityGroups, IndexedWrite, delete_outcome, group, insert_outcome, returned_rows, take_returned, update_outcome},
    name_resolution::resolve_write_names,
    untouched_writes,
};
use andromeda_context_commit::{atomic_write::AtomicWrite, commit_invariant::CommitInvariant, error::CommitError, write_outcome::WriteOutcome};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::entity_system_times::EntitySystemTimes;
use andromeda_postgresql_context_store::{
    current_attribute::row_edit::Ordinals,
    entity::{removed_entity::RemovedEntity, repo::EntityRepository, written_evolution::WrittenEvolution, written_states::WrittenStates},
};
use chrono::{DateTime, Utc};
use sqlx::{Postgres, Transaction};
use std::collections::HashSet;

/// What one commit's entity statements produced.
pub(super) struct EntityMutations {
    /// Submission-order outcome of every write in the commit.
    pub(super) outcomes: Vec<WriteOutcome>,
    /// The Temporal Evolutions the creates and updates wrote beside the
    /// current state.
    pub(super) established: Vec<WrittenEvolution>,
}

/// The entities of `written` that landed, as `outcomes` says, with the times a
/// Snapshot captured them with.
fn captured_times<'w>(written: impl Iterator<Item = &'w IndexedWrite<'w>>, outcomes: &[Option<WriteOutcome>]) -> Vec<(&'w Identifier, EntitySystemTimes)> {
    written
        .filter(|(index, _)| {
            let outcome = outcomes.get(*index).and_then(Option::as_ref);
            outcome.is_some_and(|outcome| outcome.changed_at().is_some())
        })
        .filter_map(|(_, write)| Some((write.entity_id.as_ref(), write.dating.captured()?)))
        .collect()
}

impl PostgresAtomicCommitter {
    /// Apply every current-state mutation and preserve submission-order
    /// outcomes. Every entity inserted or updated is stamped `accepted_at`,
    /// the instant its attributes carry (clause 4.8), and an entity in
    /// `establishing` has its Temporal Evolution established beside it. An
    /// update states the ordinals of the rows it keeps as `ordinals` asks. A
    /// write to an Entity holding a later instant lands nothing, and its
    /// outcome carries that instant. The rows the commit writes are locked
    /// first, in identifier order, and a write that changes no current state
    /// is held to its precondition on its locked row. An entity a Snapshot
    /// captured is given the times it was retrieved with.
    pub(super) async fn apply_entities(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        target: &ContextTarget,
        writes: &[AtomicWrite],
        accepted_at: DateTime<Utc>,
        establishing: &HashSet<Identifier>,
        ordinals: Ordinals,
    ) -> Result<EntityMutations, AttemptFailure> {
        let EntityGroups {
            inserts,
            updates,
            deletes,
            untouched,
        } = group(writes);
        let mut outcomes: Vec<Option<WriteOutcome>> = writes.iter().map(|_| None).collect();
        let locked = commit_lock::lock(tx, target, writes).await?;
        untouched_writes::settle(&untouched, locked, &mut outcomes);
        // Minted before the fused statements run: both bind the key arrays.
        let names = resolve_write_names(tx, writes, self.entity_type_names.as_ref(), self.attribute_names.as_ref()).await?;
        let insert_binds = columns_for(&inserts, &names, establishing, ordinals)?;
        let update_binds = columns_for(&updates, &names, establishing, ordinals)?;
        let WrittenStates { written, mut evolutions } = Self::apply_inserts(tx, target, insert_binds, accepted_at).await?;
        let mut returned = returned_rows(written, |entity| (entity.id, entity.committed_at));
        for (index, write) in &inserts {
            outcomes[*index] = Some(insert_outcome(write.precondition, take_returned(&mut returned, write.entity_id.as_ref())));
        }
        evolutions.extend(Self::apply_updates(tx, target, &updates, update_binds, accepted_at, &mut outcomes).await?);
        let established = evolutions;
        if let ContextTarget::Snapshot(branch) = target {
            let captured = captured_times(inserts.iter().chain(&updates), &outcomes);
            EntityRepository::date_captured_in_tx(tx, branch, &captured)
                .await
                .map_err(|error| context_store(error))?;
        }
        self.apply_deletes(tx, target, &deletes, accepted_at, &mut outcomes).await?;
        let outcomes = outcomes
            .into_iter()
            .enumerate()
            .map(|(index, outcome)| outcome.ok_or(CommitError::Invariant(CommitInvariant::MissingOutcome { index })))
            .collect::<Result<Vec<WriteOutcome>, CommitError>>()?;
        Ok(EntityMutations { outcomes, established })
    }

    /// Insert the entity rows `binds` stages with one fused statement,
    /// returning what it landed.
    async fn apply_inserts(
        tx: &mut Transaction<'_, Postgres>,
        target: &ContextTarget,
        binds: EntityBinds<'_>,
        accepted_at: DateTime<Utc>,
    ) -> Result<WrittenStates, AttemptFailure> {
        EntityRepository::create_batch_in_tx(tx, target, &binds.entities, binds.rows, accepted_at)
            .await
            .map_err(|error| entity_statement(error))
    }

    /// Update the grouped entity rows `binds` stages with one fused
    /// statement, returning the Temporal Evolutions it wrote beside them.
    async fn apply_updates(
        tx: &mut Transaction<'_, Postgres>,
        target: &ContextTarget,
        updates: &[IndexedWrite<'_>],
        binds: EntityBinds<'_>,
        accepted_at: DateTime<Utc>,
        outcomes: &mut [Option<WriteOutcome>],
    ) -> Result<Vec<WrittenEvolution>, AttemptFailure> {
        if updates.is_empty() {
            return Ok(Vec::new());
        }
        let expected = expectations(updates);
        let WrittenStates { written, evolutions } =
            EntityRepository::save_batch_in_tx(tx, target, &binds.entities, binds.rows, binds.grains, &expected, accepted_at)
                .await
                .map_err(|error| entity_statement(error))?;
        let mut returned = returned_rows(written, |entity| (entity.id, entity.committed_at));
        for (index, write) in updates {
            outcomes[*index] = Some(update_outcome(write.precondition, take_returned(&mut returned, write.entity_id.as_ref())));
        }
        Ok(evolutions)
    }

    /// Delete the grouped entity rows stamped `accepted_at` and retain their
    /// pre-deletion state.
    async fn apply_deletes(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        target: &ContextTarget,
        deletes: &[IndexedWrite<'_>],
        accepted_at: DateTime<Utc>,
        outcomes: &mut [Option<WriteOutcome>],
    ) -> Result<(), CommitError> {
        if deletes.is_empty() {
            return Ok(());
        }
        let ids: Vec<Identifier> = deletes
            .iter()
            .map(|(_, write)| write.entity_id.as_ref().clone()) // clone: the SQL bind list owns identifiers borrowed from writes.
            .collect();
        let expected = expectations(deletes);
        let removed = EntityRepository::delete_batch_in_tx(tx, target, &ids, &expected, accepted_at)
            .await
            .map_err(|error| context_store(error))?;
        let mut returned = returned_rows(removed, |removed: RemovedEntity| {
            (removed.entity.id.clone(), (removed.entity, removed.committed_at)) // clone: both the lookup key and returned snapshot own the identifier.
        });
        for (index, write) in deletes {
            outcomes[*index] = Some(delete_outcome(write.precondition, take_returned(&mut returned, write.entity_id.as_ref())));
        }
        Ok(())
    }
}
