//! How far the capture of one snapshot temporal query is, across its passes
//! over the Context Sources (clauses 5.7.4.4 and 5.16.1.4).

use crate::executor::{merged_last_n::MergedLastN, source_parts::SourceParts, source_pass::SourcePass, stored_versions::StoredVersions};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use std::collections::HashSet;

/// What a capture stored of its query's result, and what a later page or pass
/// is still to store.
#[derive(Default)]
pub(super) struct CaptureProgress {
    /// Every entity a page stored.
    pub(super) captured: HashSet<Identifier>,
    /// What the sources answered and no page stored yet.
    pub(super) parts: SourceParts,
    /// The latest listed instances the sources were asked for beside the query,
    /// for its `attrs` to select the entities by. They are no part of an entity
    /// a page stored.
    pub(super) selecting: SourceParts,
    /// The merged entities held to the query's `lastN`; `None` for a query
    /// without one, and for one no source contributed an entity to, whose
    /// entities this broker's own read holds to it.
    pub(super) last_n: Option<MergedLastN>,
    /// The versions stored of the instances a later page may hold in another one.
    pub(super) versions: StoredVersions,
    /// The entities whose part held here every later pass reads a stretch of,
    /// each once.
    pub(super) read_on: Vec<Identifier>,
}

impl CaptureProgress {
    /// The entities met so far, those `pass` answers among them.
    pub(super) fn met_with<'p>(&'p self, pass: &'p SourcePass) -> HashSet<&'p Identifier> {
        let mut entities = pass.identifiers();
        let waiting = self.parts.entities().chain(self.selecting.entities()).chain(&self.read_on);
        entities.extend(self.captured.iter().chain(waiting));
        entities
    }
}

#[cfg(test)]
mod tests {
    use crate::executor::{
        capture_progress::CaptureProgress,
        history_fixture::{answer, identifier, vehicle},
        source_pass::SourcePass,
    };
    use andromeda_federation::outcome::ForwardedTemporalEntities;
    use pretty_assertions::assert_eq;

    fn answered(numbers: &[u32]) -> ForwardedTemporalEntities {
        answer(numbers.iter().map(|number| vehicle(*number, "Vehicle", &[1], false)).collect())
    }

    /// A capture that stored vehicle 1, holds an answer of vehicle 2 and of 3
    /// asked for beside the query, and reads vehicle 4 on.
    fn progress() -> CaptureProgress {
        let mut progress = CaptureProgress::default();
        progress.captured.insert(identifier(1));
        progress.parts.gather([answered(&[2])]);
        progress.selecting.gather([answered(&[3])]);
        progress.read_on.push(identifier(4));
        progress
    }

    /// Clause 4.12 counts an entity once, however far the capture is with it.
    #[test]
    fn the_collection_counts_every_entity_met_once() {
        let progress = progress();
        let met = |numbers: &[u32]| progress.met_with(&SourcePass::answering(vec![answered(numbers)], 10)).len();
        assert_eq!(met(&[]), 4);
        assert_eq!(met(&[1, 2, 3, 4]), 4);
        assert_eq!(met(&[5, 1]), 5);
    }
}
