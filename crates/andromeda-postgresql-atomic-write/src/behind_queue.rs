//! A live synchronous commit's history, recorded inline for its Entities with
//! no queued history and queued behind the history of the others.
//!
//! Clauses 4.5.7, 4.5.8 and 4.8 read an Entity's history in the order its
//! writes committed. An Entity whose earlier respond-async history still waits
//! in the queue cannot have this commit's history recorded ahead of it: a
//! deletion would be judged against an evolution not yet written, and a
//! modification instant would land before an earlier one. Its intents join
//! the queue behind the earlier ones, and the drain applies them in order.
//!
//! The queue is read after the commit has written or locked its Entity rows,
//! so the row locks are held: every earlier writer of each Entity has
//! committed its intents, and an intent a drain is applying but has not
//! committed is still seen queued. The statement recording the history reads
//! it itself and records nothing while an intent of the commit's Entities is
//! queued, which they almost never are, so the commit spends no exchange on
//! the read. Only then, or where the recording's first statement cannot read
//! the queue, is the queue read on its own and the intents split by Entity.
//! Each intent is numbered from its own base ordinal, so splitting the
//! commit's intents by Entity leaves every history row's identity as it was.
//! A Temporal Evolution the commit's create or update established stands only
//! for an Entity recorded inline; one queued behind has it put back
//! ([`evolution_establishment`]).

use crate::{
    attempt_failure::AttemptFailure,
    commit_refusal,
    consequences::ConsequenceWrite,
    deferred_history,
    evolution_establishment::{self, Confirmation},
    history,
    intent_store::PostgresTemporalIntentStore,
};
use andromeda_context_commit::write_record::WriteRecord;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_context_store::entity::written_evolution::WrittenEvolution;
use andromeda_postgresql_temporal_store::{intent_application::GuardedApplication, recorder::TemporalRecorder};
use andromeda_temporal::append_intent::TemporalAppendIntent;
use sqlx::{Postgres, Transaction};
use std::collections::HashSet;

/// Record the live-branch intents of the commit `record` inline for every
/// Entity with no queued history, and queue those of the others, reporting
/// whether anything was queued. `established` holds the Temporal Evolutions
/// the commit's creates and updates wrote.
pub(crate) async fn apply(
    tx: &mut Transaction<'_, Postgres>,
    recorder: &TemporalRecorder,
    record: &WriteRecord,
    intents: Vec<TemporalAppendIntent>,
    established: Vec<WrittenEvolution>,
) -> Result<ConsequenceWrite, AttemptFailure> {
    let Confirmation { confirmed, withdrawn } = evolution_establishment::confirmation(&intents, established);
    evolution_establishment::withdraw(tx, &ContextTarget::Live, &withdrawn).await?;
    let standing: Vec<_> = confirmed
        .iter()
        .cloned() // clone: a queued intent of one of the Entities puts back the evolution written for it, which the withdrawal reads.
        .map(evolution_establishment::established)
        .collect();
    let application = recorder
        .record_intents_unless_queued_in_tx(tx, record, &intents, &standing)
        .await
        .map_err(|error| commit_refusal::history(error))?;
    match application {
        GuardedApplication::Recorded => Ok(ConsequenceWrite::Nothing),
        GuardedApplication::Queued | GuardedApplication::Unguardable => split_by_queue(tx, recorder, record, intents, confirmed).await,
    }
}

/// Read which Entities of `intents` have queued history, record the intents
/// of the others inline, with the evolutions of `confirmed` their history
/// establishes, and queue the rest behind the earlier intents, putting back
/// the evolution written for each of their Entities.
async fn split_by_queue(
    tx: &mut Transaction<'_, Postgres>,
    recorder: &TemporalRecorder,
    record: &WriteRecord,
    intents: Vec<TemporalAppendIntent>,
    confirmed: Vec<WrittenEvolution>,
) -> Result<ConsequenceWrite, AttemptFailure> {
    let entity_ids: Vec<&Identifier> = intents.iter().map(|intent| &intent.entity_id).collect();
    let queued = PostgresTemporalIntentStore::queued_entities_in_tx(tx, &entity_ids)
        .await
        .map_err(|error| AttemptFailure::Failed(commit_refusal::temporal(error)))?;
    let EntitySplit { inline, behind } = split_behind(intents, &queued);
    let (behind_evolutions, inline_evolutions): (Vec<WrittenEvolution>, Vec<WrittenEvolution>) =
        confirmed.into_iter().partition(|evolution| queued.contains(evolution.id()));
    evolution_establishment::withdraw(tx, &ContextTarget::Live, &behind_evolutions).await?;
    let established: Vec<_> = inline_evolutions.into_iter().map(evolution_establishment::established).collect();
    history::apply(recorder, tx, &ContextTarget::Live, record, &inline, &established).await?;
    Ok(deferred_history::apply(tx, recorder, record, &behind).await?)
}

/// One commit's intents split by whether their Entity has queued history,
/// each side in commit order.
struct EntitySplit {
    /// The intents of the Entities with no queued history.
    inline: Vec<TemporalAppendIntent>,
    /// The intents of the Entities with queued history.
    behind: Vec<TemporalAppendIntent>,
}

/// Split `intents` by whether their Entity is in `queued`, so every intent of
/// one Entity is on one side.
fn split_behind(intents: Vec<TemporalAppendIntent>, queued: &HashSet<Identifier>) -> EntitySplit {
    let (behind, inline) = intents.into_iter().partition(|intent| queued.contains(&intent.entity_id));
    EntitySplit { inline, behind }
}

#[cfg(test)]
mod tests {
    use crate::behind_queue::{EntitySplit, split_behind};
    use andromeda_context_commit::{write_ordinal::WriteOrdinal, write_record::WriteRecord};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_temporal::{append_intent::TemporalAppendIntent, write_purpose::TemporalWritePurpose};
    use chrono::{TimeZone, Utc};
    use pretty_assertions::assert_eq;
    use std::collections::HashSet;

    fn vehicle(index: u8) -> Identifier {
        format!("urn:ngsi-ld:Vehicle:{index}").parse().expect("a valid identifier")
    }

    /// The intent of `vehicle(index)` numbered from `base`.
    fn intent(index: u8, base: u32) -> TemporalAppendIntent {
        TemporalAppendIntent {
            record: WriteRecord::mint(Utc.timestamp_opt(1_700_000_000, 0).single().expect("a representable instant")),
            base_ordinal: WriteOrdinal::at(base),
            entity_id: vehicle(index),
            entity_types: Vec::new(),
            purpose: TemporalWritePurpose::Observation,
            entries: Vec::new(),
        }
    }

    /// The Entity and base ordinal of each of `intents`, in order.
    fn named(intents: Vec<TemporalAppendIntent>) -> Vec<(Identifier, u32)> {
        intents.into_iter().map(|intent| (intent.entity_id, intent.base_ordinal.get())).collect()
    }

    #[test]
    fn an_entity_with_queued_history_sends_every_intent_behind_it_in_order() {
        let intents = vec![intent(1, 0), intent(2, 3), intent(1, 5)];
        let EntitySplit { inline, behind } = split_behind(intents, &HashSet::from([vehicle(1)]));
        assert_eq!(named(inline), vec![(vehicle(2), 3)]);
        assert_eq!(named(behind), vec![(vehicle(1), 0), (vehicle(1), 5)]);
    }

    #[test]
    fn an_entity_without_queued_history_is_recorded_inline() {
        let intents = vec![intent(1, 0), intent(2, 3)];
        let EntitySplit { inline, behind } = split_behind(intents, &HashSet::from([vehicle(9)]));
        assert_eq!(named(inline), vec![(vehicle(1), 0), (vehicle(2), 3)]);
        assert_eq!(named(behind), Vec::new());
    }

    #[test]
    fn no_queued_entity_leaves_every_intent_inline() {
        let intents = vec![intent(1, 0), intent(1, 2)];
        let EntitySplit { inline, behind } = split_behind(intents, &HashSet::new());
        assert_eq!(named(inline), vec![(vehicle(1), 0), (vehicle(1), 2)]);
        assert_eq!(named(behind), Vec::new());
    }
}
