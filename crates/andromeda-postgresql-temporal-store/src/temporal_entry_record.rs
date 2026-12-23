//! One temporal append intent as the `temporal_intent` composite a commit
//! enqueues it as, and each of its entries as the `temporal_entry` it waits in.
//!
//! An entry holds exactly the columns its history row will hold: the value in
//! the field its value kind is placed in, the metadata as [`HistoryMembers`]
//! stores it, every name as its dictionary key. Applying an intent therefore
//! moves its entries into history in SQL, and nothing is read back into the
//! broker on the way.
//!
//! One field says more than its column will: `verbatim_instance_id` holds every
//! `instanceId` the write supplied, one in the form the broker mints beside the
//! UUID its row holds alone. An entry without it is an instance the broker named
//! itself, which no history holds, so an application neither looks it up nor
//! claims its identifier.

use crate::{
    attribute_history_value::AttributeHistoryValue,
    error::TemporalStoreError,
    history_members::{HistoryMembers, mention},
    history_value_columns::HistoryValueColumns,
    scope_history_value::ScopeHistoryValue,
    semantic_time_axes::SemanticTimeAxes,
    temporal_entry_record::{
        entry_fields::{Grain, MemberColumns, attribute_record, record},
        entry_needs::meets,
    },
    temporal_store_invariant::TemporalStoreInvariant,
};
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, instance_identity::RenderedInstanceId};
use andromeda_ngsi_ld_model::temporal::{TemporalHistoryRow, TemporalValue, evolution_instance::EvolutionInstance};
use andromeda_postgresql_attribute_instance::{
    name_keys::{MentionedNames, NameKeys},
    stored_number::StoredNumber,
    sub_attribute::{EwkbGeometry, SubAttributeRecord},
};
use andromeda_postgresql_json::raw_json_column::RawJsonColumn;
use andromeda_postgresql_stored_values::{
    attribute_kind_code::stored_attribute_kind,
    entity_type_name_key::EntityTypeNameKey,
    stored_scope_path::StoredScopePath,
    temporal_entry_kind::TemporalEntryKind,
    temporal_intent_reach::TemporalIntentReach,
};
use andromeda_temporal::{
    append_intent::{TemporalAppendEntry, TemporalAppendIntent},
    instance_naming::InstanceNaming,
    scope_observation::ScopeObservation,
    write_purpose::TemporalWritePurpose,
};
use chrono::{DateTime, Utc};
use uuid::Uuid;

/// The `temporal_entry` composite, field for field in declaration order.
#[derive(Debug, sqlx::Type)]
#[sqlx(type_name = "temporal_entry")]
pub struct TemporalEntryRecord {
    /// `entry_kind`.
    pub entry_kind: i16,
    /// `attribute_name_key`, NULL for a Scope entry.
    pub attribute_name_key: Option<i32>,
    /// `dataset_key`, the grain key of the attribute's `datasetId`, NULL for a
    /// Scope entry.
    pub dataset_key: Option<String>,
    /// `attribute_kind`, NULL for a Scope entry.
    pub attribute_kind: Option<i16>,
    /// `value_kind`, the `scope_history` code for a Scope entry.
    pub value_kind: i16,
    /// `observed_at`.
    pub observed_at: Option<DateTime<Utc>>,
    /// `created_at`.
    pub created_at: Option<DateTime<Utc>>,
    /// `modified_at`.
    pub modified_at: Option<DateTime<Utc>>,
    /// `deleted_at`.
    pub deleted_at: Option<DateTime<Utc>>,
    /// `value_date_time`.
    pub value_date_time: Option<DateTime<Utc>>,
    /// `expires_at`.
    pub expires_at: Option<DateTime<Utc>>,
    /// `generated_instance_id`, the UUID of an `instanceId` in the form the
    /// broker mints, whoever gave it.
    pub generated_instance_id: Option<Uuid>,
    /// `value_type_key`.
    pub value_type_key: Option<i32>,
    /// `value_datatype_key`, the key of the `@type` a typed scalar declares.
    pub value_datatype_key: Option<i32>,
    /// `unit_code_id`.
    pub unit_code_id: Option<i16>,
    /// `value_boolean`.
    pub value_boolean: Option<bool>,
    /// `verbatim_instance_id`, the `instanceId` the write supplied, in either
    /// form; NULL when the broker minted it.
    pub verbatim_instance_id: Option<String>,
    /// `value_number`.
    pub value_number: Option<StoredNumber>,
    /// `value_string`.
    pub value_string: Option<String>,
    /// `value_language`, the `@language` of a language-tagged string.
    pub value_language: Option<String>,
    /// `value_geometry`.
    pub value_geometry: Option<EwkbGeometry>,
    /// `value_geometry_reach`, the great-circle reach of `value_geometry`
    /// where it bows past the planar bounding box.
    pub value_geometry_reach: Option<EwkbGeometry>,
    /// `value_geometry_members`.
    pub value_geometry_members: Option<RawJsonColumn>,
    /// `value_object`.
    pub value_object: Option<RawJsonColumn>,
    /// `value_uri`.
    pub value_uri: Option<String>,
    /// `object_type_keys`, NULL when the list is empty.
    pub object_type_keys: Option<Vec<i32>>,
    /// `sub_attributes`, NULL when the instance has none.
    pub sub_attributes: Option<Vec<SubAttributeRecord>>,
    /// `scope_path`, the `ltree` label path of a Scope entry.
    pub scope_path: Option<String>,
    /// `verbatim_scope_path`, the Scope as written.
    pub verbatim_scope_path: Option<String>,
}

/// The `temporal_intent` composite, field for field in declaration order.
#[derive(Debug, sqlx::Type)]
#[sqlx(type_name = "temporal_intent")]
pub struct TemporalIntentRecord {
    /// `entity_id`.
    pub entity_id: String,
    /// `entity_type_name_keys`, empty for an intent that only ends instances.
    pub entity_type_name_keys: Vec<i32>,
    /// `base_ordinal`.
    pub base_ordinal: i32,
    /// `entries`, in write order.
    pub entries: Vec<TemporalEntryRecord>,
    /// `entry_needs`, the [`TemporalIntentReach`] codes the intent meets, in
    /// registry order.
    pub entry_needs: Vec<i16>,
}

/// Add every name `intent` holds as a key to `mentioned`: its types when it
/// may bring an evolution into being, each entry's attribute name, and the
/// names its observations' metadata holds.
pub fn mention_intent(intent: &TemporalAppendIntent, mentioned: &mut MentionedNames) {
    match intent.write_purpose() {
        TemporalWritePurpose::Observation => mentioned.types.extend(intent.entity_types.iter().cloned()),
        TemporalWritePurpose::Deletion => {}
    }
    for entry in &intent.entries {
        match entry {
            TemporalAppendEntry::Observation { row, .. } => {
                mentioned.attributes.push(row.attribute_name.clone());
                mentioned.types.extend(row.value.datatype().map(EntityTypeName::from));
                if let Some(metadata) = &row.metadata {
                    mention(metadata, mentioned);
                }
            }
            TemporalAppendEntry::Tombstone { attribute_name, .. } => mentioned.attributes.push(attribute_name.clone()),
            TemporalAppendEntry::Scope { .. } => {}
        }
    }
}

impl TemporalIntentRecord {
    /// The record `intent` is enqueued as, every name held as its key in
    /// `keys`.
    ///
    /// An intent that only ends instances carries no types: clauses 4.5.7 and
    /// 4.5.8 record an ending in an evolution that exists, so its types
    /// neither create one nor replace the types of one.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalStoreError`] when a name has no key in `keys`, an
    /// entry's ordinal or value cannot be stored, or a sub-attribute does not
    /// flatten.
    pub fn of(intent: &TemporalAppendIntent, keys: &NameKeys) -> Result<TemporalIntentRecord, TemporalStoreError> {
        let entity_type_name_keys = match intent.write_purpose() {
            TemporalWritePurpose::Observation => intent
                .entity_types
                .iter()
                .map(|entity_type| {
                    keys.entity_type(entity_type)
                        .map(EntityTypeNameKey::get)
                        // clone: the error outlives the borrowed entity type it failed on.
                        .ok_or_else(|| TemporalStoreInvariant::EntityTypeUnresolved(entity_type.clone()).into())
                })
                .collect::<Result<Vec<_>, TemporalStoreError>>()?,
            TemporalWritePurpose::Deletion => Vec::new(),
        };
        let recorded_at = intent.record.recorded_at();
        let entries = intent
            .entries
            .iter()
            .map(|entry| entry_record(entry, recorded_at, keys))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(TemporalIntentRecord::reaching(
            String::from(intent.entity_id.as_str()),
            entity_type_name_keys,
            intent.base_ordinal.as_i32().map_err(TemporalStoreError::WriteOrdinal)?,
            entries,
        ))
    }

    /// The record of `entries`, with the needs they meet.
    pub(crate) fn reaching(entity_id: String, entity_type_name_keys: Vec<i32>, base_ordinal: i32, entries: Vec<TemporalEntryRecord>) -> TemporalIntentRecord {
        let entry_needs = TemporalIntentReach::ALL
            .iter()
            .filter(|need| meets(&entity_type_name_keys, &entries, **need))
            .map(|need| need.code())
            .collect();
        TemporalIntentRecord {
            entity_id,
            entity_type_name_keys,
            base_ordinal,
            entries,
            entry_needs,
        }
    }

    /// Whether the intent meets `need`.
    pub(crate) fn reaches(&self, need: TemporalIntentReach) -> bool {
        self.entry_needs.contains(&need.code())
    }
}

impl TemporalEntryRecord {
    /// The entry as one whose `instanceId` its write supplied: it holds the
    /// identifier as text beside the UUID of one in the form the broker mints.
    fn supplied(self) -> TemporalEntryRecord {
        TemporalEntryRecord {
            verbatim_instance_id: self
                .generated_instance_id
                .map(|uuid| RenderedInstanceId::Generated(uuid).to_string())
                .or(self.verbatim_instance_id),
            ..self
        }
    }
}

/// The record one entry waits in, its instants those of the write accepted at
/// `recorded_at`.
fn entry_record(entry: &TemporalAppendEntry, recorded_at: DateTime<Utc>, keys: &NameKeys) -> Result<TemporalEntryRecord, TemporalStoreError> {
    match entry {
        TemporalAppendEntry::Observation { row, naming } => {
            let members = row
                .metadata
                .as_ref()
                .map(|metadata| HistoryMembers::keyed(metadata, keys))
                .transpose()?
                .unwrap_or_default();
            let entry = observation_record(row, &row.value, members, keys)?;
            Ok(match naming {
                InstanceNaming::Supplied => entry.supplied(),
                InstanceNaming::Minted => entry,
            })
        }
        TemporalAppendEntry::Tombstone {
            attribute_name,
            dataset_id,
            attribute_type,
            instance,
        } => Ok(attribute_record(
            // The family the ended instance belonged to is what the render
            // synthesises the null member of (clauses 4.5.7 and 4.5.8).
            Grain::attribute(
                TemporalEntryKind::Tombstone,
                attribute_name,
                dataset_id.as_ref(),
                stored_attribute_kind(*attribute_type),
                keys,
            )?,
            HistoryValueColumns::of_attribute(AttributeHistoryValue::Tombstone { deleted_at: recorded_at })?,
            MemberColumns::of(HistoryMembers::default())?,
            SemanticTimeAxes::default(),
            instance,
        )),
        TemporalAppendEntry::Scope {
            observation,
            kind,
            observed_at,
        } => {
            let value = match observation {
                ScopeObservation::Path(path) => ScopeHistoryValue::Path(path.clone()),
                // Clause 4.18 reserves `urn:ngsi-ld:null` for a deleted Scope,
                // recorded as a deletion instant and no path.
                ScopeObservation::Deleted => ScopeHistoryValue::Tombstone { deleted_at: recorded_at },
            };
            let mut entry = record(
                Grain::scope(*kind),
                HistoryValueColumns::of_scope(&value),
                MemberColumns::of(HistoryMembers::default())?,
                // Clause 4.5.6: the temporal Scope carries `observedAt`,
                // `createdAt` and `modifiedAt`; a Scope appended by this write
                // is created and last modified at the write.
                SemanticTimeAxes {
                    observed_at: *observed_at,
                    created_at: Some(recorded_at),
                    modified_at: Some(recorded_at),
                },
            );
            if let Some(stored) = value.path().map(StoredScopePath::from) {
                entry.verbatim_scope_path = Some(String::from(stored.written));
                entry.scope_path = Some(stored.label_path);
            }
            Ok(entry)
        }
    }
}

/// The entry `row` is recorded as, holding `value`, beside the `members` its
/// metadata stores as, its `instanceId` in the column its history row holds it
/// in alone.
///
/// # Errors
///
/// Returns [`TemporalStoreError`] when the attribute name has no key in
/// `keys` or the value cannot be stored, and
/// [`TemporalStoreError::ScopeHasNoAttributeRow`] for an instance of the Scope,
/// which is recorded as a Scope entry and never as an attribute observation.
fn observation_record(
    row: &TemporalHistoryRow,
    value: &TemporalValue,
    members: HistoryMembers,
    keys: &NameKeys,
) -> Result<TemporalEntryRecord, TemporalStoreError> {
    let instance = match &row.instance {
        EvolutionInstance::Attribute(instance) => instance,
        EvolutionInstance::Scope => return Err(TemporalStoreError::ScopeHasNoAttributeRow),
    };
    Ok(attribute_record(
        Grain::attribute(
            TemporalEntryKind::Observation,
            &row.attribute_name,
            row.dataset_id.as_ref(),
            stored_attribute_kind(row.attribute_type),
            keys,
        )?,
        HistoryValueColumns::of_attribute(AttributeHistoryValue::of_observation(value, keys)?)?,
        MemberColumns::of(members)?,
        // Each axis is kept exactly as the observation carried it: one that
        // declared none matches no window on that Temporal Property (clauses
        // 4.11 and 5.2.21).
        SemanticTimeAxes {
            observed_at: row.observed_at,
            created_at: row.created_at,
            modified_at: row.modified_at,
        },
        instance,
    ))
}

/// The entries the instances a Context Source answered are staged as for an
/// aggregation.
pub(crate) mod answered_entry;
/// The field groups an entry is assembled from.
mod entry_fields;
/// Which application statements an intent's entries reach.
mod entry_needs;
/// The lighter forms of an intent a statement reading less than every field
/// is sent.
mod staged_forms;
#[cfg(test)]
pub(crate) mod tests;
