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
//! query asks for, and without it by what the sources answered in one pass. The
//! passes of a query without `lastN` follow the window, whose length bounds
//! nothing, so no version is remembered from one to the next.

use andromeda_ngsi_ld_entity::{document::instance_document::InstanceDocument, history::instance_recency::InstanceRecency};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::temporal_document::TemporalDocument;
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
};

/// The entities whose versions a page stores are remembered, because a later page
/// may hold another.
#[derive(Debug, Clone, Copy)]
pub(super) enum LaterVersions<'p> {
    /// Every one: under `lastN` a source stopped short, and the rest of its answer
    /// may hold a part of an entity it has not answered yet.
    OfEvery,
    /// Those a source answered, whose parts held here take more pages.
    Of(&'p HashSet<Identifier>),
    /// None.
    OfNone,
}

impl LaterVersions<'_> {
    /// Whether the versions of the entity `entity_id` are remembered.
    fn may_come_of(self, entity_id: &Identifier) -> bool {
        match self {
            LaterVersions::OfEvery => true,
            LaterVersions::Of(answered) => answered.contains(entity_id),
            LaterVersions::OfNone => false,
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

    /// Remember the version `document` holds of each instance it names.
    fn remember(&mut self, document: &TemporalDocument) {
        for (name, instance) in document.instances() {
            let Some(instance_id) = instance.instance_id() else {
                continue;
            };
            let position = self.0.iter().position(|(held, _)| held == name).unwrap_or_else(|| {
                self.0.push((name.clone(), HashMap::new())); // clone: the versions outlive the page
                self.0.len() - 1
            });
            if let Some((_, versions)) = self.0.get_mut(position) {
                versions.insert(instance_id.clone(), InstanceRecency::of_document(instance)); // clone: the versions outlive the page
            }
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
    /// Whether versions of the entity `entity_id` are remembered.
    pub(super) fn hold(&self, entity_id: Option<&Identifier>) -> bool {
        entity_id.is_some_and(|entity_id| self.entities.contains_key(entity_id))
    }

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

    /// Remember the versions `documents` stores of the entities `later` says.
    pub(super) fn remember<'d>(&mut self, documents: impl IntoIterator<Item = &'d TemporalDocument>, later: LaterVersions<'_>) {
        for document in documents {
            if let Some(entity_id) = document.id().filter(|entity_id| later.may_come_of(entity_id)) {
                // clone: the versions outlive the page
                self.entities.entry(entity_id.clone()).or_default().remember(document);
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

    /// Whether the entities 1 and 2 are remembered once a page stored both under
    /// `later`.
    fn remembered(later: LaterVersions<'_>) -> [bool; 2] {
        let mut versions = StoredVersions::default();
        versions.remember(&[vehicle(1, 5), vehicle(2, 5)], later);
        [1, 2].map(|number| versions.hold(Some(&identifier(number))))
    }

    /// A version is remembered while a later page may hold another of its
    /// entity, and no longer than that.
    #[test]
    fn the_versions_of_the_entities_a_later_page_may_hold_are_remembered() {
        assert_eq!(remembered(LaterVersions::OfEvery), [true, true]);
        assert_eq!(remembered(LaterVersions::Of(&HashSet::from([identifier(2)]))), [false, true]);
        assert_eq!(remembered(LaterVersions::OfNone), [false, false]);
        let mut versions = StoredVersions::default();
        versions.remember(&[vehicle(1, 5), vehicle(2, 5)], LaterVersions::OfEvery);
        versions.forget(&[identifier(1)]);
        assert_eq!([1, 2].map(|number| versions.hold(Some(&identifier(number)))), [false, true]);
    }

    /// One `instanceId` names an instance of one entity: the version stored of
    /// vehicle 1 says nothing of vehicle 2. The one that replaces it is the
    /// stored version from then on.
    #[test]
    fn only_a_more_current_version_of_the_same_instance_is_stored_in_its_place() {
        let mut versions = StoredVersions::default();
        versions.remember(&[vehicle(1, 5)], LaterVersions::OfEvery);
        for (number, day, left, replacing) in [(1, 4, 0, 0), (1, 5, 0, 0), (1, 6, 0, 1), (1, 5, 0, 0), (2, 4, 1, 0)] {
            let mut page = [vehicle(number, day)];
            let later = versions.settle(&mut page);
            assert_eq!((page[0].instance_count(), later.len()), (left, replacing), "vehicle {number} on day {day}");
            versions.remember(&later, LaterVersions::OfEvery);
        }
    }
}
