//! The entries the instances a Context Source answered are staged as for an
//! aggregation, holding what the aggregation reads of each alone (clause
//! 4.5.19).
//!
//! The metadata an instance carries names what this tenant may never have
//! keyed, and every name an entry holds is interned for good, so an entry holds
//! no more than the aggregation reads. The methods read the value and its unit,
//! and under `distinctCount` the datatype and the language that tell two values
//! of one text apart. A group key reads the members its path ends on, and the
//! sub-attributes it leads through (temporal aggregation grouping extension).

use crate::{
    error::TemporalStoreError,
    history_members::{HistoryMembers, mention},
    temporal_entry_record::{TemporalEntryRecord, observation_record},
};
use andromeda_ngsi_ld_entity::attributes::Attributes;
use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, attribute_name::AttributeName, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::{
    TemporalHistoryRow,
    observation_metadata::{MetadataMembers, ObservationMetadata},
};
use andromeda_ngsi_ld_query::{
    filter::{instance_metadata::InstanceMetadata, reading::terminal::Terminal},
    temporal::grouping::compiled_grouping::ValueKey,
};
use andromeda_postgresql_attribute_instance::name_keys::{MentionedNames, NameKeys};

/// What the methods of an aggregation read of a value (clause 4.5.19.1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ValueReading {
    /// The value and its unit alone, which every method but `distinctCount`
    /// folds.
    Value,
    /// The datatype and the language of the value beside it, which tell two
    /// values of one text apart.
    TypedValue,
}

/// What an aggregation reads of the instances a Context Source answered.
#[derive(Debug)]
pub(crate) struct AnsweredReading<'c> {
    /// What it reads of the value of each.
    value: ValueReading,
    /// The keys it groups by a value in effect with.
    keys: Vec<&'c ValueKey>,
}

/// An answered instance as an aggregation reads it.
pub(crate) struct AnsweredInstance<'r> {
    /// The instance.
    row: &'r TemporalHistoryRow,
    /// What is read of its value.
    value: ValueReading,
    /// The members beside its value that are read.
    members: Option<ObservationMetadata>,
}

impl<'c> AnsweredReading<'c> {
    /// What an aggregation by `methods`, grouped by the values in effect `keys`
    /// name, reads.
    pub(crate) fn of(methods: &[AggrMethod], keys: impl Iterator<Item = &'c ValueKey>) -> AnsweredReading<'c> {
        AnsweredReading {
            value: if methods.contains(&AggrMethod::DistinctCount) {
                ValueReading::TypedValue
            } else {
                ValueReading::Value
            },
            keys: keys.collect(),
        }
    }

    /// `row` as the aggregation reads it.
    pub(crate) fn read<'r>(&self, row: &'r TemporalHistoryRow) -> AnsweredInstance<'r> {
        AnsweredInstance {
            row,
            value: self.value,
            members: row
                .metadata
                .as_ref()
                .and_then(|metadata| ObservationMetadata::new(self.members_read(&row.attribute_name, metadata.members()))),
        }
    }

    /// The members read of an instance of `attribute` carrying `held`.
    fn members_read(&self, attribute: &AttributeName, held: &MetadataMembers) -> MetadataMembers {
        let keys: Vec<&ValueKey> = self
            .keys
            .iter()
            .filter(|key| key.reading.attribute().as_str() == attribute.as_str())
            .copied()
            .collect();
        let ends_on = |member: InstanceMetadata| {
            keys.iter()
                .any(|key| key.reading.sub_attributes().is_empty() && *key.reading.terminal() == Terminal::InstanceMember(member))
        };
        let typed = self.value == ValueReading::TypedValue || ends_on(InstanceMetadata::ValueType);
        let paths: Vec<&[AttributeName]> = keys.iter().map(|key| key.reading.sub_attributes()).collect();
        // clone: the entry owns the members it is staged with, and the answer keeps its own
        MetadataMembers {
            expires_at: held.expires_at.filter(|_| ends_on(InstanceMetadata::ExpiresAt)),
            unit_code: held.unit_code,
            value_type: held.value_type.clone().filter(|_| typed),
            object_types: if ends_on(InstanceMetadata::ObjectType) {
                held.object_types.clone()
            } else {
                Vec::new()
            },
            sub_attributes: on_the_paths(&held.sub_attributes, &paths),
        }
    }
}

/// The sub-attributes of `held` that `paths` lead through, each holding those
/// below it on the same paths alone.
fn on_the_paths(held: &Attributes, paths: &[&[AttributeName]]) -> Attributes {
    let mut read = Attributes::new();
    for (name, instances) in held.iter() {
        let below: Vec<&[AttributeName]> = paths
            .iter()
            .filter_map(|path| path.split_first().filter(|(first, _)| *first == name).map(|(_, below)| below))
            .collect();
        if below.is_empty() {
            continue;
        }
        // clone: the entry owns the sub-attributes it is staged with
        let mut instances = instances.clone();
        for (_, instance) in instances.iter_mut() {
            let nested = on_the_paths(instance.sub_attributes(), &below);
            *instance.sub_attributes_mut() = nested;
        }
        read.insert(name.clone(), instances);
    }
    read
}

impl<'r> AnsweredInstance<'r> {
    /// The stream it is of: its attribute and `datasetId`.
    pub(crate) const fn grain(&self) -> (&'r AttributeName, Option<&'r Identifier>) {
        (&self.row.attribute_name, self.row.dataset_id.as_ref())
    }

    /// Add the names the entry the instance is staged as holds as a key to
    /// `mentioned`.
    pub(crate) fn mention(&self, mentioned: &mut MentionedNames) {
        mentioned.attributes.push(self.row.attribute_name.clone());
        match self.value {
            ValueReading::Value => {}
            ValueReading::TypedValue => mentioned.types.extend(self.row.value.datatype().map(EntityTypeName::from)),
        }
        if let Some(members) = &self.members {
            mention(members, mentioned);
        }
    }

    /// The entry the instance is staged as.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalStoreError`] when a name the entry holds has no key
    /// in `keys`, or the value cannot be stored.
    pub(crate) fn record(&self, keys: &NameKeys) -> Result<TemporalEntryRecord, TemporalStoreError> {
        let members = self
            .members
            .as_ref()
            .map(|members| HistoryMembers::keyed(members, keys))
            .transpose()?
            .unwrap_or_default();
        match self.value {
            ValueReading::Value => observation_record(self.row, &self.row.value.unannotated(), members, keys),
            ValueReading::TypedValue => observation_record(self.row, &self.row.value, members, keys),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::temporal_entry_record::{TemporalEntryRecord, answered_entry::AnsweredReading, tests::observation};
    use andromeda_ngsi_ld_entity::document::instance_document::InstanceDocument;
    use andromeda_ngsi_ld_lexicon::{
        aggr_method::AggrMethod,
        attribute_name::AttributeName,
        instance_identity::InstanceIdentity,
        reference::NgsiLdReference,
        time::date_time::NgsiLdDateTime,
    };
    use andromeda_ngsi_ld_model::temporal::{
        TemporalHistoryRow,
        TemporalValue,
        observation_metadata::{MetadataMembers, ObservationMetadata},
        text_annotation::TextAnnotation,
    };
    use andromeda_ngsi_ld_query::{
        filter::{language_matching::LanguageMatching, value_path::ValuePath},
        name_stage::Written,
        temporal::grouping::compiled_grouping::ValueKey,
    };
    use andromeda_postgresql_attribute_instance::{
        name_keys::{MentionedNames, NameKeys},
        name_resolution::distinct,
    };
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey, resolved_names::ResolvedNames};
    use andromeda_temporal::append_intent::TemporalAppendEntry;
    use pretty_assertions::assert_eq;
    use sonic_rs::json;
    use std::iter;

    fn reference(iri: &str) -> NgsiLdReference {
        iri.parse().expect("a datatype IRI")
    }

    /// The observation of `speed` holding `value` with `metadata`.
    fn answered(value: TemporalValue, metadata: Option<ObservationMetadata>) -> TemporalHistoryRow {
        match observation(value, InstanceIdentity::generate(), metadata) {
            TemporalAppendEntry::Observation { row, .. } => row,
            other @ (TemporalAppendEntry::Tombstone { .. } | TemporalAppendEntry::Scope { .. }) => panic!("an observation: {other:?}"),
        }
    }

    /// `"x"` with `annotation`, its attribute declaring `value_type`.
    fn text(annotation: TextAnnotation, value_type: Option<NgsiLdReference>) -> TemporalHistoryRow {
        let value = TemporalValue::String {
            text: String::from("x"),
            annotation,
        };
        answered(
            value,
            ObservationMetadata::new(MetadataMembers {
                value_type,
                ..MetadataMembers::default()
            }),
        )
    }

    /// The entry `row` is staged as for the average grouped by the value at
    /// `path`.
    fn staged_for_key(row: &TemporalHistoryRow, path: &str) -> (TemporalEntryRecord, Vec<AttributeName>) {
        let written: ValuePath<Written> = path.parse().expect("a value path");
        let expanded = written.clone().into_expanded().expect("absolute names");
        let key = ValueKey::new(written, &expanded, LanguageMatching::TagEquality).expect("a key");
        staged_as_read_by(&AnsweredReading::of(&[AggrMethod::Avg], iter::once(&key)), row)
    }

    /// The entry `row` is staged as for `reading`, its types keyed from 20, and
    /// the attribute names it holds as a key.
    fn staged_as_read_by(reading: &AnsweredReading<'_>, row: &TemporalHistoryRow) -> (TemporalEntryRecord, Vec<AttributeName>) {
        let instance = reading.read(row);
        let mut mentioned = MentionedNames::default();
        instance.mention(&mut mentioned);
        let MentionedNames { attributes, types } = distinct(mentioned);
        let keys = NameKeys::new(
            ResolvedNames::from_pairs(attributes.iter().cloned().zip((1..).map(AttributeNameKey::from))),
            ResolvedNames::from_pairs(types.into_iter().zip((20..).map(EntityTypeNameKey::from))),
        );
        (instance.record(&keys).expect("a stageable instance"), attributes)
    }

    /// The entry `row` is staged as for `methods` over no key.
    fn staged(row: &TemporalHistoryRow, methods: &[AggrMethod]) -> TemporalEntryRecord {
        staged_as_read_by(&AnsweredReading::of(methods, iter::empty()), row).0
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

    /// A bucket of a Temporal Property holds the instants a source answered, so
    /// none is dated by the staging.
    #[test]
    fn an_instance_is_staged_with_the_instants_its_source_answered() {
        let instant = |text: &str| text.parse::<NgsiLdDateTime>().expect("a valid instant").get();
        let (created, modified) = (instant("2019-05-01T00:00:00Z"), instant("2020-06-01T00:00:00Z"));
        let mut row = text(TextAnnotation::Plain, None);
        row.created_at = Some(created);
        row.modified_at = Some(modified);
        let dated = staged(&row, &[AggrMethod::Max]);
        assert_eq!((dated.created_at, dated.modified_at), (Some(created), Some(modified)));
        row.created_at = None;
        row.modified_at = None;
        let undated = staged(&row, &[AggrMethod::Max]);
        assert_eq!((undated.created_at, undated.modified_at), (None, None));
    }

    const SPEED: &str = "\"https://example.com/speed\"";

    /// A `speed` with every companion member, whose `sensor` holds a `model`
    /// and a `place`, beside an `accuracy`.
    fn equipped() -> TemporalHistoryRow {
        let property = |value: &str| json!({"@type": ["https://uri.etsi.org/ngsi-ld/Property"], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": value}]});
        let mut sensor = property("radar");
        sensor["https://example.com/model"] = json!([property("x1")]);
        sensor["https://example.com/place"] = json!([property("front")]);
        let instance = json!({
            "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 42}],
            "https://uri.etsi.org/ngsi-ld/unitCode": [{"@value": "KMH"}],
            "https://uri.etsi.org/ngsi-ld/hasValueType": [{"@id": "https://example.com/Speed"}],
            "https://uri.etsi.org/ngsi-ld/expiresAt": [{"@value": "2030-01-01T00:00:00Z", "@type": "https://uri.etsi.org/ngsi-ld/DateTime"}],
            "https://example.com/sensor": [sensor],
            "https://example.com/accuracy": [property("high")]
        });
        let speed: AttributeName = "https://example.com/speed".parse().expect("an attribute name");
        let document = InstanceDocument::from_slice(&speed, &sonic_rs::to_vec(&instance).expect("JSON")).expect("expanded members");
        let metadata = ObservationMetadata::admit(document.into_parts()).expect("the members are committed");
        answered(
            TemporalValue::String {
                text: String::from("x"),
                annotation: TextAnnotation::Plain,
            },
            metadata,
        )
    }

    /// Every name an entry holds is interned for good, so a key has the
    /// sub-attributes on its path staged and no other.
    #[test]
    fn a_key_stages_the_sub_attributes_on_its_path_alone() {
        for (path, named) in [
            (String::from(SPEED), vec!["speed"]),
            (format!("{SPEED}[city]"), vec!["speed"]),
            (format!("{SPEED}.\"https://example.com/sensor\""), vec!["sensor", "speed"]),
            (
                format!("{SPEED}.\"https://example.com/sensor\".\"https://example.com/model\""),
                vec!["model", "sensor", "speed"],
            ),
            (format!("{SPEED}.\"https://uri.etsi.org/ngsi-ld/unitCode\""), vec!["speed"]),
            (String::from("\"https://example.com/zone\".\"https://example.com/sensor\""), vec!["speed"]),
        ] {
            let (stored, names) = staged_for_key(&equipped(), &path);
            let names: Vec<&str> = names.iter().filter_map(|name| name.as_str().strip_prefix("https://example.com/")).collect();
            assert_eq!(names, named, "{path}");
            assert_eq!(stored.sub_attributes.map_or(0, |elements| elements.len()), named.len() - 1, "{path}");
            assert!(stored.unit_code_id.is_some(), "{path}");
        }
    }

    #[test]
    fn a_key_ending_on_a_member_stages_that_member() {
        let ending_on = |member: &str| {
            let path = format!("{SPEED}.\"https://uri.etsi.org/ngsi-ld/{member}\"");
            let stored = staged_for_key(&equipped(), &path).0;
            (stored.value_type_key, stored.expires_at.is_some())
        };
        assert_eq!(ending_on("hasValueType"), (Some(20), false));
        assert_eq!(ending_on("expiresAt"), (None, true));
        assert_eq!(ending_on("observedAt"), (None, false));
    }
}
