//! Who decided which entities the filters of a temporal query keep, and what the
//! `EntityMap` of the query learns from it (clauses 4.3.6.7, 5.5.9.3 and 5.7.4.4).

use crate::temporal::whole_range_cut::WholeRangeCut;
use andromeda_entity_map::recording::PageMatches;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::page_reach::PageReach;
use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailure;
use andromeda_temporal::{service::TemporalRange, split_settlement::SplitSettlement};
use std::collections::HashSet;

/// Who decided which entities the value, geo and scope filters keep.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FilterDecision {
    /// Each holder, over the part it holds.
    ByEachHolder,
    /// This broker, over the merged parts of the entities the sources contributed
    /// to, and its store over the others.
    OverTheMerge {
        /// The entities the filters kept that the merge holds nothing to answer of.
        unrendered: Vec<Identifier>,
    },
    /// Nobody: a source left a Linked Entity unanswered that a hop of `q` reads, so
    /// an entity that fails the hop may match once it answers.
    Open,
}

/// How much of the history held here the merge was made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LocalExtent {
    /// Every entity that matches here, over all of the window.
    Whole,
    /// Some of them, or a part that ends before the window does. An entity without an
    /// instance before that end is in none of what was merged (clause 6.3.10).
    CutShort,
}

impl LocalExtent {
    /// How much a local read holds that was cut short at `range`, goes on past its
    /// rows as `reach` says, and is held to the part of the window `cut` leaves.
    pub(super) const fn of(range: Option<&TemporalRange>, reach: PageReach, cut: Option<&WholeRangeCut>) -> LocalExtent {
        match (range, reach, cut) {
            (None, PageReach::Exhausted, None) => LocalExtent::Whole,
            (None | Some(_), PageReach::Exhausted | PageReach::Continues, None | Some(_)) => LocalExtent::CutShort,
        }
    }
}

impl FilterDecision {
    /// The decision `settlement` says, `None` where no source contributed an
    /// entity. `rendered` are the entities it kept that were rendered apart from the
    /// merge, `None` where the merge renders them itself.
    pub(super) fn of(settlement: Option<&SplitSettlement>, rendered: Option<&[TemporalHistory]>) -> FilterDecision {
        let Some(settlement) = settlement else {
            return FilterDecision::ByEachHolder;
        };
        if settlement.incomplete.iter().any(LinkedResolutionFailure::leaves_unanswered) {
            return FilterDecision::Open;
        }
        let unrendered = rendered.map_or_default(|rendered| {
            let rendered: HashSet<&Identifier> = rendered.iter().filter_map(TemporalHistory::id).collect();
            // clone: the decision outlives the settlement
            settlement.retained.iter().filter(|kept| !rendered.contains(kept)).cloned().collect()
        });
        FilterDecision::OverTheMerge { unrendered }
    }

    /// What the map learns of its entities, `merged` being every entity the query
    /// keeps, before a page is cut from them, `unread` the ones held here whose
    /// history does not read back, and `local` how much of the history held here they
    /// were merged from.
    ///
    /// Over a history cut short the merge is no list of everything that matches, so
    /// the map goes by what each holder says it holds.
    pub(super) fn page_matches(self, merged: &[TemporalHistory], unread: &[Identifier], local: LocalExtent) -> PageMatches {
        match (self, local) {
            (FilterDecision::Open, LocalExtent::Whole | LocalExtent::CutShort) => PageMatches::Undecided,
            (FilterDecision::ByEachHolder, LocalExtent::Whole | LocalExtent::CutShort) | (FilterDecision::OverTheMerge { .. }, LocalExtent::CutShort) => {
                PageMatches::PerSource
            }
            (FilterDecision::OverTheMerge { mut unrendered }, LocalExtent::Whole) => {
                // clone: the match set outlives the page
                unrendered.extend(merged.iter().filter_map(TemporalHistory::id).chain(unread).cloned());
                PageMatches::Merged(unrendered)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        temporal::query::filter_decision::{FilterDecision, LocalExtent},
        test_history::held_history,
    };
    use andromeda_entity_map::recording::PageMatches;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
    use andromeda_ngsi_ld_query::page_reach::PageReach;
    use andromeda_ngsi_ld_representation::linked_resolution_failure::{LinkedResolutionFailure, LinkedResolutionFailureKind};
    use andromeda_temporal::split_settlement::SplitSettlement;
    use sonic_rs::json;

    fn vehicle(number: u8) -> Identifier {
        format!("urn:ngsi-ld:Vehicle:{number}").parse().expect("an identifier")
    }

    async fn history(number: u8) -> TemporalHistory {
        held_history(json!({"id": vehicle(number).as_str(), "type": "Vehicle"})).await
    }

    /// A settlement that kept Vehicles 1 and 2, `failed` being the Linked Entity it
    /// was made without.
    fn settlement(failed: Option<LinkedResolutionFailureKind>) -> SplitSettlement {
        SplitSettlement {
            retained: [vehicle(1), vehicle(2)].into(),
            incomplete: failed
                .map(|kind| LinkedResolutionFailure {
                    id: vehicle(9),
                    kind,
                    detail: String::new(),
                })
                .into_iter()
                .collect(),
            ..SplitSettlement::default()
        }
    }

    /// The identifiers a decision over the merge names, in order; `None` for one that
    /// names none.
    fn named(matches: PageMatches) -> Option<Vec<Identifier>> {
        match matches {
            PageMatches::Merged(mut survivors) => {
                survivors.sort_unstable_by(|left, right| left.as_str().cmp(right.as_str()));
                Some(survivors)
            }
            PageMatches::Undecided | PageMatches::PerSource => None,
        }
    }

    /// Clause 5.5.9.3: the entities the merge keeps are the match set, with the ones
    /// that match and cannot be shown: a history that does not read back, and one
    /// that was not rendered.
    #[tokio::test]
    async fn the_merge_decides_over_everything_it_kept() {
        let kept = [history(1).await, history(3).await];
        let decision = FilterDecision::of(Some(&settlement(None)), None);
        pretty_assertions::assert_eq!(
            named(decision.page_matches(&kept, &[vehicle(4)], LocalExtent::Whole)),
            Some(vec![vehicle(1), vehicle(3), vehicle(4)])
        );
        let rendered = [history(1).await];
        let decision = FilterDecision::of(Some(&settlement(None)), Some(&rendered));
        pretty_assertions::assert_eq!(
            named(decision.page_matches(&rendered, &[], LocalExtent::Whole)),
            Some(vec![vehicle(1), vehicle(2)])
        );
    }

    /// Clause 6.3.10: a history cut short leaves out the entities without an instance
    /// before the cut, so what the merge holds is not everything that matches. A query
    /// no source contributed an entity to was decided by each holder.
    #[tokio::test]
    async fn a_merge_that_is_not_everything_leaves_the_matches_to_the_holders() {
        let kept = [history(1).await];
        for (decision, local) in [
            (FilterDecision::of(Some(&settlement(None)), None), LocalExtent::CutShort),
            (FilterDecision::of(None, None), LocalExtent::Whole),
            (FilterDecision::of(None, None), LocalExtent::CutShort),
        ] {
            assert!(matches!(decision.page_matches(&kept, &[], local), PageMatches::PerSource));
        }
    }

    /// A local read that stops at its row limit or before the end of the window holds
    /// less than what matches here.
    #[test]
    fn a_local_read_is_whole_when_neither_its_rows_nor_its_window_stop_short() {
        pretty_assertions::assert_eq!(LocalExtent::of(None, PageReach::Exhausted, None), LocalExtent::Whole);
        pretty_assertions::assert_eq!(LocalExtent::of(None, PageReach::Continues, None), LocalExtent::CutShort);
    }

    /// Clause 4.3.6.7: an entity that fails a hop whose Linked Entity was left
    /// unanswered was not judged, so the page decides on none.
    #[tokio::test]
    async fn a_hop_left_unanswered_decides_nothing() {
        let unanswered = settlement(Some(LinkedResolutionFailureKind::Unreachable));
        for local in [LocalExtent::Whole, LocalExtent::CutShort] {
            let decision = FilterDecision::of(Some(&unanswered), None);
            assert!(matches!(decision.page_matches(&[history(1).await], &[], local), PageMatches::Undecided));
        }
    }
}
