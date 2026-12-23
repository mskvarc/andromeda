//! How far the capture of one snapshot temporal query is, across its passes
//! over the Context Sources (clauses 5.7.4.4 and 5.16.1.4).

use crate::executor::{merged_last_n::MergedLastN, source_parts::SourceParts, source_pass::SourcePass, split_verdict::SplitVerdict};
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
    /// The entities whose part held here every later pass reads on.
    pub(super) read_on: ReadOn,
}

/// Entities whose part held here is read a stretch in every pass.
#[derive(Default)]
pub(super) struct ReadOn {
    /// The entities, each once.
    pub(super) entity_ids: Vec<Identifier>,
    /// Those among them a split query's filters do not hold.
    exempt: HashSet<Identifier>,
}

impl ReadOn {
    /// Read `entity_ids` on, those `verdict` exempts as exempt.
    pub(super) fn extend(&mut self, entity_ids: Vec<Identifier>, verdict: &SplitVerdict) {
        // clone: a pass reads the exempt ones among its entities by their identifiers
        self.exempt
            .extend(entity_ids.iter().filter(|entity_id| verdict.contributed().contains(entity_id)).cloned());
        self.entity_ids.extend(entity_ids);
    }

    /// The verdict their parts held here are read under, whatever a later pass
    /// decides of the sources' parts: it keeps them all.
    pub(super) fn verdict(&self) -> SplitVerdict {
        SplitVerdict::keeping(self.exempt.clone()) // clone: every pass reads them under the same verdict
    }
}

impl CaptureProgress {
    /// The entities met so far, those `pass` answers among them.
    pub(super) fn met_with<'p>(&'p self, pass: &'p SourcePass) -> HashSet<&'p Identifier> {
        let mut entities = pass.identifiers();
        let waiting = self.parts.entities().chain(self.selecting.entities()).chain(&self.read_on.entity_ids);
        entities.extend(self.captured.iter().chain(waiting));
        entities
    }

    /// The contributed entities `pass` answers and `verdict` keeps that the
    /// capture holds nothing of, whose part held here the pass reads over its
    /// own window.
    ///
    /// An entity met by an earlier pass was captured with its part held here, or
    /// its local read listed no part of it there; an entity no source
    /// contributed to was decided by the local read.
    pub(super) fn joining(&self, pass: &SourcePass, verdict: &SplitVerdict) -> Vec<Identifier> {
        let read_on: HashSet<&Identifier> = self.read_on.entity_ids.iter().collect();
        let met = |entity_id: &Identifier| self.captured.contains(entity_id) || self.parts.hold(entity_id) || read_on.contains(entity_id);
        pass.identifiers()
            .into_iter()
            .filter(|entity_id| verdict.contributed().contains(entity_id) && verdict.keeps(entity_id) && !met(entity_id))
            .cloned() // clone: the pass still holds what it answered of them
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::executor::{
        capture_progress::CaptureProgress,
        history_fixture::{answer, identifier, vehicle},
        source_pass::SourcePass,
        split_verdict::SplitVerdict,
    };
    use andromeda_federation::outcome::ForwardedTemporalEntities;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use pretty_assertions::assert_eq;
    use std::collections::HashSet;

    fn answered(numbers: &[u32]) -> ForwardedTemporalEntities {
        answer(numbers.iter().map(|number| vehicle(*number, "Vehicle", &[1], false)).collect())
    }

    fn kept(numbers: &[u32]) -> SplitVerdict {
        SplitVerdict::keeping(numbers.iter().copied().map(identifier).collect())
    }

    /// A capture that stored vehicle 1, holds an answer of vehicle 2 and of 3
    /// asked for beside the query, and reads vehicle 4 on.
    fn progress() -> CaptureProgress {
        let mut progress = CaptureProgress::default();
        progress.captured.insert(identifier(1));
        progress.parts.gather([answered(&[2])]);
        progress.selecting.gather([answered(&[3])]);
        progress.read_on.extend(vec![identifier(4)], &kept(&[4]));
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

    /// A resumed pass reads the part held here of a contributed entity the
    /// capture holds nothing of, once however many sources answered it; one an
    /// earlier pass met was captured with that part, or is read on.
    #[test]
    fn a_resumed_pass_reads_the_local_part_of_a_new_contribution_alone() {
        let progress = progress();
        let pass = SourcePass::answering(vec![answered(&[1, 2, 4, 5, 6]), answered(&[5])], 10);
        assert_eq!(progress.joining(&pass, &kept(&[1, 2, 4, 5])), [identifier(5)]);
    }

    /// A pass whose holders decided their own filters reads no local part:
    /// the local read decided every local entity on the first pass.
    #[test]
    fn a_pass_of_holders_deciding_their_own_filters_reads_no_local_part() {
        let pass = SourcePass::answering(vec![answered(&[5])], 10);
        assert_eq!(progress().joining(&pass, &SplitVerdict::default()), Vec::<Identifier>::new());
    }

    /// The parts held here are read on under the verdict of the pass that first
    /// read them, the entities no source contributed to under none.
    #[test]
    fn the_entities_read_on_stay_exempt_as_they_were_first_read() {
        let mut progress = CaptureProgress::default();
        progress.read_on.extend(vec![identifier(1), identifier(2)], &kept(&[1]));
        let verdict = progress.read_on.verdict();
        let exempt: HashSet<Identifier> = verdict.contributed().as_slice().iter().cloned().collect();
        assert_eq!(exempt, [identifier(1)].into_iter().collect());
        assert!(verdict.keeps(&identifier(1)) && verdict.keeps(&identifier(2)));
    }
}
