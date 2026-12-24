//! Preparing the durable intent the history consequences of one write record.

use crate::{
    append_intent::{TemporalAppendEntry, TemporalAppendIntent},
    entry_times::EntryTimes,
    error::TemporalError,
    instance_naming::InstanceNaming,
    observed_instance::{ObservedInstance, declared_observed_at},
    reified_scope::scope_observations,
    scope_entry_kind::ScopeEntryKind,
    scope_observation::ScopeObservation,
    write_purpose::TemporalWritePurpose,
    written_instance::{DeletedInstance, WrittenInstance},
};
use andromeda_context_commit::{
    history_record::HistoryRecord,
    submission_refusal::{RepeatedInstanceId, SubmissionRefusal},
    write_ordinal::WriteOrdinal,
    write_record::WriteRecord,
};
use andromeda_ngsi_ld_entity::{
    document::{EntityDocument, attribute_member::AttributeMember, instance_document::InstanceDocument, slot::Slot},
    history::current_state_fold::EvolutionOrigin,
    refusal::EntityRefusal,
};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    capture_mark::{CaptureMark, HolderSet},
    entity_type_name::EntityTypeName,
    identifier::Identifier,
    instance_identity::InstanceIdentity,
};
use andromeda_ngsi_ld_model::temporal::{StreamExtent, TemporalHistoryRow, TemporalValue, evolution_instance::EvolutionInstance};
use chrono::{DateTime, Utc};
use std::{borrow::Cow, collections::HashSet};

/// How the document of one record is entered.
#[derive(Clone, Copy)]
struct DocumentEntry {
    /// The instant the write was accepted at.
    recorded_at: DateTime<Utc>,
    /// Whose clause 4.8 times its instances take.
    origin: EvolutionOrigin,
    /// The kind of a non-reified `scope` it states.
    stated: ScopeEntryKind,
    /// The mark of the identifiers a capture gives the instances no holder
    /// named; `None` for a write, whose unnamed instances get an ordinary one.
    mark: Option<CaptureMark>,
}

/// Prepare one typed intent from the history consequences of an atomic write.
///
/// `record` and `base_ordinal` are the commit's, not minted here: every entity a
/// commit lands shares the commit's single write identity, and this intent's
/// entries are numbered starting at `base_ordinal` in the commit's one running
/// ordinal counter rather than each entity restarting its own count at zero.
///
/// `entity_types` is likewise the write's, not the history's: clause 4.5.6
/// makes the Temporal Evolution "the Entity [...] as mandated by clause 4.5.1",
/// and the observed payload of an ordinary attribute write is an Entity
/// Fragment whose `type` clauses 5.6.2.4, 5.6.3.4 and 5.6.17.4 leave optional.
pub(crate) fn prepare(
    entity_id: &Identifier,
    entity_types: &[EntityTypeName],
    history: &[HistoryRecord],
    record: WriteRecord,
    base_ordinal: WriteOrdinal,
) -> Result<Option<TemporalAppendIntent>, TemporalError> {
    if history.is_empty() {
        return Ok(None);
    }
    let recorded_at = record.recorded_at();
    let mut entries = Vec::new();
    for consequence in history {
        match consequence {
            HistoryRecord::Observations(state) => {
                // History rows own what they record, so the observed state is
                // read as the written document whose instances they take over,
                // the one form every observation is read in. A Core write's
                // observation carries a Scope only when the write changed it.
                let entered = DocumentEntry {
                    recorded_at,
                    origin: EvolutionOrigin::Written,
                    stated: ScopeEntryKind::Event,
                    mark: None,
                };
                append_document_entries(Cow::Owned(EntityDocument::from(state.as_ref())), entered, &mut entries)?;
            }
            // The write keeps its shared document, so the entries copy out of
            // it only the instances they record.
            HistoryRecord::EvolutionInstances(document) => {
                let entered = DocumentEntry {
                    recorded_at,
                    origin: EvolutionOrigin::Written,
                    stated: ScopeEntryKind::Assertion,
                    mark: None,
                };
                append_document_entries(Cow::Borrowed(document.as_ref()), entered, &mut entries)?;
            }
            HistoryRecord::CapturedInstances(document, mark) => {
                let entered = DocumentEntry {
                    recorded_at,
                    origin: EvolutionOrigin::Captured,
                    stated: ScopeEntryKind::Assertion,
                    mark: Some(*mark),
                };
                append_document_entries(Cow::Borrowed(document.as_ref()), entered, &mut entries)?;
            }
            HistoryRecord::Tombstone(removed) => entries.push(TemporalAppendEntry::Tombstone {
                attribute_name: removed.key.attr.clone(),
                dataset_id: removed.key.dataset_id.clone(),
                attribute_type: removed.attribute_type,
                instance: InstanceIdentity::generate(),
            }),
            // Clause 4.18 ends a Scope's validity when it is "explicitly
            // removed by an update or delete operation", and the write that
            // removed it declared no instant of its own, so the removal is
            // dated at the write, which is also what clause 4.5.6 asks of a
            // Scope changed through the Core API, "the observedAt sub-Property
            // should be set as a copy of the modifiedAt sub-Property".
            HistoryRecord::ScopeRemoval => entries.push(scope_entry(
                ScopeObservation::Deleted,
                ScopeEntryKind::Event,
                recorded_at,
                EntryTimes::at(recorded_at),
            )),
        }
    }
    refuse_repeated_instance_ids(&entries)?;
    Ok(Some(TemporalAppendIntent {
        record,
        base_ordinal,
        entity_id: entity_id.clone(),
        entity_types: entity_types.to_vec(),
        purpose: TemporalWritePurpose::of(history),
        entries,
    }))
}

/// Append the attribute and scope entries of one observed document, entered as
/// `entered` says.
///
/// The non-reified `scope` carries no instant of its own and is dated at the
/// write. Its NGSI-LD Null removes the Scope (clause 4.18), which is an event
/// whatever the Scope stated; a reified scope instance is an event dated by
/// its own `observedAt`.
///
/// A document the entries own gives its instances up to them; out of a shared
/// one, each attribute instance is copied as it is read, and a reified scope
/// instance is read where it lies.
fn append_document_entries(document: Cow<'_, EntityDocument>, entered: DocumentEntry, entries: &mut Vec<TemporalAppendEntry>) -> Result<(), TemporalError> {
    let DocumentEntry { recorded_at, stated, .. } = entered;
    let times = EntryTimes::at(recorded_at);
    match document.scope() {
        Some(Slot::Set(scopes)) => entries.extend(
            scopes
                .as_slice()
                .iter()
                .map(|path| scope_entry(ScopeObservation::Path(path.clone()), stated, recorded_at, times)),
        ),
        Some(Slot::Remove) => entries.push(scope_entry(ScopeObservation::Deleted, ScopeEntryKind::Event, recorded_at, times)),
        None => {}
    }
    match document {
        Cow::Owned(document) => {
            for (attribute_name, member) in document.into_parts().attributes {
                let AttributeMember::Instances(instances) = member else {
                    continue;
                };
                append_member_entries(&attribute_name, instances.into_iter().map(Cow::Owned), entered, entries)?;
            }
        }
        Cow::Borrowed(document) => {
            for (attribute_name, member) in document.attributes() {
                append_member_entries(attribute_name, member.instances().iter().map(Cow::Borrowed), entered, entries)?;
            }
        }
    }
    Ok(())
}

/// Append the entries the written instances of `attribute_name` record: the
/// Scope events of a reified scope, or one observation or deletion per
/// attribute instance.
fn append_member_entries<'d>(
    attribute_name: &AttributeName,
    instances: impl Iterator<Item = Cow<'d, InstanceDocument>>,
    entered: DocumentEntry,
    entries: &mut Vec<TemporalAppendEntry>,
) -> Result<(), TemporalError> {
    if attribute_name.is_scope() {
        for instance in instances {
            append_reified_scope(&instance, entered, entries)?;
        }
        return Ok(());
    }
    let DocumentEntry { recorded_at, origin, .. } = entered;
    for instance in instances {
        let times = EntryTimes::of(&instance, origin, recorded_at);
        let ended = EntryTimes::of_deletion(&instance, origin, recorded_at);
        match WrittenInstance::read(instance.into_owned())? {
            Some(WrittenInstance::Observation(observed)) => entries.push(observation_entry(attribute_name, observed, entered, times)),
            Some(WrittenInstance::Deletion(deleted)) => entries.push(deletion_entry(attribute_name, deleted, entered, ended)),
            None => {}
        }
    }
    Ok(())
}

/// The entry one observed attribute instance records with `times`: a newly
/// appended instance is created and last modified at the instant the write was
/// accepted, and a captured one when its holder says.
fn observation_entry(attribute_name: &AttributeName, observed: ObservedInstance, entered: DocumentEntry, times: EntryTimes) -> TemporalAppendEntry {
    let DocumentEntry { recorded_at, mark, .. } = entered;
    let ObservedInstance {
        attribute_type,
        dataset_id,
        value,
        observed_at,
        instance_id,
        metadata,
    } = observed;
    let (instance, naming) = added_instance(instance_id, mark);
    TemporalAppendEntry::Observation {
        row: TemporalHistoryRow {
            attribute_name: attribute_name.clone(),
            attribute_type,
            dataset_id,
            value,
            // An `observedAt` the client did not declare stays absent: clause
            // 5.2.21 makes it a Temporal Property of the observation, so
            // substituting the write clock would invent one.
            observed_at,
            recorded_at,
            created_at: times.created_at,
            modified_at: times.modified_at,
            instance,
            metadata,
            stream_extent: StreamExtent::Whole,
        },
        naming,
    }
}

/// The entry one deletion a written Temporal Evolution states records.
///
/// The deletion is an instance the write adds to the evolution, so it is
/// entered as one and the write that states it brings the evolution into
/// being like any other (clause 5.6.11.4). Clause 4.8 has the broker generate
/// `deletedAt`, so the deletion is recorded at the instant the write was
/// accepted, and the `observedAt` the client declared places it on that axis.
/// Like the end of an instance a Core write deleted, it carries no `createdAt`
/// or `modifiedAt` and no metadata: clauses 4.5.7 and 4.5.8 render it as the
/// Null member of its family beside `deletedAt`. A captured deletion has the
/// `times` it was answered with.
fn deletion_entry(attribute_name: &AttributeName, deleted: DeletedInstance, entered: DocumentEntry, times: EntryTimes) -> TemporalAppendEntry {
    let DocumentEntry { recorded_at, mark, .. } = entered;
    let DeletedInstance {
        attribute_type,
        dataset_id,
        observed_at,
        instance_id,
    } = deleted;
    let (instance, naming) = added_instance(instance_id, mark);
    TemporalAppendEntry::Observation {
        row: TemporalHistoryRow {
            attribute_name: attribute_name.clone(),
            attribute_type,
            dataset_id,
            value: TemporalValue::Tombstone { deleted_at: times.deleted_at },
            observed_at,
            recorded_at,
            created_at: times.created_at,
            modified_at: times.modified_at,
            instance,
            metadata: None,
            stream_extent: StreamExtent::Whole,
        },
        naming,
    }
}

/// The identity an instance the write adds is recorded under, and who gave
/// it: the `instanceId` the write names, else one minted for the instance, of
/// `mark` where a capture adds it.
fn added_instance(instance_id: Option<Identifier>, mark: Option<CaptureMark>) -> (EvolutionInstance, InstanceNaming) {
    let (identity, naming) = match instance_id {
        Some(identifier) => (InstanceIdentity::from_identifier(identifier), InstanceNaming::Supplied),
        None => (
            mark.map_or_else(InstanceIdentity::generate, |mark| mark.mint(HolderSet::default())),
            InstanceNaming::Minted,
        ),
    };
    (EvolutionInstance::Attribute(identity), naming)
}

/// Refuse entries giving one `instanceId` to two instances of one attribute.
///
/// Clause 4.5.7 makes an `instanceId` name one instance of an attribute, across
/// its `datasetId`s. Only a Temporal API write keeps the identifier a client
/// gave (a Core API write ignores it, clause 5.2.5), so only its entries can
/// repeat one. Refusing the repeat here names the write it came from, which
/// the instance claims the history store stakes cannot: they meet it inside a
/// statement every write of the commit shares.
///
/// # Errors
///
/// Returns [`SubmissionRefusal::RepeatedInstanceId`] for the first identifier
/// an attribute's instances repeat.
fn refuse_repeated_instance_ids(entries: &[TemporalAppendEntry]) -> Result<(), TemporalError> {
    let mut seen = HashSet::new();
    let repeated = entries
        .iter()
        .filter_map(|entry| match entry {
            TemporalAppendEntry::Observation { row, .. } => match &row.instance {
                EvolutionInstance::Attribute(instance) => Some((&row.attribute_name, instance)),
                EvolutionInstance::Scope => None,
            },
            TemporalAppendEntry::Tombstone { .. } | TemporalAppendEntry::Scope { .. } => None,
        })
        .find(|named| !seen.insert(*named));
    match repeated {
        Some((attribute, instance)) => Err(SubmissionRefusal::RepeatedInstanceId(Box::new(RepeatedInstanceId {
            attribute: attribute.clone(), // clone: the refusal outlives the borrowed entries it names.
            instance: instance.clone(),
        }))
        .into()),
        None => Ok(()),
    }
}

/// One scope entry, observed at `observed_at` and recorded with `times`.
const fn scope_entry(observation: ScopeObservation, kind: ScopeEntryKind, observed_at: DateTime<Utc>, times: EntryTimes) -> TemporalAppendEntry {
    TemporalAppendEntry::Scope {
        observation,
        kind,
        observed_at: Some(observed_at),
        times,
    }
}

/// Append the scope entries one reified scope instance records.
///
/// Clause 4.5.6 represents the Scope of a Temporal Evolution as "a temporal
/// representation of a Property", whose `value` holds the paths and whose
/// `observedAt` dates them; one the client did not date is dated at the write. A
/// removal a holder answers without one took effect when the Scope was deleted
/// (clause 4.18).
/// An instance carrying a member beyond the four Temporal Properties clause
/// 4.5.6 gives a reified Scope is refused, as it is on the client's write.
fn append_reified_scope(instance: &InstanceDocument, entered: DocumentEntry, entries: &mut Vec<TemporalAppendEntry>) -> Result<(), TemporalError> {
    let DocumentEntry { recorded_at, origin, .. } = entered;
    let times = EntryTimes::of(instance, origin, recorded_at);
    let observations = scope_observations(instance).map_err(|refusal| TemporalError::from(EntityRefusal::Scope(refusal)))?;
    let took_effect = if observations.contains(&ScopeObservation::Deleted) {
        times.deleted_at
    } else {
        recorded_at
    };
    let observed_at = declared_observed_at(instance.observed_at()).unwrap_or(took_effect);
    entries.extend(
        observations
            .into_iter()
            .map(|observation| scope_entry(observation, ScopeEntryKind::Event, observed_at, times)),
    );
    Ok(())
}

#[cfg(test)]
mod tests;
