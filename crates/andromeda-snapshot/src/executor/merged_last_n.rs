//! The `lastN` of a captured query over the merged entities (clause 5.7.4.4).
//!
//! Clause 5.7.4.4 includes "only the Attribute instances (up to lastN)" once the
//! results of the Context Sources are merged, and Query Temporal Evolution of
//! Entities holds every entity of a collection a source answered an entity of to
//! it. The pages of a capture settle an entity from its most recent instance on,
//! so each keeps what the more recent ones left room for, and nothing stored is
//! taken back. An instance a more recent page stored in another version is not
//! among those a page brings here, so it counts once.

use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::temporal_document::{TemporalDocument, last_instances::KeptInstances};
use std::{collections::HashMap, num::NonZeroU32};

/// The merged entities of a capture, held to the query's `lastN`.
#[derive(Debug)]
pub(super) struct MergedLastN {
    /// The `lastN` the query asked for.
    last_n: NonZeroU32,
    /// The Temporal Property the instances are ordered by.
    timeproperty: TimeProp,
    /// The instances kept of each attribute of the entities a page held.
    kept: HashMap<Identifier, KeptInstances>,
}

impl MergedLastN {
    /// No entity yet, of a query asking for `last_n` instances on
    /// `timeproperty`.
    pub(super) fn new(last_n: NonZeroU32, timeproperty: TimeProp) -> MergedLastN {
        MergedLastN {
            last_n,
            timeproperty,
            kept: HashMap::new(),
        }
    }

    /// Keep of `documents`, the next page of merged entities, the instances
    /// among the last `lastN` of their attribute.
    pub(super) fn cut(&mut self, documents: &mut [TemporalDocument]) {
        for document in documents {
            if let Some(entity_id) = document.id().cloned() {
                document.keep_last_after(self.kept.entry(entity_id).or_default(), self.timeproperty, self.last_n);
            }
        }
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
            merged.cut(&mut page);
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
