//! The entries the instances a Context Source answered are staged as for an
//! aggregation, holding what the aggregation reads of each alone (clause
//! 4.5.19).
//!
//! The metadata an instance carries names what this tenant may never have
//! keyed, and every name an entry holds is interned for good, so an entry holds
//! no more than the methods asked for read: the value and its unit, and under
//! `distinctCount` the datatype and the language that tell two values of one
//! text apart.

use crate::{
    error::TemporalStoreError,
    history_members::HistoryMembers,
    temporal_entry_record::{TemporalEntryRecord, observation_record},
};
use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, entity_type_name::EntityTypeName};
use andromeda_ngsi_ld_model::temporal::TemporalHistoryRow;
use andromeda_postgresql_attribute_instance::name_keys::{MentionedNames, NameKeys};

/// What an aggregation reads of the values a Context Source answered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AnsweredReading {
    /// The value and its unit alone, which every method but `distinctCount`
    /// folds.
    Value,
    /// The datatype and the language of the value beside it, which tell two
    /// values of one text apart.
    TypedValue,
}

impl AnsweredReading {
    /// What an aggregation by `methods` reads (clause 4.5.19.1).
    pub(crate) fn of(methods: &[AggrMethod]) -> AnsweredReading {
        if methods.contains(&AggrMethod::DistinctCount) {
            AnsweredReading::TypedValue
        } else {
            AnsweredReading::Value
        }
    }

    /// Add the names the entry `row` is staged as holds as a key to
    /// `mentioned`.
    pub(crate) fn mention(self, row: &TemporalHistoryRow, mentioned: &mut MentionedNames) {
        mentioned.attributes.push(row.attribute_name.clone());
        match self {
            AnsweredReading::Value => {}
            AnsweredReading::TypedValue => {
                let value_type = row.metadata.as_ref().and_then(|metadata| metadata.members().value_type.as_ref());
                mentioned
                    .types
                    .extend(row.value.datatype().into_iter().chain(value_type).map(EntityTypeName::from));
            }
        }
    }
}

impl TemporalEntryRecord {
    /// The entry an observation a Context Source answered is staged as for
    /// an aggregation, holding what `reading` reads of it alone (clause
    /// 4.5.19): the rest names what this tenant may never have keyed.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalStoreError`] when a name the entry holds has no key
    /// in `keys`, or the value cannot be stored.
    pub(crate) fn answered(row: &TemporalHistoryRow, reading: AnsweredReading, keys: &NameKeys) -> Result<TemporalEntryRecord, TemporalStoreError> {
        let metadata = row.metadata.as_ref();
        match reading {
            AnsweredReading::Value => observation_record(row, &row.value.unannotated(), HistoryMembers::unit_alone(metadata), keys),
            AnsweredReading::TypedValue => observation_record(row, &row.value, HistoryMembers::of_the_value(metadata, keys)?, keys),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::temporal_entry_record::{TemporalEntryRecord, answered_entry::AnsweredReading, tests::observation};
    use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, instance_identity::InstanceIdentity, reference::NgsiLdReference};
    use andromeda_ngsi_ld_model::temporal::{
        TemporalHistoryRow,
        TemporalValue,
        observation_metadata::{MetadataMembers, ObservationMetadata},
        text_annotation::TextAnnotation,
    };
    use andromeda_postgresql_attribute_instance::{
        name_keys::{MentionedNames, NameKeys},
        name_resolution::distinct,
    };
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey, resolved_names::ResolvedNames};
    use andromeda_temporal::append_intent::TemporalAppendEntry;
    use pretty_assertions::assert_eq;

    fn reference(iri: &str) -> NgsiLdReference {
        iri.parse().expect("a datatype IRI")
    }

    /// `"x"` with `annotation`, its attribute declaring `value_type`.
    fn text(annotation: TextAnnotation, value_type: Option<NgsiLdReference>) -> TemporalHistoryRow {
        let value = TemporalValue::String {
            text: String::from("x"),
            annotation,
        };
        let metadata = ObservationMetadata::new(MetadataMembers {
            value_type,
            ..MetadataMembers::default()
        });
        match observation(value, InstanceIdentity::generate(), metadata) {
            TemporalAppendEntry::Observation { row } => row,
            other @ (TemporalAppendEntry::Tombstone { .. } | TemporalAppendEntry::Scope { .. }) => panic!("an observation: {other:?}"),
        }
    }

    /// The entry `row` is staged as for `methods`, its types keyed from 20.
    fn staged(row: &TemporalHistoryRow, methods: &[AggrMethod]) -> TemporalEntryRecord {
        let reading = AnsweredReading::of(methods);
        let mut mentioned = MentionedNames::default();
        reading.mention(row, &mut mentioned);
        let MentionedNames { attributes, types } = distinct(mentioned);
        let keys = NameKeys::new(
            ResolvedNames::from_pairs(attributes.into_iter().zip((1..).map(AttributeNameKey::from))),
            ResolvedNames::from_pairs(types.into_iter().zip((20..).map(EntityTypeNameKey::from))),
        );
        TemporalEntryRecord::answered(row, reading, &keys).expect("a stageable instance")
    }

    /// `distinctCount` tells values of one text apart by their datatype, which
    /// the literal or the attribute's `valueType` declares (clause 4.5.2).
    #[test]
    fn a_distinct_count_stages_the_datatype_a_value_declares() {
        let colour = || reference("https://example.com/Colour");
        let own = staged(&text(TextAnnotation::Datatype(colour()), None), &[AggrMethod::DistinctCount]);
        assert_eq!((own.value_datatype_key, own.value_type_key), (Some(20), None));
        let declared = staged(&text(TextAnnotation::Plain, Some(colour())), &[AggrMethod::Avg, AggrMethod::DistinctCount]);
        assert_eq!((declared.value_datatype_key, declared.value_type_key), (None, Some(20)));
    }

    #[test]
    fn a_distinct_count_stages_the_language_of_a_string() {
        let tagged = || text(TextAnnotation::Language("en".parse().expect("a language tag")), None);
        assert!(staged(&tagged(), &[AggrMethod::DistinctCount]).value_language.is_some());
        assert!(staged(&tagged(), &[AggrMethod::Max]).value_language.is_none());
    }

    #[test]
    fn every_other_method_stages_the_value_without_the_names_it_declares() {
        let typed = text(
            TextAnnotation::Datatype(reference("https://example.com/Colour")),
            Some(reference("https://example.com/Paint")),
        );
        let stored = staged(&typed, &[AggrMethod::Max, AggrMethod::TotalCount]);
        assert_eq!((stored.value_datatype_key, stored.value_type_key), (None, None));
        assert_eq!(stored.value_string.as_deref(), Some("x"));
    }
}
