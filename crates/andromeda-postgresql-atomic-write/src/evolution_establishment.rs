//! Which Temporal Evolutions a commit's creates and updates establish beside
//! the current state they write, and confirming them against the history the
//! commit records in its own transaction.
//!
//! Clause 4.5.6 brings an Entity's Temporal Evolution into being with the
//! first history that states its types, and clause 4.8 moves its `modifiedAt`
//! with every later one. A commit holds one write per Entity, so when it
//! records its history inline, what that history makes of each evolution is
//! known before it is applied: the commit's instant and the types the write
//! states. The create minting the identity row, or the update writing it,
//! writes the evolution there in the same version of the row, the create with
//! its type memberships on both sides, and the history application is told
//! so: it writes the row no second time and lands only the memberships an
//! update left to it. Writing the row twice leaves a dead version of it in
//! the heap and in every index on it.
//!
//! The write has to decide before the commit knows where its history lands,
//! so it establishes the evolution only where its history is sure to state the
//! Entity's types ([`TemporalAppendIntent::surely_observes`]). An Entity
//! queued behind earlier history, or whose write interprets to no typed
//! intent, does not record inline, and the evolution its write wrote is put
//! back ([`confirm`]) before the history is placed.

use crate::{
    attempt_failure::AttemptFailure,
    commit_refusal::context_store,
    history_interpretation::{HistoryRecording, history_recording},
    history_mode::InlineRecording,
};
use andromeda_configuration::schema::temporal::core_write_history::CoreWriteHistory;
use andromeda_context_commit::{atomic_write::AtomicWrite, entity_mutation::EntityMutation};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_context_store::entity::{repo::EntityRepository, written_evolution::WrittenEvolution};
use andromeda_postgresql_temporal_store::intent_application::established_evolution::{EstablishedEvolution, EstablishedMemberships};
use andromeda_temporal::append_intent::TemporalAppendIntent;
use sqlx::{Postgres, Transaction};
use std::collections::HashSet;

/// The Entities of `writes` whose create or update establishes the Temporal
/// Evolution, when the commit may record its history inline: every insert
/// and update whose history is interpreted and sure to state the Entity's
/// types.
pub(crate) fn establishing(inline: InlineRecording, writes: &[AtomicWrite], core_write_history: CoreWriteHistory) -> HashSet<Identifier> {
    match inline {
        InlineRecording::Never => HashSet::new(),
        InlineRecording::Possible => writes
            .iter()
            .filter(|write| match write.entity {
                EntityMutation::Insert(_) | EntityMutation::Update(_) => {
                    history_recording(write, core_write_history) == HistoryRecording::Interpreted && TemporalAppendIntent::surely_observes(&write.history)
                }
                EntityMutation::Delete | EntityMutation::None => false,
            })
            .map(|write| Identifier::clone(&write.entity_id)) // clone: the set outlives the writes it was read from.
            .collect(),
    }
}

/// The evolutions the commit's entity writes wrote, split by whether an
/// intent of `inline` establishes them.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Confirmation {
    /// Those an inline intent stating types establishes.
    pub(crate) confirmed: Vec<WrittenEvolution>,
    /// The others, whose evolution comes from wherever their history lands.
    pub(crate) withdrawn: Vec<WrittenEvolution>,
}

/// Split `written` by whether an intent of `inline` states types for the
/// Entity: only such an intent establishes a Temporal Evolution.
pub(crate) fn confirmation(inline: &[TemporalAppendIntent], written: Vec<WrittenEvolution>) -> Confirmation {
    let typed: HashSet<&Identifier> = inline
        .iter()
        .filter(|intent| !intent.entity_types.is_empty())
        .map(|intent| &intent.entity_id)
        .collect();
    let (confirmed, withdrawn) = written.into_iter().partition(|evolution| typed.contains(evolution.id()));
    Confirmation { confirmed, withdrawn }
}

/// The evolutions of `written` an intent of `inline` establishes, as the
/// history application takes them, after putting back every other one in
/// `tx`.
///
/// # Errors
///
/// Returns [`AttemptFailure`] when the withdrawal fails.
pub(crate) async fn confirm(
    tx: &mut Transaction<'_, Postgres>,
    target: &ContextTarget,
    inline: &[TemporalAppendIntent],
    written: Vec<WrittenEvolution>,
) -> Result<Vec<EstablishedEvolution>, AttemptFailure> {
    let Confirmation { confirmed, withdrawn } = confirmation(inline, written);
    withdraw(tx, target, &withdrawn).await?;
    Ok(confirmed.into_iter().map(established).collect())
}

/// Put back in `tx` the evolutions of `withdrawn`, whose history does not
/// establish them in this commit.
///
/// # Errors
///
/// Returns [`AttemptFailure`] when the withdrawal fails.
pub(crate) async fn withdraw(tx: &mut Transaction<'_, Postgres>, target: &ContextTarget, withdrawn: &[WrittenEvolution]) -> Result<(), AttemptFailure> {
    EntityRepository::withdraw_written_evolutions_in_tx(tx, target, withdrawn)
        .await
        .map_err(|error| context_store(error))?;
    Ok(())
}

/// The evolution `written` as the history application takes it: what it held
/// before, and whether its write landed its memberships.
pub(crate) fn established(written: WrittenEvolution) -> EstablishedEvolution {
    match written {
        WrittenEvolution::Minted(id) => EstablishedEvolution {
            id,
            held_type_keys: None,
            memberships: EstablishedMemberships::Landed,
        },
        WrittenEvolution::Merged { id, held } => EstablishedEvolution {
            id,
            held_type_keys: held.map(|held| held.type_keys),
            memberships: EstablishedMemberships::Owed,
        },
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        evolution_establishment::{Confirmation, confirmation, established, establishing},
        history_mode::InlineRecording,
    };
    use andromeda_configuration::schema::temporal::core_write_history::CoreWriteHistory;
    use andromeda_context_commit::{
        atomic_write::AtomicWrite,
        entity_mutation::EntityMutation,
        entity_record::EntityRecord,
        history_record::{HistoryRecord, tombstone},
        write_ordinal::WriteOrdinal,
        write_record::WriteRecord,
    };
    use andromeda_ngsi_ld_entity::{document::EntityDocument, entity_state::EntityState};
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType, entity_type_name::EntityTypeName, identifier::Identifier};
    use andromeda_postgresql_context_store::entity::written_evolution::{HeldEvolution, WrittenEvolution};
    use andromeda_postgresql_stored_values::entity_type_name_key::EntityTypeNameKey;
    use andromeda_postgresql_temporal_store::intent_application::established_evolution::{EstablishedEvolution, EstablishedMemberships};
    use andromeda_temporal::{append_intent::TemporalAppendIntent, write_purpose::TemporalWritePurpose};
    use chrono::{TimeZone, Utc};
    use pretty_assertions::assert_eq;
    use sonic_rs::json;
    use std::{collections::HashSet, sync::Arc};

    fn vehicle(index: u8) -> Identifier {
        format!("urn:ngsi-ld:Vehicle:{index}").parse().expect("a valid identifier")
    }

    fn document(index: u8) -> Vec<u8> {
        sonic_rs::to_vec(&json!([{
            "@id": format!("urn:ngsi-ld:Vehicle:{index}"),
            "@type": ["https://example.com/Vehicle"],
            "https://example.com/speed": [{
                "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
                "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 1}]
            }]
        }]))
        .expect("the fixture serialises")
    }

    fn state(index: u8) -> Arc<EntityState> {
        Arc::new(EntityState::from_slice(&document(index)).expect("the fixture is an entity state"))
    }

    /// A Core create of `vehicle(index)` recording the state it created.
    fn create(index: u8) -> AtomicWrite {
        AtomicWrite::builder()
            .entity_id(Arc::new(vehicle(index)))
            .entity(EntityMutation::Insert(EntityRecord::from_state(state(index)).expect("a projection")))
            .history(vec![HistoryRecord::Observations(state(index))])
            .build()
    }

    /// A Temporal API create of `vehicle(index)`, recording the instances the
    /// client sent whatever Core writes record.
    fn temporal_create(index: u8) -> AtomicWrite {
        let instances = Arc::new(EntityDocument::from_slice(&document(index)).expect("the fixture is an entity document"));
        AtomicWrite::builder()
            .entity_id(Arc::new(vehicle(index)))
            .entity(EntityMutation::Insert(EntityRecord::from_state(state(index)).expect("a projection")))
            .history(vec![HistoryRecord::EvolutionInstances(instances)])
            .build()
    }

    fn update(index: u8) -> AtomicWrite {
        AtomicWrite::builder()
            .entity_id(Arc::new(vehicle(index)))
            .entity(EntityMutation::Update(EntityRecord::from_state(state(index)).expect("a projection")))
            .history(vec![HistoryRecord::Observations(state(index))])
            .build()
    }

    /// A Core removal of the `speed` Attribute of `vehicle(index)`: an update
    /// whose history only ends an instance.
    fn removal(index: u8) -> AtomicWrite {
        let speed = "https://example.com/speed".parse::<AttributeName>().expect("valid attribute name");
        AtomicWrite::builder()
            .entity_id(Arc::new(vehicle(index)))
            .entity(EntityMutation::Update(EntityRecord::from_state(state(index)).expect("a projection")))
            .history(vec![tombstone(&speed, None, AttributeType::Property)])
            .build()
    }

    fn intent(index: u8, types: Vec<EntityTypeName>) -> TemporalAppendIntent {
        TemporalAppendIntent {
            record: WriteRecord::mint(Utc.timestamp_opt(1_700_000_000, 0).single().expect("a representable instant")),
            base_ordinal: WriteOrdinal::at(0),
            entity_id: vehicle(index),
            entity_types: types,
            purpose: TemporalWritePurpose::Observation,
            entries: Vec::new(),
        }
    }

    fn vehicle_type() -> Vec<EntityTypeName> {
        vec!["https://example.com/Vehicle".parse().expect("a valid type name")]
    }

    #[test]
    fn a_commit_that_may_record_inline_establishes_the_evolution_of_its_creates_and_updates() {
        let writes = [
            create(1),
            update(2),
            create(3),
            AtomicWrite::builder().entity_id(Arc::new(vehicle(4))).entity(EntityMutation::Delete).build(),
        ];
        assert_eq!(
            establishing(InlineRecording::Possible, &writes, CoreWriteHistory::Recorded),
            HashSet::from([vehicle(1), vehicle(2), vehicle(3)])
        );
    }

    /// Clauses 4.5.7 and 4.5.8 record a removal as the end of an instance,
    /// and an intent of only endings states no type, so it neither creates
    /// nor moves the evolution.
    #[test]
    fn an_update_whose_history_ends_an_instance_establishes_nothing() {
        let writes = [removal(1)];
        assert_eq!(establishing(InlineRecording::Possible, &writes, CoreWriteHistory::Recorded), HashSet::new());
    }

    /// A respond-async commit queues its history, so the evolution comes from
    /// the drain.
    #[test]
    fn a_commit_that_never_records_inline_establishes_nothing() {
        let writes = [create(1)];
        assert_eq!(establishing(InlineRecording::Never, &writes, CoreWriteHistory::Recorded), HashSet::new());
    }

    /// A Core create records nothing when Core writes are not recorded, but a
    /// Temporal API create always records the instances it carries.
    #[test]
    fn unrecorded_core_writes_establish_only_the_temporal_creates() {
        let writes = [create(1), temporal_create(2)];
        assert_eq!(
            establishing(InlineRecording::Possible, &writes, CoreWriteHistory::NotRecorded),
            HashSet::from([vehicle(2)])
        );
    }

    fn merged(index: u8) -> WrittenEvolution {
        WrittenEvolution::Merged {
            id: vehicle(index),
            held: Some(HeldEvolution {
                modified_at: Utc.timestamp_opt(1_600_000_000, 0).single().expect("a representable instant"),
                type_keys: vec![EntityTypeNameKey::from(7)],
            }),
        }
    }

    #[test]
    fn an_evolution_stands_only_where_an_inline_intent_states_types() {
        let inline = [intent(1, vehicle_type()), intent(2, Vec::new()), intent(4, vehicle_type())];
        assert_eq!(
            confirmation(&inline, vec![WrittenEvolution::Minted(vehicle(1)), merged(2), merged(3), merged(4)]),
            Confirmation {
                confirmed: vec![WrittenEvolution::Minted(vehicle(1)), merged(4)],
                withdrawn: vec![merged(2), merged(3)],
            }
        );
    }

    /// An Entity queued behind earlier history has no inline intent at all.
    #[test]
    fn no_inline_intent_withdraws_every_established_evolution() {
        assert_eq!(
            confirmation(&[], vec![WrittenEvolution::Minted(vehicle(1)), merged(2)]),
            Confirmation {
                confirmed: Vec::new(),
                withdrawn: vec![WrittenEvolution::Minted(vehicle(1)), merged(2)],
            }
        );
    }

    /// A create landed every membership with the row, an update none; the
    /// application reads the types each held from what its write found.
    #[test]
    fn the_application_owes_the_memberships_an_update_left() {
        assert_eq!(
            established(WrittenEvolution::Minted(vehicle(1))),
            EstablishedEvolution {
                id: vehicle(1),
                held_type_keys: None,
                memberships: EstablishedMemberships::Landed,
            }
        );
        assert_eq!(
            established(merged(2)),
            EstablishedEvolution {
                id: vehicle(2),
                held_type_keys: Some(vec![EntityTypeNameKey::from(7)]),
                memberships: EstablishedMemberships::Owed,
            }
        );
        assert_eq!(
            established(WrittenEvolution::Merged { id: vehicle(3), held: None }),
            EstablishedEvolution {
                id: vehicle(3),
                held_type_keys: None,
                memberships: EstablishedMemberships::Owed,
            }
        );
    }
}
