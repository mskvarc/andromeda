//! Typed durable temporal append intents.

use crate::{
    entry_times::EntryTimes,
    error::TemporalError,
    instance_naming::InstanceNaming,
    intent_preparation::prepare,
    scope_entry_kind::ScopeEntryKind,
    scope_observation::ScopeObservation,
    write_purpose::TemporalWritePurpose,
};
use andromeda_context_commit::{history_record::HistoryRecord, write_id::WriteId, write_ordinal::WriteOrdinal, write_record::WriteRecord};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    attribute_type::AttributeType,
    entity_type_name::EntityTypeName,
    identifier::Identifier,
    instance_identity::InstanceIdentity,
};
use andromeda_ngsi_ld_model::temporal::TemporalHistoryRow;
use chrono::{DateTime, Utc};
use derive_more::Display;

/// Monotonic anchor-assigned order of committed intents within one tenant.
#[derive(Clone, Copy, Debug, Display, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[display("{_0}")]
pub struct TemporalIntentKey(i64);

impl TemporalIntentKey {
    /// Construct a positive key decoded from durable storage.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidTemporalIntentKey`] when `value` is not strictly
    /// positive: the queue numbers its commits from one, so zero or a negative
    /// value names no committed intent.
    pub const fn new(value: i64) -> Result<TemporalIntentKey, InvalidTemporalIntentKey> {
        if value > 0 {
            Ok(TemporalIntentKey(value))
        } else {
            Err(InvalidTemporalIntentKey)
        }
    }

    /// Return the persistence representation.
    #[must_use]
    pub const fn get(self) -> i64 {
        self.0
    }
}

/// A durable store contained a non-positive temporal intent key.
#[derive(Clone, Copy, Debug, thiserror::Error, PartialEq, Eq)]
#[error("temporal intent key must be positive")]
pub struct InvalidTemporalIntentKey;

/// Identity of one observation within an idempotent append intent.
///
/// This is the pair a persisted history row deduplicates on, so a replay of the
/// same write reproduces it exactly and collides with the rows the first attempt
/// stored instead of duplicating them.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TemporalObservationIdentity {
    /// The write whose temporal consequences the observation belongs to.
    pub write_id: WriteId,
    /// Zero-based position within the intent's ordered entries.
    pub ordinal: WriteOrdinal,
}

/// One typed entry in an ordered temporal append intent.
///
/// No entry carries an ingestion instant of its own: every consequence of one
/// accepted write shares the write's, which the intent holds once.
#[derive(Clone, Debug, PartialEq)]
pub enum TemporalAppendEntry {
    /// One instance the write adds to the evolution: an attribute
    /// observation, or a deletion a written Temporal Evolution states (clauses
    /// 4.5.7 and 4.5.8), which extends the evolution like an observation.
    Observation {
        /// Fully interpreted neutral history row.
        row: TemporalHistoryRow,
        /// Who gave the instance its `instanceId`, which decides whether the
        /// history can hold the instance already.
        naming: InstanceNaming,
    },
    /// End of one temporal attribute instance.
    Tombstone {
        /// Expanded attribute IRI.
        attribute_name: AttributeName,
        /// Multi-attribute discriminator, absent for the default instance.
        dataset_id: Option<Identifier>,
        /// Attribute family the ended instance belonged to.
        ///
        /// Clauses 4.5.7 and 4.5.8 render a deleted instance with the
        /// `urn:ngsi-ld:null` member of its own family, so the family is part of
        /// the deletion rather than something the sink re-derives from a
        /// catalogue a later type change could have overwritten.
        attribute_type: AttributeType,
        /// Stable deletion-marker instance identity.
        instance: InstanceIdentity,
    },
    /// One scope observation used by temporal scope selection.
    Scope {
        /// What the observation records about the entity's scope.
        observation: ScopeObservation,
        /// Whether the entry is an event or an assertion of the Scope in force.
        kind: ScopeEntryKind,
        /// When the scope was observed (clause 4.5.6: the reified temporal
        /// scope carries `observedAt`); absent when the client declared none.
        observed_at: Option<DateTime<Utc>>,
        /// The clause 4.8 times it is recorded with.
        times: EntryTimes,
    },
}

/// One anchor-committed idempotent temporal append command.
///
/// The intent is the unit the deferred queue holds and its drain applies,
/// so it owns the write identity and ingestion instant its rows are stored
/// under. Every entry shares them: they are consequences of one accepted write.
///
/// `base_ordinal` is the first ordinal this intent's entries occupy in its commit's
/// global consequence numbering. One commit's temporal consequences span every
/// landed entity, not just this one, so entries are numbered from `base_ordinal` rather
/// than from zero: that is what keeps two entities landed by the same commit
/// from ever numbering an entry with the same `(write_id, ordinal)` pair.
#[derive(Clone, Debug, PartialEq)]
pub struct TemporalAppendIntent {
    /// Identity and ingestion instant every entry of this intent is stored under.
    pub record: WriteRecord,
    /// First ordinal this intent's entries occupy in the commit's numbering.
    pub base_ordinal: WriteOrdinal,
    /// Entity whose temporal evolution receives the entries.
    pub entity_id: Identifier,
    /// Entity types the receiving Temporal Evolution is recorded under.
    ///
    /// Clause 4.5.6 makes the Temporal Evolution of an Entity "the Entity
    /// [...] as mandated by clause 4.5.1", so the evolution the entries extend
    /// carries the Entity's types and an intent that would bring one into being
    /// has to state them. They are the types of the Entity the write produced,
    /// not of the request fragment it was computed from: clauses 5.6.2.4,
    /// 5.6.3.4 and 5.6.17.4 each make `type` an optional Entity Fragment
    /// member, so a fragment names none while the Entity names several. Empty
    /// only when the write states no Entity at all, which is every deletion.
    pub entity_types: Vec<EntityTypeName>,
    /// What the write is for, which decides what an absent Temporal Evolution
    /// means for it.
    pub purpose: TemporalWritePurpose,
    /// Entries in semantic write order.
    pub entries: Vec<TemporalAppendEntry>,
}

impl TemporalAppendIntent {
    /// Interpret one landed atomic write's history consequences exactly once.
    ///
    /// `record` and `base_ordinal` come from the commit, not from this call: every
    /// entity a commit lands shares the commit's one write identity, and draws
    /// its entries' ordinals from the commit's single running counter.
    ///
    /// `entity_types` is what the write says the Entity is, which the history
    /// consequences alone cannot say: clauses 5.6.2.4, 5.6.3.4 and 5.6.17.4
    /// each take an Entity Fragment whose `type` is optional, so the observed
    /// payload of an ordinary attribute write names no type while the Entity it
    /// landed in names several.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Validation`] when a history record carries an
    /// instance a history row cannot record (one carrying no value of the
    /// shape its family requires, an `observedAt` outside the clause 4.6.3 UTC
    /// form, or a Property value written in a time form it does not satisfy),
    /// and [`TemporalError::Internal`] when an observed entity state does not
    /// read back as the document it encodes to.
    pub fn from_history(
        entity_id: &Identifier,
        entity_types: &[EntityTypeName],
        history: &[HistoryRecord],
        record: WriteRecord,
        base_ordinal: WriteOrdinal,
    ) -> Result<Option<TemporalAppendIntent>, TemporalError> {
        prepare(entity_id, entity_types, history, record, base_ordinal)
    }

    /// Whether `history` is sure to state the write's types and ends nothing: it
    /// holds a record, and none that is the end of an instance or of the Scope.
    ///
    /// The evolution of such a write can be written beside the current state
    /// before its history is applied. One that ends something beside what it
    /// observes states the types too, and leaves its evolution to the
    /// application.
    #[must_use]
    pub fn surely_observes(history: &[HistoryRecord]) -> bool {
        !history.is_empty()
            && history.iter().all(|record| match record {
                HistoryRecord::Tombstone(_) | HistoryRecord::ScopeRemoval => false,
                HistoryRecord::Observations(_) | HistoryRecord::EvolutionInstances(_) | HistoryRecord::CapturedInstances(..) => true,
            })
    }

    /// Iterate only attribute-history entries with their stable intent ordinals.
    pub fn history_entries(&self) -> impl Iterator<Item = (TemporalObservationIdentity, &TemporalAppendEntry)> {
        self.entries.iter().enumerate().filter_map(move |(position, entry)| {
            let ordinal = u32::try_from(position).ok().and_then(|delta| self.base_ordinal.advanced_by(delta).ok())?;
            match entry {
                TemporalAppendEntry::Observation { .. } | TemporalAppendEntry::Tombstone { .. } => Some((
                    TemporalObservationIdentity {
                        write_id: self.record.write_id(),
                        ordinal,
                    },
                    entry,
                )),
                TemporalAppendEntry::Scope { .. } => None,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        append_intent::{TemporalAppendEntry, TemporalAppendIntent, TemporalObservationIdentity},
        instance_naming::InstanceNaming,
        write_purpose::TemporalWritePurpose,
    };
    use andromeda_context_commit::{
        history_record::{HistoryRecord, tombstone},
        write_id::WriteId,
        write_ordinal::WriteOrdinal,
        write_record::WriteRecord,
    };
    use andromeda_ngsi_ld_entity::entity_state::EntityState;
    use andromeda_ngsi_ld_lexicon::{
        attribute_name::AttributeName,
        attribute_type::AttributeType,
        entity_type_name::EntityTypeName,
        identifier::Identifier,
        instance_identity::InstanceIdentity,
    };
    use andromeda_ngsi_ld_model::temporal::{TemporalValue, evolution_instance::EvolutionInstance};
    use andromeda_ngsi_ld_number::JsonNumber;
    use chrono::{TimeZone, Utc};
    use sonic_rs::json;
    use std::sync::Arc;

    const VEHICLE: &str = "https://uri.etsi.org/ngsi-ld/default-context/Vehicle";

    /// The clause 4.5.1 types a write states about the Entity it landed.
    fn vehicle_types() -> Vec<EntityTypeName> {
        vec![VEHICLE.parse::<EntityTypeName>().expect("valid entity type")]
    }

    /// The entity state an observation of `speed` = 42 records.
    fn speed_payload(entity_id: &Identifier) -> Arc<EntityState> {
        state(&json!([{
            "@id": entity_id,
            "@type": [VEHICLE],
            "https://example.com/speed": [{
                "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
                "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 42}]
            }]
        }]))
    }

    /// Decode a stored entity document.
    fn state(document: &sonic_rs::Value) -> Arc<EntityState> {
        Arc::new(EntityState::from_slice(&sonic_rs::to_vec(document).expect("JSON")).expect("a stored entity decodes"))
    }

    #[test]
    fn generated_observation_identity_is_stable_inside_the_intent() {
        let entity_id = "urn:ngsi-ld:Vehicle:1".parse::<Identifier>().expect("valid entity ID");
        let payload = speed_payload(&entity_id);
        let recorded_at = Utc.timestamp_opt(1_700_000_000, 0).single().expect("valid instant");
        let record = WriteRecord::restored(WriteId::mint(), recorded_at);
        let intent = TemporalAppendIntent::from_history(
            &entity_id,
            &vehicle_types(),
            &[HistoryRecord::Observations(payload)],
            record,
            WriteOrdinal::at(0),
        )
        .expect("valid history")
        .expect("non-empty intent");
        let TemporalAppendEntry::Observation { row, naming } = &intent.entries[0] else {
            return;
        };
        pretty_assertions::assert_eq!(
            row.value,
            TemporalValue::Number {
                number: JsonNumber::from(42),
                datatype: None
            }
        );
        pretty_assertions::assert_eq!(intent.record.recorded_at(), recorded_at);
        pretty_assertions::assert_eq!(row.recorded_at, recorded_at);
        assert!(matches!(row.instance, EvolutionInstance::Attribute(InstanceIdentity::Generated(_))));
        pretty_assertions::assert_eq!(*naming, InstanceNaming::Minted);
    }

    /// Clause 4.5.6 makes the Temporal Evolution "the Entity [...] as mandated
    /// by clause 4.5.1", so the intent records the types the write states about
    /// the Entity. The observed payload here is an Entity Fragment carrying one
    /// attribute and, as clauses 5.6.2.4, 5.6.3.4 and 5.6.17.4 all permit, no
    /// `type` at all: reading the types off it would say the Entity has none.
    #[test]
    fn an_intent_carries_the_entity_types_the_write_stated_not_the_fragments() {
        let entity_id = "urn:ngsi-ld:Vehicle:1".parse::<Identifier>().expect("valid entity ID");
        let payload = speed_payload(&entity_id);
        let recorded_at = Utc.timestamp_opt(1_700_000_000, 0).single().expect("valid instant");
        let record = WriteRecord::restored(WriteId::mint(), recorded_at);
        let intent = TemporalAppendIntent::from_history(
            &entity_id,
            &vehicle_types(),
            &[HistoryRecord::Observations(payload)],
            record,
            WriteOrdinal::at(0),
        )
        .expect("valid history")
        .expect("non-empty intent");
        pretty_assertions::assert_eq!(intent.entity_types, vehicle_types());
        pretty_assertions::assert_eq!(intent.purpose, TemporalWritePurpose::Observation);
    }

    /// Clause 5.6.16 lets a client delete the Temporal Evolution of an Entity
    /// while clause 5.6.6 deletes current state, each on its own, so the
    /// deletion an Entity delete records can meet an Entity that no longer has
    /// an evolution. An intent that only ends instances says so, and nothing
    /// below it has any other way to tell.
    #[test]
    fn an_intent_of_only_tombstones_is_a_deletion() {
        let entity_id = "urn:ngsi-ld:Vehicle:1".parse::<Identifier>().expect("valid entity ID");
        let speed = "https://example.com/speed".parse::<AttributeName>().expect("valid attribute name");
        let colour = "https://example.com/colour".parse::<AttributeName>().expect("valid attribute name");
        let recorded_at = Utc.timestamp_opt(1_700_000_000, 0).single().expect("valid instant");
        let history = [
            tombstone(&colour, None, AttributeType::Property),
            tombstone(&speed, None, AttributeType::Property),
        ];
        let intent = TemporalAppendIntent::from_history(
            &entity_id,
            &[],
            &history,
            WriteRecord::restored(WriteId::mint(), recorded_at),
            WriteOrdinal::at(0),
        )
        .expect("valid history")
        .expect("the tombstones produce an intent");
        pretty_assertions::assert_eq!(intent.purpose, TemporalWritePurpose::Deletion);
    }

    /// A write that observes anything extends the evolution, so it needs one:
    /// clause 4.5.1 makes at least one Entity type part of what an Entity is,
    /// and an observation stating none cannot bring an evolution into being.
    #[test]
    fn an_intent_carrying_an_observation_is_an_observation_even_beside_a_tombstone() {
        let entity_id = "urn:ngsi-ld:Vehicle:1".parse::<Identifier>().expect("valid entity ID");
        let colour = "https://example.com/colour".parse::<AttributeName>().expect("valid attribute name");
        let recorded_at = Utc.timestamp_opt(1_700_000_000, 0).single().expect("valid instant");
        let history = [
            HistoryRecord::Observations(speed_payload(&entity_id)),
            tombstone(&colour, None, AttributeType::Property),
        ];
        let intent = TemporalAppendIntent::from_history(
            &entity_id,
            &vehicle_types(),
            &history,
            WriteRecord::restored(WriteId::mint(), recorded_at),
            WriteOrdinal::at(0),
        )
        .expect("valid history")
        .expect("the payload produces an intent");
        pretty_assertions::assert_eq!(intent.purpose, TemporalWritePurpose::Observation);
    }

    /// Clause 4.5.1 requires only `id` and `type` of an Entity, so a create
    /// that carries no Attribute observes one all the same and clause 4.5.6
    /// still gives it a Temporal Evolution. A deletion with nothing to end
    /// produces no history consequence and so no intent, which is what leaves
    /// an entry-less intent unambiguously an observation.
    #[test]
    fn an_intent_with_no_entries_at_all_is_an_observation() {
        let entity_id = "urn:ngsi-ld:Vehicle:1".parse::<Identifier>().expect("valid entity ID");
        let recorded_at = Utc.timestamp_opt(1_700_000_000, 0).single().expect("valid instant");
        let attributeless = state(&json!([{"@id": entity_id, "@type": [VEHICLE]}]));
        let intent = TemporalAppendIntent::from_history(
            &entity_id,
            &vehicle_types(),
            &[HistoryRecord::Observations(attributeless)],
            WriteRecord::restored(WriteId::mint(), recorded_at),
            WriteOrdinal::at(0),
        )
        .expect("valid history")
        .expect("an observation produces an intent even with nothing to record");
        pretty_assertions::assert_eq!(intent.entries, Vec::new());
        pretty_assertions::assert_eq!(intent.purpose, TemporalWritePurpose::Observation);
    }

    /// Clause 4.18 ends a Scope "from the time it has been set", so its removal
    /// has nothing to end in an evolution that is not there, exactly as the end
    /// of an instance has not: alone, beside a tombstone, and whatever types the
    /// write states. A write that observes the Entity too extends the evolution.
    #[test]
    fn the_removal_of_a_scope_is_a_deletion_unless_the_write_observes() {
        let entity_id = "urn:ngsi-ld:Vehicle:1".parse::<Identifier>().expect("valid entity ID");
        let colour = "https://example.com/colour".parse::<AttributeName>().expect("valid attribute name");
        let recorded_at = Utc.timestamp_opt(1_700_000_000, 0).single().expect("valid instant");
        let attributeless = state(&json!([{"@id": entity_id, "@type": [VEHICLE]}]));
        for (history, purpose) in [
            (vec![HistoryRecord::ScopeRemoval], TemporalWritePurpose::Deletion),
            (
                vec![tombstone(&colour, None, AttributeType::Property), HistoryRecord::ScopeRemoval],
                TemporalWritePurpose::Deletion,
            ),
            (
                vec![HistoryRecord::Observations(attributeless), HistoryRecord::ScopeRemoval],
                TemporalWritePurpose::Observation,
            ),
        ] {
            let intent = TemporalAppendIntent::from_history(
                &entity_id,
                &vehicle_types(),
                &history,
                WriteRecord::restored(WriteId::mint(), recorded_at),
                WriteOrdinal::at(0),
            )
            .expect("valid history")
            .expect("a history prepares an intent");
            pretty_assertions::assert_eq!(intent.purpose, purpose, "{history:?}");
        }
    }

    /// Clause 4.5.6 represents the Scope of a Temporal Evolution as a temporal
    /// Property of its own, so a Scope the write observes extends the evolution
    /// exactly as an attribute observation does.
    #[test]
    fn an_intent_observing_only_a_scope_is_an_observation() {
        let entity_id = "urn:ngsi-ld:Vehicle:1".parse::<Identifier>().expect("valid entity ID");
        let recorded_at = Utc.timestamp_opt(1_700_000_000, 0).single().expect("valid instant");
        let scoped = state(&json!([{
            "@id": entity_id,
            "@type": [VEHICLE],
            "https://uri.etsi.org/ngsi-ld/scope": [{"@value": "/Madrid"}]
        }]));
        let intent = TemporalAppendIntent::from_history(
            &entity_id,
            &vehicle_types(),
            &[HistoryRecord::Observations(scoped)],
            WriteRecord::restored(WriteId::mint(), recorded_at),
            WriteOrdinal::at(0),
        )
        .expect("valid history")
        .expect("a Scope prepares an intent");
        pretty_assertions::assert_eq!(intent.entries.len(), 1);
        pretty_assertions::assert_eq!(intent.purpose, TemporalWritePurpose::Observation);
    }

    #[test]
    fn a_history_ending_no_instance_is_sure_to_prepare_an_observation() {
        let entity_id = "urn:ngsi-ld:Vehicle:1".parse::<Identifier>().expect("valid entity ID");
        let recorded_at = Utc.timestamp_opt(1_700_000_000, 0).single().expect("valid instant");
        let attributeless = state(&json!([{"@id": entity_id, "@type": [VEHICLE]}]));
        for history in [
            vec![HistoryRecord::Observations(speed_payload(&entity_id))],
            vec![HistoryRecord::Observations(attributeless)],
        ] {
            assert!(TemporalAppendIntent::surely_observes(&history), "{history:?}");
            let intent = TemporalAppendIntent::from_history(
                &entity_id,
                &vehicle_types(),
                &history,
                WriteRecord::restored(WriteId::mint(), recorded_at),
                WriteOrdinal::at(0),
            )
            .expect("valid history")
            .expect("a history prepares an intent");
            pretty_assertions::assert_eq!(intent.purpose, TemporalWritePurpose::Observation);
        }
    }

    /// The answer is false for a history that ends something, even where it
    /// observes beside it.
    #[test]
    fn a_history_ending_an_instance_or_holding_nothing_is_not_sure_to_observe() {
        let entity_id = "urn:ngsi-ld:Vehicle:1".parse::<Identifier>().expect("valid entity ID");
        let colour = "https://example.com/colour".parse::<AttributeName>().expect("valid attribute name");
        for history in [
            vec![tombstone(&colour, None, AttributeType::Property)],
            vec![
                HistoryRecord::Observations(speed_payload(&entity_id)),
                tombstone(&colour, None, AttributeType::Property),
            ],
            vec![HistoryRecord::Observations(speed_payload(&entity_id)), HistoryRecord::ScopeRemoval],
            Vec::new(),
        ] {
            assert!(!TemporalAppendIntent::surely_observes(&history), "{history:?}");
        }
    }

    /// The commit that produced this intent may have landed other entities
    /// first, so their entries already consumed the low ordinals; this
    /// intent's own entries must be numbered starting from the base it was
    /// handed rather than from zero.
    #[test]
    fn history_entries_number_from_the_intents_base_rather_than_zero() {
        let entity_id = "urn:ngsi-ld:Vehicle:1".parse::<Identifier>().expect("valid entity ID");
        let payload = speed_payload(&entity_id);
        let recorded_at = Utc.timestamp_opt(1_700_000_000, 0).single().expect("valid instant");
        let record = WriteRecord::restored(WriteId::mint(), recorded_at);
        let base = WriteOrdinal::at(5);
        let intent = TemporalAppendIntent::from_history(&entity_id, &vehicle_types(), &[HistoryRecord::Observations(payload)], record, base)
            .expect("valid history")
            .expect("non-empty intent");
        let (identity, _entry) = intent.history_entries().next().expect("one history entry");
        pretty_assertions::assert_eq!(
            identity,
            TemporalObservationIdentity {
                write_id: record.write_id(),
                ordinal: WriteOrdinal::at(5),
            }
        );
    }
}
