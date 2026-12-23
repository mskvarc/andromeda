//! The `lastN` of a captured query over the merged entities (clause 5.7.4.4).
//!
//! Clause 5.7.4.4 includes "only the Attribute instances (up to lastN)" once the
//! results of the Context Sources are merged, and Query Temporal Evolution of
//! Entities holds every entity of a collection a source answered an entity of to
//! it. The pages of a capture settle an entity from its most recent instance on,
//! so each keeps what the more recent ones left room for, and nothing stored is
//! taken back. An instance a more recent page stored in another version is not
//! among those a page brings here, so it counts once.

use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::temporal_document::{TemporalDocument, last_instances::KeptInstances};
use std::{
    collections::{HashMap, hash_map::Entry},
    num::NonZeroU32,
};

/// What the pages of a capture stored of one merged entity.
#[derive(Debug, Default)]
struct MergedEntity {
    /// The instances kept of each attribute.
    kept: KeptInstances,
    /// The types its parts named.
    types: Vec<EntityTypeName>,
}

/// The merged entities of a capture, held to the query's `lastN`.
#[derive(Debug)]
pub(super) struct MergedLastN {
    /// The `lastN` the query asked for.
    last_n: NonZeroU32,
    /// The Temporal Property the instances are ordered by.
    timeproperty: TimeProp,
    /// The entities a page held.
    entities: HashMap<Identifier, MergedEntity>,
}

impl MergedLastN {
    /// No entity yet, of a query asking for `last_n` instances on
    /// `timeproperty`.
    pub(super) fn new(last_n: NonZeroU32, timeproperty: TimeProp) -> MergedLastN {
        MergedLastN {
            last_n,
            timeproperty,
            entities: HashMap::new(),
        }
    }

    /// Keep of `documents`, the next page of merged entities, the instances
    /// among the last `lastN` of their attribute, and leave out an entity an
    /// earlier page held that this one adds neither an instance nor a type to.
    pub(super) fn cut(&mut self, documents: &mut Vec<TemporalDocument>) {
        documents.retain_mut(|document| {
            let Some(entity_id) = document.id().cloned() else {
                return true;
            };
            let (met, entity) = match self.entities.entry(entity_id) {
                Entry::Occupied(held) => (true, held.into_mut()),
                Entry::Vacant(new) => (false, new.insert(MergedEntity::default())),
            };
            document.keep_last_after(&mut entity.kept, self.timeproperty, self.last_n);
            let named = entity.types.len();
            for name in document.types() {
                if !entity.types.contains(name) {
                    entity.types.push(name.clone()); // clone: the types outlive the page they were named on
                }
            }
            !met || document.instance_count() > 0 || entity.types.len() > named
        });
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

    /// Clause 5.7.4.4: the pages of an entity keep its last n instances together,
    /// and one that adds neither an instance nor a type is not stored. A type
    /// the older part alone names is of the merged entity all the same (clause
    /// 4.16).
    #[test]
    fn the_pages_of_an_entity_keep_its_last_n_instances_together() {
        let mut merged = MergedLastN::new(NonZeroU32::new(3).expect("a positive lastN"), TimeProp::Observed);
        let mut cut = |page: Vec<TemporalDocument>| -> Vec<(usize, Vec<u32>)> {
            let mut page = page;
            merged.cut(&mut page);
            page.iter().map(|document| (document.types().len(), held(document).0)).collect()
        };
        assert_eq!(cut(vec![vehicle(1, "Vehicle", &[8, 9], false)]), [(1, vec![8, 9])]);
        assert_eq!(
            cut(vec![vehicle(1, "Vehicle", &[5, 6], false), vehicle(2, "Vehicle", &[], false)]),
            [(1, vec![6]), (1, vec![])]
        );
        assert_eq!(cut(vec![vehicle(1, "Vehicle", &[3, 4], false), vehicle(2, "Vehicle", &[], false)]), []);
        assert_eq!(cut(vec![vehicle(1, "Car", &[1], false)]), [(1, vec![])]);
    }
}
