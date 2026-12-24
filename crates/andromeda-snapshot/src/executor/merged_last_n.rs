//! The `lastN` of a captured query over the merged entities (clause 5.7.4.4).
//!
//! Clause 5.7.4.4 includes "only the Attribute instances (up to lastN)" once the
//! results of the Context Sources are merged, and Query Temporal Evolution of
//! Entities holds every entity of a collection a source answered an entity of to
//! it. The pages of a capture settle an entity from its most recent instance on,
//! so each keeps what the more recent ones left room for, and nothing stored is
//! taken back. An instance a more recent page stored in another version is not
//! among those a page brings here, so it counts once. Where the branch holds what
//! another query of the Snapshot stored, that alone doesn't say whether this one
//! met the instance, so those it met are remembered, no more than `lastN` of each
//! Attribute, until every page of the entity is stored.

use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::temporal_document::{TemporalDocument, last_instances::KeptInstances};
use std::{
    collections::{HashMap, HashSet},
    num::NonZeroU32,
};

/// The merged entities of a capture, held to the query's `lastN`.
#[derive(Debug)]
pub(super) struct MergedLastN {
    /// The `lastN` the query asked for.
    last_n: NonZeroU32,
    /// The Temporal Property the instances are ordered by.
    timeproperty: TimeProp,
    /// The instances kept of each attribute of the entities a page held.
    kept: HashMap<Identifier, KeptInstances>,
    /// The `instanceId`s of those instances, by the identifiers the branch holds
    /// them by, of the entities another query stored.
    counted: HashMap<Identifier, HashSet<Identifier>>,
}

impl MergedLastN {
    /// No entity yet, of a query asking for `last_n` instances on
    /// `timeproperty`.
    pub(super) fn new(last_n: NonZeroU32, timeproperty: TimeProp) -> MergedLastN {
        MergedLastN {
            last_n,
            timeproperty,
            kept: HashMap::new(),
            counted: HashMap::new(),
        }
    }

    /// Keep of `document`, the next page of a merged entity, the instances among
    /// the last `lastN` of their attribute.
    pub(super) fn cut(&mut self, document: &mut TemporalDocument) {
        if let Some(entity_id) = document.id().cloned() {
            document.keep_last_after(self.kept.entry(entity_id).or_default(), self.timeproperty, self.last_n);
        }
    }

    /// Whether the query kept the instance `instance_id` of the entity
    /// `entity_id`, which another query stored too.
    pub(super) fn counted(&self, entity_id: &Identifier, instance_id: &Identifier) -> bool {
        self.counted.get(entity_id).is_some_and(|counted| counted.contains(instance_id))
    }

    /// Remember that the query kept the instances `instance_ids` of the entity
    /// `entity_id`, which another query stored too.
    pub(super) fn count(&mut self, entity_id: Identifier, instance_ids: impl IntoIterator<Item = Identifier>) {
        self.counted.entry(entity_id).or_default().extend(instance_ids);
    }

    /// Forget the entities `entity_ids`, every page of which is stored.
    pub(super) fn forget(&mut self, entity_ids: &[Identifier]) {
        for entity_id in entity_ids {
            self.kept.remove(entity_id);
            self.counted.remove(entity_id);
        }
    }

    /// Whether nothing of an entity is held.
    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.kept.is_empty() && self.counted.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use crate::executor::{
        history_fixture::{held, vehicle},
        merged_last_n::MergedLastN,
    };
    use andromeda_ngsi_ld_lexicon::time_prop::TimeProp;
    use andromeda_ngsi_ld_model::temporal::temporal_document::TemporalDocument;
    use pretty_assertions::assert_eq;
    use std::num::NonZeroU32;

    /// Clause 5.7.4.4: the pages of an entity keep its last n instances together.
    #[test]
    fn the_pages_of_an_entity_keep_its_last_n_instances_together() {
        let mut merged = MergedLastN::new(NonZeroU32::new(3).expect("a positive lastN"), TimeProp::Observed);
        let mut cut = |mut page: Vec<TemporalDocument>| -> Vec<Vec<u32>> {
            for document in &mut page {
                merged.cut(document);
            }
            page.iter().map(|document| held(document).0).collect()
        };
        assert_eq!(cut(vec![vehicle(1, "Vehicle", &[8, 9], false)]), [vec![8, 9]]);
        assert_eq!(
            cut(vec![vehicle(1, "Vehicle", &[5, 6], false), vehicle(2, "Vehicle", &[2], false)]),
            [vec![6], vec![2]]
        );
        assert_eq!(
            cut(vec![vehicle(1, "Vehicle", &[3, 4], false), vehicle(2, "Vehicle", &[1], false)]),
            [vec![], vec![1]]
        );
    }
}
