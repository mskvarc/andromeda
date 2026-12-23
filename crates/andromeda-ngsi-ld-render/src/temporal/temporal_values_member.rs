//! One attribute of a Temporal Evolution in the simplified temporal
//! representation (ETSI GS CIM 009 clause 4.5.9).
//!
//! The attribute is one object per `datasetId`, holding the family's `type`,
//! the `datasetId` when there is one, and a single plural member (`values`,
//! `objects`, `languageMaps`, `jsons`, `vocabs`, `valueLists` or `objectLists`)
//! whose value is the array of `[value, instant]` pairs, the instant being
//! the one on the Temporal Property the query ran on (clause 4.11, `observedAt`
//! by default). A deletion carries no instant on an observation axis, so its
//! `deletedAt` stands in for it. The object names one family, so the instances
//! of a dataset whose family changed over time are one object per family.
//!
//! A clause 4.15 `lang` filter answers a `LanguageProperty` as the Property
//! holding the text it negotiates, one pair per instance under `values`. The
//! object "shall only contain" its plural member (clause 4.5.9), and its pairs
//! can each be in another language, so no `lang` is written beside them.
//!
//! The clause 4.3.6.8 fallback applies here as it does to an instance: a family
//! the target never defined is written as the family it specializes, which
//! renames the plural member and rewrites each pair's value the way clause 4.5.9
//! encodes it there, `datasetId` is left out below 1.3 where the set of
//! datasets collapses to its default (Table 4.3.6.8-1 notes 2 and 3), and a
//! `ListRelationship` reformatted as a Relationship keeps its first target.

use crate::{
    entity_body::{family_value::FamilyValue, instance_fallback::kept_instance, member_walk::MemberWalk, reified_member::Reification},
    version::fallback::InstanceMember,
};
use andromeda_ngsi_ld_lexicon::{
    attribute_type::{AttributeType, SimplifiedValueEncoding},
    identifier::Identifier,
    time::rendering::instant_text,
    time_prop::TimeProp,
};
use andromeda_ngsi_ld_model::{
    attribute::{common_fields::CommonAttributeFields, instance::Attribute, language_property::LanguageMapValue},
    temporal::temporal_attribute::TemporalAttribute,
};
use andromeda_ngsi_ld_vocabulary::{compact::properties as compact_properties, keyword};
use chrono::{DateTime, Utc};
use indexmap::IndexMap;
use serde::{
    Serialize,
    Serializer,
    ser::{SerializeMap, SerializeSeq},
};

/// One attribute of a temporal entity in the simplified representation.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ValuesMember<'a> {
    /// The attribute.
    attribute: &'a TemporalAttribute,
    /// The Temporal Property the query ran on.
    timeproperty: TimeProp,
    /// What the walk applies on the way.
    walk: MemberWalk<'a>,
}

impl<'a> ValuesMember<'a> {
    /// The attribute, written as pairs on `timeproperty` under `walk`.
    pub(crate) const fn new(attribute: &'a TemporalAttribute, timeproperty: TimeProp, walk: MemberWalk<'a>) -> ValuesMember<'a> {
        ValuesMember { attribute, timeproperty, walk }
    }

    /// The objects the attribute is written as: its instances gathered by
    /// `datasetId` and by the family each is answered as, in the order the
    /// first of each appears. An attribute with no instance is one default
    /// dataset with none, so it is still written, with an empty member of its
    /// family, as clause 4.5.9 has it ("as many array elements as Property
    /// instances ... being represented"). One whose family isn't known has no
    /// `type` to label an object with, so it is written as the empty array of
    /// them.
    fn objects(&self) -> Vec<FamilyObject<'a>> {
        let mut gathered: IndexMap<(Option<&'a Identifier>, AttributeType), Vec<AnsweredInstance<'a>>> = IndexMap::new();
        for instance in self.attribute.instances() {
            let answered = AnsweredInstance::of(instance, self.walk);
            gathered.entry((instance.dataset_id(), answered.family(self.walk))).or_default().push(answered);
        }
        if gathered.is_empty() {
            let emptied = self.attribute.family().map(|family| FamilyObject {
                dataset_id: None,
                family: self.walk.written_family(self.walk.converted_family(family)),
                instances: Vec::new(),
            });
            return emptied.into_iter().collect();
        }
        gathered
            .into_iter()
            .map(|((dataset_id, family), instances)| FamilyObject { dataset_id, family, instances })
            .collect()
    }

    /// `object` as it is written.
    const fn written<'o>(&self, object: &'o FamilyObject<'a>) -> ObjectBody<'o, 'a> {
        ObjectBody {
            object,
            timeproperty: self.timeproperty,
            walk: self.walk,
        }
    }
}

impl Serialize for ValuesMember<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut objects = self.objects();
        // Notes 2 and 3 of Table 4.3.6.8-1: instances separated by `datasetId`
        // exist from 1.3 onwards, so a target below it receives one dataset.
        if self.walk.collapses_instances()
            && let Some(kept) = kept_instance(&objects, |object| object.dataset_id).map(|object| object.dataset_id)
        {
            objects.retain(|object| object.dataset_id == kept);
        }
        match objects.as_slice() {
            [only] => self.written(only).serialize(serializer),
            several => serializer.collect_seq(several.iter().map(|object| self.written(object))),
        }
    }
}

/// The instances of one `datasetId` of an attribute that are answered as one
/// family.
struct FamilyObject<'a> {
    /// The dataset, absent for the default instance.
    dataset_id: Option<&'a Identifier>,
    /// The family the instances are written as.
    family: AttributeType,
    /// The instances, in order.
    instances: Vec<AnsweredInstance<'a>>,
}

/// One instance, as a `lang` filter leaves it.
#[derive(Debug, Clone, Copy)]
enum AnsweredInstance<'a> {
    /// The instance as it is held.
    Held(&'a Attribute),
    /// A `LanguageProperty` answered as the Property clause 4.15 converts it
    /// to.
    Negotiated {
        /// The instance.
        instance: &'a Attribute,
        /// The text its language map offers for the filter.
        text: &'a LanguageMapValue,
    },
}

impl<'a> AnsweredInstance<'a> {
    /// `instance`, negotiated as `walk` asks.
    fn of(instance: &'a Attribute, walk: MemberWalk<'a>) -> AnsweredInstance<'a> {
        walk.negotiated(instance)
            .map_or(AnsweredInstance::Held(instance), |entry| AnsweredInstance::Negotiated {
                instance,
                text: entry.value,
            })
    }

    /// The family the instance is written as under `walk`.
    const fn family(self, walk: MemberWalk<'a>) -> AttributeType {
        match self {
            AnsweredInstance::Held(instance) => walk.written_family(instance.attribute_type()),
            AnsweredInstance::Negotiated { .. } => AttributeType::Property,
        }
    }

    /// The members the instance shares with every family.
    const fn common(self) -> &'a CommonAttributeFields {
        match self {
            AnsweredInstance::Held(instance) | AnsweredInstance::Negotiated { instance, .. } => instance.common(),
        }
    }
}

/// One object of the simplified representation.
struct ObjectBody<'o, 'a> {
    /// The object.
    object: &'o FamilyObject<'a>,
    /// The Temporal Property the query ran on.
    timeproperty: TimeProp,
    /// What the walk applies on the way.
    walk: MemberWalk<'a>,
}

impl Serialize for ObjectBody<'_, '_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let FamilyObject { dataset_id, family, instances } = self.object;
        let mut object = serializer.serialize_map(None)?;
        object.serialize_entry(keyword::TYPE_ALIAS, family)?;
        if let Some(dataset_id) = dataset_id
            && self.walk.keeps_instance_member(*family, InstanceMember::DatasetId)
        {
            object.serialize_entry(compact_properties::DATASET_ID, dataset_id)?;
        }
        object.serialize_entry(
            family.temporal_values_key(),
            &Pairs {
                instances,
                family: *family,
                timeproperty: self.timeproperty,
            },
        )?;
        object.end()
    }
}

/// The `[value, instant]` pairs of one object.
struct Pairs<'o, 'a> {
    /// The instances the pairs stand for.
    instances: &'o [AnsweredInstance<'a>],
    /// The family the pairs are written as.
    family: AttributeType,
    /// The Temporal Property the query ran on.
    timeproperty: TimeProp,
}

impl Serialize for Pairs<'_, '_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.instances.iter().map(|instance| Pair {
            instance: *instance,
            family: self.family,
            timeproperty: self.timeproperty,
        }))
    }
}

/// One `[value, instant]` pair.
struct Pair<'a> {
    /// The instance the pair stands for.
    instance: AnsweredInstance<'a>,
    /// The family the pair is written as.
    family: AttributeType,
    /// The Temporal Property the query ran on.
    timeproperty: TimeProp,
}

impl Serialize for Pair<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut pair = serializer.serialize_seq(Some(2))?;
        match self.instance {
            AnsweredInstance::Held(instance) => pair.serialize_element(&PairValue { instance, family: self.family })?,
            AnsweredInstance::Negotiated { text, .. } => pair.serialize_element(text)?,
        }
        pair.serialize_element(&instant(self.instance.common(), self.timeproperty).map(Instant))?;
        pair.end()
    }
}

/// The value half of one pair, read out of the instance's own member.
///
/// Three families wrap their value in a one-member object (clause 4.5.9's
/// `languageMaps`, `jsons` and `vocabs`); the rest carry it bare. A
/// `ListRelationship` is the one family whose bare value is not the member it
/// was read from: clause 4.5.9 gives its `objectLists` pairs "an ordered array
/// of Relationship objects (URIs)" (EXAMPLE 7 spells them as bare strings),
/// while its normalized `objectList` holds the `{"object": ...}` members clause
/// 4.5.22.2 mandates, so it is written in the concise form that holds bare URIs.
struct PairValue<'a> {
    /// The instance.
    instance: &'a Attribute,
    /// The family the pair is written as.
    family: AttributeType,
}

impl Serialize for PairValue<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let value = FamilyValue::current(self.instance, Reification::Concise).written_as(self.family);
        match self.family.simplified_value_encoding() {
            SimplifiedValueEncoding::Wrapped => {
                let mut wrapper = serializer.serialize_map(Some(1))?;
                wrapper.serialize_entry(self.family.compact_value_key(), &value)?;
                wrapper.end()
            }
            SimplifiedValueEncoding::Bare => value.serialize(serializer),
        }
    }
}

/// The instant a pair carries: the one on the Temporal Property the query ran
/// on, or a deletion's `deletedAt`.
fn instant(common: &CommonAttributeFields, timeproperty: TimeProp) -> Option<DateTime<Utc>> {
    match timeproperty {
        TimeProp::Observed => common.observed_at,
        TimeProp::Created => common.created_at,
        TimeProp::Modified => common.modified_at,
        TimeProp::Deleted => common.deleted_at,
    }
    .or(common.deleted_at)
}

/// An instant spelled with exactly the sub-second precision it carries.
struct Instant(DateTime<Utc>);

impl Serialize for Instant {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&instant_text(self.0))
    }
}
