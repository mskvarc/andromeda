//! The lighter forms of an intent a bound source sends a statement that reads
//! less than every field of its entries.
//!
//! The server decodes every value it is sent, so a statement reading what
//! identifies each entry, or that and the entry's instants, is sent a copy of
//! the intent holding no more: every other field of every entry is NULL in it.

use crate::temporal_entry_record::{TemporalEntryRecord, TemporalIntentRecord};

impl TemporalIntentRecord {
    /// The intent as a statement that reads only what identifies each entry
    /// binds it: its kind, its grain and its instance identifiers.
    pub(crate) fn identities(&self) -> TemporalIntentRecord {
        self.with_entries(TemporalEntryRecord::identity)
    }

    /// The intent as a statement that reads what identifies each entry and
    /// the instants it holds binds it: its identities, and its instant on each
    /// clause 4.11 time axis.
    pub(crate) fn identities_and_instants(&self) -> TemporalIntentRecord {
        self.with_entries(TemporalEntryRecord::identity_and_instants)
    }

    /// The intent with every entry in the form `form` keeps of it.
    fn with_entries(&self, form: fn(&TemporalEntryRecord) -> TemporalEntryRecord) -> TemporalIntentRecord {
        TemporalIntentRecord {
            entity_id: self.entity_id.clone(),
            entity_type_name_keys: self.entity_type_name_keys.clone(),
            base_ordinal: self.base_ordinal,
            entries: self.entries.iter().map(form).collect(),
            entry_needs: self.entry_needs.clone(),
        }
    }
}

impl TemporalEntryRecord {
    /// The fields that identify the entry, every value and member NULL: its
    /// kind and value code, its attribute and `datasetId`, and its instance
    /// identifiers.
    fn identity(&self) -> TemporalEntryRecord {
        TemporalEntryRecord {
            entry_kind: self.entry_kind,
            attribute_name_key: self.attribute_name_key,
            dataset_key: self.dataset_key.clone(),
            attribute_kind: self.attribute_kind,
            value_kind: self.value_kind,
            observed_at: None,
            created_at: None,
            modified_at: None,
            deleted_at: None,
            value_date_time: None,
            expires_at: None,
            generated_instance_id: self.generated_instance_id,
            value_type_key: None,
            value_datatype_key: None,
            unit_code_id: None,
            value_boolean: None,
            verbatim_instance_id: self.verbatim_instance_id.clone(),
            value_number: None,
            value_string: None,
            value_language: None,
            value_geometry: None,
            value_geometry_reach: None,
            value_geometry_members: None,
            value_object: None,
            value_uri: None,
            object_type_keys: None,
            sub_attributes: None,
            scope_path: None,
            verbatim_scope_path: None,
        }
    }

    /// [`TemporalEntryRecord::identity`] with the entry's instants on the
    /// clause 4.11 time axes: `observedAt`, `createdAt`, `modifiedAt` and
    /// `deletedAt`.
    fn identity_and_instants(&self) -> TemporalEntryRecord {
        TemporalEntryRecord {
            observed_at: self.observed_at,
            created_at: self.created_at,
            modified_at: self.modified_at,
            deleted_at: self.deleted_at,
            ..self.identity()
        }
    }
}
