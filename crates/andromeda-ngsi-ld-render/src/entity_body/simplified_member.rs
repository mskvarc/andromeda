//! An attribute member written in the clause 4.5.4 simplified (`keyValues`)
//! representation.
//!
//! A single instance becomes its value, wrapped in its one distinguishing
//! member for a `LanguageProperty`, `JsonProperty` and `VocabProperty`, and
//! reduced to the bare URIs for a `ListRelationship`. A multi-attribute
//! becomes the `dataset` map keyed by each instance's `datasetId`, `@none` for
//! the default. A clause 4.15 `lang` filter reduces a top-level
//! `LanguageProperty` to the text it negotiates, and a Relationship that nests
//! Linked Entities (clause 4.5.23) answers with them rather than with the URIs
//! they were resolved from (clause 4.5.4, EXAMPLE 9 and EXAMPLE 10).
//!
//! A clause 4.3.6.8 version fallback below 1.3 writes a multi-attribute as the
//! one instance Table 4.3.6.8-1 notes 2 and 3 keep, as its bare value, and a
//! wrapped family the target never defined as the bare value of the Property
//! it is reformatted as. The list families keep their arrays: clause 4.5.4
//! writes a `ListProperty` as a Property value and a `ListRelationship` as the
//! URIs a Relationship's simplified rendering is, so the reformat leaves both
//! as they are.

use crate::{
    entity_body::{
        instance_fallback::kept_instance,
        linked_entities::{list_relationship_entities, relationship_entities},
        member_walk::MemberWalk,
        notified_member::{InstanceReport, MemberInstances, NotifiedInstance, NotifiedMember},
        object_list_body::ObjectListBody,
        reified_member::Reification,
        value_body::{ValueBody, ValueListBody},
    },
    language_negotiation::negotiated_entry,
};
use andromeda_ngsi_ld_lexicon::{
    attribute_null_encoding::NullEncoding,
    attribute_type::{AttributeType, SimplifiedValueEncoding},
    identifier::Identifier,
};
use andromeda_ngsi_ld_model::attribute::instance::{Attribute, AttributeValue};
use andromeda_ngsi_ld_representation::response_format::ResponseFormat;
use andromeda_ngsi_ld_vocabulary::{compact::properties as compact_properties, keyword};
use serde::{Serialize, Serializer, ser::SerializeMap};
use std::{collections::HashMap, slice};

/// One attribute member in the simplified representation.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SimplifiedMember<'a> {
    /// The member written.
    value: MemberInstances<'a>,
    /// What the walk applies on the way.
    walk: MemberWalk<'a>,
}

impl<'a> SimplifiedMember<'a> {
    /// The member, written under `walk`.
    pub(crate) const fn new(value: MemberInstances<'a>, walk: MemberWalk<'a>) -> SimplifiedMember<'a> {
        SimplifiedMember { value, walk }
    }

    /// One instance with what is reported of it.
    const fn instance(&self, source: &'a Attribute, report: InstanceReport<'a>) -> SimplifiedInstance<'a> {
        SimplifiedInstance {
            source,
            report,
            walk: self.walk,
        }
    }

    /// The one instance of `instances` a version fallback below 1.3 writes the
    /// member as, or `None` when the member keeps every instance.
    fn kept<'i, T>(&self, instances: &'i [T], dataset_id: impl Fn(&T) -> Option<&Identifier>) -> Option<&'i T> {
        if self.walk.collapses_instances() {
            kept_instance(instances, dataset_id)
        } else {
            None
        }
    }
}

impl Serialize for SimplifiedMember<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let held = InstanceReport::default();
        match self.value {
            MemberInstances::Held(AttributeValue::Single(attribute)) if names_its_dataset(attribute, &held) => {
                dataset_map(serializer, DatasetInstances::Held(slice::from_ref(attribute)), self)
            }
            MemberInstances::Notified(NotifiedMember::One(instance)) if names_its_dataset(instance.source, &instance.report) => {
                dataset_map(serializer, DatasetInstances::Notified(slice::from_ref(instance)), self)
            }
            MemberInstances::Held(AttributeValue::Single(attribute)) => self.instance(attribute, held).serialize(serializer),
            MemberInstances::Held(AttributeValue::Multiple(instances)) => match self.kept(instances, Attribute::dataset_id) {
                Some(kept) => self.instance(kept, held).serialize(serializer),
                None => dataset_map(serializer, DatasetInstances::Held(instances), self),
            },
            // Clause 4.5.4 keeps the bare NGSI-LD Null a member is reported
            // deleted by.
            MemberInstances::Held(AttributeValue::NgsiLdNull) | MemberInstances::Notified(NotifiedMember::NgsiLdNull) => {
                NullEncoding::Uri.serialize(serializer)
            }
            MemberInstances::Notified(NotifiedMember::One(instance)) => self.instance(instance.source, instance.report).serialize(serializer),
            MemberInstances::Notified(NotifiedMember::Many(instances)) => match self.kept(instances, |instance| instance.source.dataset_id()) {
                Some(kept) => self.instance(kept.source, kept.report).serialize(serializer),
                None => dataset_map(serializer, DatasetInstances::Notified(instances), self),
            },
            MemberInstances::Evolution(instances) => serializer.collect_seq(instances.iter().map(|attribute| self.instance(attribute, held))),
        }
    }
}

/// Whether a member's one instance is written as the `dataset` map holding it
/// alone: a deletion of an instance other than the default one. Clause 5.8.6
/// reports a deleted attribute with the `datasetId` it had, and the map is the
/// one place clause 4.5.4 writes a `datasetId` in; written bare, the Null would
/// report the whole attribute deleted.
fn names_its_dataset(source: &Attribute, report: &InstanceReport<'_>) -> bool {
    source.dataset_id().is_some() && report.deletes(source)
}

/// The instances of a multi-attribute.
#[derive(Clone, Copy)]
enum DatasetInstances<'a> {
    /// As the entity holds them.
    Held(&'a [Attribute]),
    /// As a notification reports them.
    Notified(&'a [NotifiedInstance<'a>]),
}

impl<'a> DatasetInstances<'a> {
    /// Each instance with what is reported of it, in order.
    fn sources(self) -> impl Iterator<Item = (&'a Attribute, InstanceReport<'a>)> {
        let (held, notified) = match self {
            DatasetInstances::Held(instances) => (instances, &[][..]),
            DatasetInstances::Notified(instances) => (&[][..], instances),
        };
        held.iter()
            .map(|attribute| (attribute, InstanceReport::default()))
            .chain(notified.iter().map(|instance| (instance.source, instance.report)))
    }
}

/// Write the clause 4.5.4 `dataset` map of a multi-attribute: one member per
/// `datasetId`, `@none` for the default instance.
fn dataset_map<S: Serializer>(serializer: S, instances: DatasetInstances<'_>, member: &SimplifiedMember<'_>) -> Result<S::Ok, S::Error> {
    let mut wrapper = serializer.serialize_map(Some(1))?;
    wrapper.serialize_entry(compact_properties::DATASET, &DatasetMap { instances, member })?;
    wrapper.end()
}

/// The `dataset` map of a multi-attribute's instances. A key written twice
/// keeps the instance written last, as a JSON object built member by member
/// does, at the place that last instance holds. One pass finds the last
/// instance of every key, so the map is linear in the instances it holds.
struct DatasetMap<'m, 'a> {
    /// The instances, in the order they are held or reported.
    instances: DatasetInstances<'a>,
    /// The member they belong to.
    member: &'m SimplifiedMember<'a>,
}

impl Serialize for DatasetMap<'_, '_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let last_of_key: HashMap<&str, usize> = self
            .instances
            .sources()
            .enumerate()
            .map(|(index, (source, _))| (dataset_key(source.dataset_id().map(Identifier::as_str)), index))
            .collect();
        let mut map = serializer.serialize_map(None)?;
        for (index, (source, report)) in self.instances.sources().enumerate() {
            let key = dataset_key(source.dataset_id().map(Identifier::as_str));
            if last_of_key.get(key) == Some(&index) {
                map.serialize_entry(key, &self.member.instance(source, report))?;
            }
        }
        map.end()
    }
}

/// The `dataset` map key of an instance: its `datasetId`, or `@none`.
fn dataset_key(dataset_id: Option<&str>) -> &str {
    dataset_id.unwrap_or(keyword::NONE)
}

/// One attribute instance in the simplified representation.
struct SimplifiedInstance<'a> {
    /// The instance written.
    source: &'a Attribute,
    /// What a notification reports of it; the simplified representation
    /// keeps only the Null of a reported deletion.
    report: InstanceReport<'a>,
    /// What the walk applies on the way.
    walk: MemberWalk<'a>,
}

impl Serialize for SimplifiedInstance<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let family = simplified_family(self.walk, self.source.attribute_type());
        match self.report.null(family) {
            Some(null) => simplified_null(serializer, family, null),
            None => SimplifiedTyped {
                attribute: self.source,
                walk: self.walk,
            }
            .serialize(serializer),
        }
    }
}

/// The simplified value of a deleted instance of `family`: the Null its value
/// member takes, in the one member clause 4.5.4 keeps for the families that
/// keep one.
fn simplified_null<S: Serializer>(serializer: S, family: AttributeType, null: NullEncoding) -> Result<S::Ok, S::Error> {
    match family.simplified_value_encoding() {
        SimplifiedValueEncoding::Wrapped => wrapped(serializer, family, &null),
        SimplifiedValueEncoding::Bare => null.serialize(serializer),
    }
}

/// The family an instance of `family` is written as in the simplified
/// representation: a wrapped family a version fallback reformats as a
/// Property is written as one, and every other family as itself, since its
/// simplified rendering is the same whether it is reformatted or not.
const fn simplified_family(walk: MemberWalk<'_>, family: AttributeType) -> AttributeType {
    match family.simplified_value_encoding() {
        SimplifiedValueEncoding::Wrapped => walk.written_family(family),
        SimplifiedValueEncoding::Bare => family,
    }
}

/// One typed attribute instance in the simplified representation.
struct SimplifiedTyped<'a> {
    /// The instance written.
    attribute: &'a Attribute,
    /// What the walk applies on the way.
    walk: MemberWalk<'a>,
}

impl Serialize for SimplifiedTyped<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.attribute {
            Attribute::LanguageProperty(language_property) => match self.walk.language_filter.and_then(|filter| negotiated_entry(language_property, filter)) {
                Some(entry) => entry.value.serialize(serializer),
                None => self.wrapped(serializer, AttributeType::LanguageProperty, &language_property.language_map),
            },
            Attribute::Property(property) => ValueBody(&property.value).serialize(serializer),
            Attribute::GeoProperty(geo_property) => geo_property.value.serialize(serializer),
            Attribute::Relationship(relationship) => match relationship_entities(relationship, ResponseFormat::Simplified, self.walk) {
                Some(linked) => linked.serialize(serializer),
                None => relationship.object.serialize(serializer),
            },
            Attribute::VocabProperty(vocab_property) => self.wrapped(serializer, AttributeType::VocabProperty, &vocab_property.vocab),
            Attribute::JsonProperty(json_property) => self.wrapped(serializer, AttributeType::JsonProperty, &json_property.json),
            Attribute::ListProperty(list_property) => ValueListBody(&list_property.value_list).serialize(serializer),
            Attribute::ListRelationship(list_relationship) => match list_relationship_entities(list_relationship, ResponseFormat::Simplified, self.walk) {
                Some(linked) => linked.serialize(serializer),
                // Clause 4.5.4: "an ordered array holding the
                // `ListRelationship`'s Objects (represented as URIs)", the
                // concise list.
                None => ObjectListBody::new(&list_relationship.object_list, Reification::Concise).serialize(serializer),
            },
        }
    }
}

impl SimplifiedTyped<'_> {
    /// A wrapped family's value: in the one member clause 4.5.4 keeps for it,
    /// or bare when a version fallback reformats the family as a Property.
    fn wrapped<S: Serializer, T: Serialize>(&self, serializer: S, family: AttributeType, value: &T) -> Result<S::Ok, S::Error> {
        if simplified_family(self.walk, family) == family {
            wrapped(serializer, family, value)
        } else {
            value.serialize(serializer)
        }
    }
}

/// A value wrapped in the one member clause 4.5.4 keeps for its family.
fn wrapped<S: Serializer, T: Serialize>(serializer: S, family: AttributeType, value: &T) -> Result<S::Ok, S::Error> {
    let mut wrapper = serializer.serialize_map(Some(1))?;
    wrapper.serialize_entry(family.compact_value_key(), value)?;
    wrapper.end()
}
