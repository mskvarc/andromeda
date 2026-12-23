//! The versions a capture stored of the instances a later page may hold in
//! another one (clauses 4.5.5.3, 5.7.4.4 and 5.16.1.4).
//!
//! Two holders can have one instance under one `instanceId` with different data,
//! and clause 4.5.5.3 provides the one observed later, or else the one modified
//! later. The merge settles two versions that meet on a page. Of two on
//! different pages the later page would win, whatever it holds: a write into the
//! Snapshot's branch replaces the instance its `instanceId` names, as every
//! write of a Temporal Evolution does, and dates it at the write, so the branch
//! can't tell when a holder modified it. The capture therefore settles them
//! before it writes.
//!
//! What it remembers of an instance is its `instanceId` and the two instants the
//! clause orders by. An instance without an `instanceId` is no version of
//! another. What is remembered is bounded: under `lastN` by the instances the
//! query asks for, and without it by what the sources answered in one pass.
//! This broker holds one version of an instance, so of two on the pages of a
//! pass one is a source's. The passes of a query without `lastN` follow the
//! window, whose length bounds nothing, so no version is remembered from one to
//! the next. On `observedAt` the order of the pages decides as clause 4.5.5.3
//! does, and nothing is remembered at all.

use andromeda_ngsi_ld_entity::{document::instance_document::InstanceDocument, history::instance_recency::InstanceRecency};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::temporal_document::TemporalDocument;
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
};

/// Which of the versions a page stores are remembered, because a later page may
/// hold another.
#[derive(Debug, Clone, Copy)]
pub(super) enum LaterVersions<'p> {
    /// Every one: under `lastN` a source stopped short, and the rest of its answer
    /// may hold a part of an entity it has not answered yet.
    Everything,
    /// Those of the entities a source answered, whose parts held here take more
    /// pages.
    Entities(&'p HashSet<Identifier>),
    /// Those of the instances the sources answered, by `instanceId`.
    Instances(&'p HashSet<Identifier>),
    /// None.
    Nothing,
}

impl LaterVersions<'_> {
    /// Whether the version of the instance `instance_id` of the entity
    /// `entity_id` is remembered.
    fn may_come_of(self, entity_id: &Identifier, instance_id: &Identifier) -> bool {
        match self {
            LaterVersions::Everything => true,
            LaterVersions::Entities(answered) => answered.contains(entity_id),
            LaterVersions::Instances(answered) => answered.contains(instance_id),
            LaterVersions::Nothing => false,
        }
    }
}

/// The stored versions of the instances of one entity, by attribute.
#[derive(Debug, Default)]
struct EntityVersions(Vec<(AttributeName, HashMap<Identifier, InstanceRecency>)>);

impl EntityVersions {
    /// How `instance`, of the attribute `name`, orders against the version of it
    /// that is stored; `None` where none is.
    fn order(&self, name: &AttributeName, instance: &InstanceDocument) -> Option<Ordering> {
        let (_, versions) = self.0.iter().find(|(held, _)| held == name)?;
        let stored = versions.get(instance.instance_id()?)?;
        Some(InstanceRecency::of_document(instance).order(stored))
    }

    /// Remember `version`, the one stored of the instance `instance_id` of the
    /// attribute `name`.
    fn remember(&mut self, name: &AttributeName, instance_id: &Identifier, version: InstanceRecency) {
        let position = self.0.iter().position(|(held, _)| held == name).unwrap_or_else(|| {
            self.0.push((name.clone(), HashMap::new())); // clone: the versions outlive the page
            self.0.len() - 1
        });
        if let Some((_, versions)) = self.0.get_mut(position) {
            versions.insert(instance_id.clone(), version); // clone: the versions outlive the page
        }
    }
}

/// The versions the pages of a capture stored, of the entities a later one may
/// hold another of.
#[derive(Debug, Default)]
pub(super) struct StoredVersions {
    /// The versions of each entity.
    entities: HashMap<Identifier, EntityVersions>,
}

impl StoredVersions {
    /// Leave out of `documents`, the next page, every instance a version of
    /// which is stored, and return the ones more current than that, to be stored
    /// in its place.
    pub(super) fn settle(&self, documents: &mut [TemporalDocument]) -> Vec<TemporalDocument> {
        let mut replacing = Vec::new();
        for document in documents {
            let Some(stored) = document.id().and_then(|entity_id| self.entities.get(entity_id)) else {
                continue;
            };
            let is_later = |name: &AttributeName, instance: &InstanceDocument| stored.order(name, instance) == Some(Ordering::Greater);
            if document.instances().any(|(name, instance)| is_later(name, instance)) {
                let mut later = document.clone(); // clone: the page stores its other instances beside the ones that replace a stored one
                later.retain_instances(is_later);
                replacing.push(later);
            }
            document.retain_instances(|name, instance| stored.order(name, instance).is_none());
        }
        replacing
    }

    /// Remember the versions `documents` stores, those `later` says.
    pub(super) fn remember<'d>(&mut self, documents: impl IntoIterator<Item = &'d TemporalDocument>, later: LaterVersions<'_>) {
        for document in documents {
            let Some(entity_id) = document.id() else {
                continue;
            };
            for (name, instance) in document.instances() {
                if let Some(instance_id) = instance.instance_id().filter(|instance_id| later.may_come_of(entity_id, instance_id)) {
                    // clone: the versions outlive the page
                    let versions = self.entities.entry(entity_id.clone()).or_default();
                    versions.remember(name, instance_id, InstanceRecency::of_document(instance));
                }
            }
        }
    }

    /// Forget the versions of `entity_ids`, once no page remembered for is left.
    pub(super) fn forget(&mut self, entity_ids: &[Identifier]) {
        for entity_id in entity_ids {
            self.entities.remove(entity_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::executor::{
        history_fixture::{identifier, recorded},
        stored_versions::{LaterVersions, StoredVersions},
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::temporal::temporal_document::TemporalDocument;
    use pretty_assertions::assert_eq;
    use sonic_rs::json;
    use std::collections::HashSet;

    /// Vehicle `number` with one speed observed on `day`, named `x`.
    fn vehicle(number: u32, day: u32) -> TemporalDocument {
        recorded(
            number,
            &json!({"https://example.com/speed": [{
                "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
                "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 1}],
                "https://uri.etsi.org/ngsi-ld/observedAt": [{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": format!("2024-01-{day:02}T00:00:00Z")}],
                "https://uri.etsi.org/ngsi-ld/instanceId": [{"@id": "urn:ngsi-ld:instance:x"}]
            }]}),
        )
    }

    /// Whether the versions a page stored of the vehicles 1 and 2 are still
    /// remembered in `versions`: the same version again is left out.
    fn remembered(versions: &StoredVersions) -> [bool; 2] {
        [1, 2].map(|number| {
            let mut page = [vehicle(number, 5)];
            versions.settle(&mut page);
            page[0].instance_count() == 0
        })
    }

    /// A version is remembered while a later page may hold another of its
    /// instance, and no longer than that.
    #[test]
    fn the_versions_of_the_instances_a_later_page_may_hold_are_remembered() {
        let instance: Identifier = "urn:ngsi-ld:instance:x".parse().expect("a valid identifier");
        for (later, kept) in [
            (LaterVersions::Everything, [true, true]),
            (LaterVersions::Entities(&HashSet::from([identifier(2)])), [false, true]),
            (LaterVersions::Instances(&HashSet::from([instance])), [true, true]),
            (LaterVersions::Instances(&HashSet::from([identifier(2)])), [false, false]),
            (LaterVersions::Nothing, [false, false]),
        ] {
            let mut versions = StoredVersions::default();
            versions.remember(&[vehicle(1, 5), vehicle(2, 5)], later);
            assert_eq!(remembered(&versions), kept, "{later:?}");
            versions.forget(&[identifier(1)]);
            assert_eq!(remembered(&versions), [false, kept[1]], "{later:?}");
        }
    }

    /// One `instanceId` names an instance of one entity: the version stored of
    /// vehicle 1 says nothing of vehicle 2. The one that replaces it is the
    /// stored version from then on.
    #[test]
    fn only_a_more_current_version_of_the_same_instance_is_stored_in_its_place() {
        let mut versions = StoredVersions::default();
        versions.remember(&[vehicle(1, 5)], LaterVersions::Everything);
        for (number, day, left, replacing) in [(1, 4, 0, 0), (1, 5, 0, 0), (1, 6, 0, 1), (1, 5, 0, 0), (2, 4, 1, 0)] {
            let mut page = [vehicle(number, day)];
            let later = versions.settle(&mut page);
            assert_eq!((page[0].instance_count(), later.len()), (left, replacing), "vehicle {number} on day {day}");
            versions.remember(&later, LaterVersions::Everything);
        }
    }
}
