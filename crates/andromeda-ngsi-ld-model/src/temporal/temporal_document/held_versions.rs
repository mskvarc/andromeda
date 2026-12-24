//! The versions a store holds of the instances other holders answered, where the
//! part it answers with may lack one (clauses 4.5.5.3, 5.7.3.4 and 5.7.4.4).
//!
//! The merge settles the versions of an instance before the `datasetId`s and
//! `lastN` leave any instance out. A store applies both to its own part as it
//! reads it, so a version of a dataset the request does not name is not in the
//! part, and another holder's older version of the same instance would stand. The
//! version held is therefore looked up, and the answered one that it stands in
//! place of joins nothing.

use crate::temporal::temporal_document::TemporalDocument;
use andromeda_ngsi_ld_entity::{document::instance_document::InstanceDocument, history::instance_recency::InstanceRecency};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use std::collections::HashMap;

/// The versions held of the instances of several entities, by the entity.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HeldVersions(HashMap<Identifier, EntityVersions>);

/// The versions held of the instances of one entity, by their Attribute and
/// their `instanceId`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EntityVersions(HashMap<AttributeName, HashMap<Identifier, InstanceRecency>>);

impl HeldVersions {
    /// Add `version`, held of the Attribute `attribute_name` of the entity
    /// `entity_id`.
    pub fn add(&mut self, entity_id: &Identifier, attribute_name: &AttributeName, version: &InstanceDocument) {
        // clone: the versions outlive the read they are taken from
        self.0.entry(entity_id.clone()).or_default().add(attribute_name, version);
    }

    /// Leave out of `part`, what another holder answered of an entity, every
    /// instance a held version stands in place of.
    pub fn settle(&self, part: &mut TemporalDocument) {
        if let Some(versions) = part.id().and_then(|entity_id| self.0.get(entity_id)) {
            versions.settle(part);
        }
    }

    /// Whether a held version stands in place of any instance of `part`, what
    /// another holder answered of an entity.
    #[must_use]
    pub fn stand_in(&self, part: &TemporalDocument) -> bool {
        let versions = part.id().and_then(|entity_id| self.0.get(entity_id));
        versions.is_some_and(|versions| part.instances().any(|(name, instance)| versions.stand_in_place_of(name, instance)))
    }

    /// The versions held of the instances of the entity `entity_id`.
    pub(super) fn of_entity(&self, entity_id: Option<&Identifier>) -> Option<&EntityVersions> {
        self.0.get(entity_id?)
    }

    /// Whether `instance`, another holder's of the Attribute `attribute_name` of
    /// the entity `entity_id`, stands in place of the version held of it.
    #[must_use]
    pub fn give_way_to(&self, entity_id: &Identifier, attribute_name: &AttributeName, instance: &InstanceDocument) -> bool {
        let held = self.0.get(entity_id).and_then(|versions| versions.of(attribute_name, instance));
        held.is_some_and(|held| held.gives_way_to(&InstanceRecency::of_document(instance)))
    }
}

impl EntityVersions {
    /// Add `version`, held of the Attribute `attribute_name`. One without an
    /// `instanceId` is a version of no other.
    pub fn add(&mut self, attribute_name: &AttributeName, version: &InstanceDocument) {
        let Some(instance_id) = version.instance_id() else {
            return;
        };
        // clone: the versions outlive the read they are taken from
        let of_attribute = self.0.entry(attribute_name.clone()).or_default();
        let recency = InstanceRecency::of_document(version);
        let held = of_attribute.entry(instance_id.clone()).or_insert(recency);
        if held.gives_way_to(&recency) {
            *held = recency;
        }
    }

    /// Leave out of `part`, what another holder answered of the entity, every
    /// instance a held version stands in place of.
    pub fn settle(&self, part: &mut TemporalDocument) {
        part.narrow_instances(|name, instance| !self.stand_in_place_of(name, instance));
    }

    /// Whether a held version stands in place of `instance`, another holder's of
    /// the Attribute `attribute_name`.
    fn stand_in_place_of(&self, attribute_name: &AttributeName, instance: &InstanceDocument) -> bool {
        instance
            .instance_id()
            .is_some_and(|instance_id| self.stand_over(attribute_name, instance_id, instance))
    }

    /// Whether the version held of the instance `instance_id` names stands in place
    /// of `record`, another holder's record of it, which may carry no name.
    #[must_use]
    pub fn stand_over(&self, attribute_name: &AttributeName, instance_id: &Identifier, record: &InstanceDocument) -> bool {
        self.named(attribute_name, instance_id)
            .is_some_and(|held| !held.gives_way_to(&InstanceRecency::of_document(record)))
    }

    /// The instants the version held of `instance`, of `attribute_name`, is
    /// ordered by.
    fn of(&self, attribute_name: &AttributeName, instance: &InstanceDocument) -> Option<&InstanceRecency> {
        self.named(attribute_name, instance.instance_id()?)
    }

    /// The instants the version held of the instance `instance_id` names, of
    /// `attribute_name`, is ordered by.
    fn named(&self, attribute_name: &AttributeName, instance_id: &Identifier) -> Option<&InstanceRecency> {
        self.0.get(attribute_name)?.get(instance_id)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        entity_system_times::EntitySystemTimes,
        temporal::temporal_document::{TemporalDocument, held_versions::HeldVersions},
    };
    use andromeda_ngsi_ld_entity::document::{EntityDocument, attribute_member::AttributeMember, instance_document::InstanceDocument, slot::Slot};
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, time::system_instant::SystemInstant};
    use indexmap::IndexMap;
    use pretty_assertions::assert_eq;

    fn vehicle(number: u32) -> Identifier {
        format!("urn:ngsi-ld:Vehicle:{number}").parse().expect("an identifier")
    }

    fn attribute(term: &str) -> AttributeName {
        format!("https://example.com/{term}").parse().expect("an attribute name")
    }

    /// The version of the instance `id` observed on `day` of January, modified on
    /// `modified` of February.
    fn version(id: &str, day: u32, modified: u32) -> InstanceDocument {
        InstanceDocument::builder()
            .observed_at(Some(Slot::Set(format!("2024-01-{day:02}T00:00:00Z").parse().expect("an instant"))))
            .modified_at(Some(format!("2024-02-{modified:02}T00:00:00Z").parse::<SystemInstant>().expect("an instant")))
            .instance_id(Some(id.parse::<Identifier>().expect("an identifier")))
            .build()
    }

    /// What a holder answered of the vehicle `number`.
    fn answered(number: u32, attributes: Vec<(&str, Vec<InstanceDocument>)>) -> TemporalDocument {
        let attributes = attributes
            .into_iter()
            .map(|(term, instances)| (attribute(term), AttributeMember::Instances(instances)))
            .collect();
        TemporalDocument::new(
            EntityDocument::new(Some(vehicle(number)), Vec::new(), None, None, attributes),
            EntitySystemTimes::default(),
            IndexMap::new(),
        )
    }

    /// Clause 4.5.5.3: an `observedAt` decides before a `modifiedAt`, and of two
    /// versions neither tells apart the held one stays, as in the merge.
    #[test]
    fn an_answered_version_no_later_than_the_held_one_is_left_out() {
        for (observed, modified, stands) in [(1, 9, false), (2, 1, false), (2, 2, false), (2, 3, true), (3, 1, true)] {
            let mut held = HeldVersions::default();
            held.add(&vehicle(1), &attribute("speed"), &version("urn:i:1", 2, 2));
            let answer = version("urn:i:1", observed, modified);
            assert_eq!(held.give_way_to(&vehicle(1), &attribute("speed"), &answer), stands, "{observed}, {modified}");
            let mut part = answered(1, vec![("speed", vec![answer, version("urn:i:2", 1, 1)])]);
            assert_eq!(held.stand_in(&part), !stands, "{observed}, {modified}");
            held.settle(&mut part);
            assert_eq!(part.instance_count(), 1 + usize::from(stands), "{observed}, {modified}");
        }
    }

    /// An `instanceId` names an instance of one Attribute of one entity, and an
    /// Attribute left without an instance is none of the answer.
    #[test]
    fn a_version_replaces_no_instance_of_another_attribute_or_entity() {
        let mut held = HeldVersions::default();
        held.add(&vehicle(1), &attribute("speed"), &version("urn:i:1", 9, 9));
        let of_both = |number| {
            answered(
                number,
                vec![("speed", vec![version("urn:i:1", 1, 1)]), ("fuel", vec![version("urn:i:1", 1, 1)])],
            )
        };
        let (mut own, mut other) = (of_both(1), of_both(2));
        held.settle(&mut own);
        held.settle(&mut other);
        assert_eq!(own.entity().attributes().keys().collect::<Vec<_>>(), [&attribute("fuel")]);
        assert_eq!(other, of_both(2));
    }

    #[test]
    fn the_more_current_of_two_versions_held_decides() {
        for order in [[(1, 1), (5, 1)], [(5, 1), (1, 1)]] {
            let mut held = HeldVersions::default();
            for (observed, modified) in order {
                held.add(&vehicle(1), &attribute("speed"), &version("urn:i:1", observed, modified));
            }
            assert!(!held.give_way_to(&vehicle(1), &attribute("speed"), &version("urn:i:1", 3, 3)));
        }
    }
}
