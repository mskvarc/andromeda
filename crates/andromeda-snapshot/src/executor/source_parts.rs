//! What the Context Sources answered of each entity and no page of the capture
//! stored yet (clauses 5.7.4.4 and 5.16.1.4).
//!
//! The sources answer one entity on whatever offset page they hold it, and the
//! merged entity is what the query's datasets, lists and `lastN` read. The
//! parts are therefore gathered by entity here, and a page of the capture takes
//! those of its entities.
//!
//! A page takes the instances as far as every holder's part is read, and the
//! ones beyond wait for the page that reads the others there. What waits of one
//! Attribute stream a registration answered lies between that instant and the
//! end of its own answer, so it is part of one page of the source. What the next
//! pass answers through the registration goes on from there and is one part with
//! it, since only the parts of two holders restate each other.
//!
//! The Scope waits for nothing. Where the pages of an entity each take a part of
//! its instances, it is taken out of all of them at once.

use crate::executor::{held_scopes::HeldScopes, settled_stretch::SettledStretch};
use andromeda_federation::outcome::ForwardedTemporalEntities;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{registration::forwarding_mode::ForwardingMode, temporal::temporal_history::TemporalHistory};
use indexmap::IndexMap;
use std::collections::HashSet;

/// What one source answered of one entity.
struct SourcePart {
    /// The registration it came by.
    registration: Option<Identifier>,
    /// The mode of the registration it came by, which says how it joins the
    /// other parts (clause 4.3.6.2).
    mode: ForwardingMode,
    /// The history answered.
    history: TemporalHistory,
}

impl SourcePart {
    /// Take in `history`, what the source answered next, unless either is an
    /// aggregate, which it is returned for.
    fn continue_with(&mut self, history: TemporalHistory) -> Option<TemporalHistory> {
        match (&mut self.history, history) {
            (TemporalHistory::Instances(held), TemporalHistory::Instances(rest)) => {
                held.continue_with(rest);
                None
            }
            (TemporalHistory::Instances(_) | TemporalHistory::Aggregates(_), history) => Some(history),
        }
    }
}

/// The parts the sources answered, by entity, in the order they arrived.
#[derive(Default)]
pub(super) struct SourceParts {
    /// The parts of each entity no page took yet.
    waiting: IndexMap<Identifier, Vec<SourcePart>>,
}

impl SourceParts {
    /// Gather every entity of `answers`; one that names no identifier is part
    /// of no entity.
    pub(super) fn gather(&mut self, answers: impl IntoIterator<Item = ForwardedTemporalEntities>) {
        for answer in answers {
            for history in answer.entities {
                // clone: the parts are keyed by the identifier the history names
                if let Some(entity_id) = history.id().cloned() {
                    let parts = self.waiting.entry(entity_id).or_default();
                    let same_source = |part: &&mut SourcePart| answer.registration_id.is_some() && part.registration == answer.registration_id;
                    let history = match parts.iter_mut().find(same_source) {
                        Some(waiting) => waiting.continue_with(history),
                        None => Some(history),
                    };
                    parts.extend(history.map(|history| SourcePart {
                        registration: answer.registration_id.clone(), // clone: every part of the answer names it
                        mode: answer.mode,
                        history,
                    }));
                }
            }
        }
    }

    /// The entities a part of waits.
    pub(super) fn entities(&self) -> impl Iterator<Item = &Identifier> {
        self.waiting.keys()
    }

    /// Leave out the parts of the entities `entity_ids`.
    pub(super) fn forget(&mut self, entity_ids: &HashSet<Identifier>) {
        self.waiting.retain(|entity_id, _| !entity_ids.contains(entity_id));
    }

    /// Every waiting part of the entities `entity_ids`.
    pub(super) fn of<'p>(&'p self, entity_ids: &'p [Identifier]) -> impl Iterator<Item = &'p TemporalHistory> {
        let held = entity_ids.iter().filter_map(|entity_id| self.waiting.get(entity_id));
        held.flatten().map(|part| &part.history)
    }

    /// Take the Scopes of the entities `entity_ids` out of their parts and hold
    /// them in `scopes`. A part that holds nothing else is left out.
    pub(super) fn hold_scopes(&mut self, entity_ids: &[Identifier], scopes: &mut HeldScopes) {
        for entity_id in entity_ids {
            let Some(parts) = self.waiting.get_mut(entity_id) else {
                continue;
            };
            parts.retain_mut(|part| {
                scopes.take_part(part.registration.as_ref(), part.mode, &mut part.history);
                part.history.id().is_some()
            });
            if parts.is_empty() {
                self.waiting.swap_remove(entity_id);
            }
        }
    }

    /// Take what the parts of the entities `entity_ids` hold in `stretch`, each
    /// as an answer the merge reads, one version of every instance in it. A part
    /// with nothing there waits whole, and one answered without any instance is
    /// taken at once, since it has none to wait for.
    pub(super) fn take(&mut self, entity_ids: &[Identifier], stretch: SettledStretch) -> Vec<ForwardedTemporalEntities> {
        let mut taken = Vec::new();
        for entity_id in entity_ids {
            let Some(parts) = self.waiting.get_mut(entity_id) else {
                continue;
            };
            parts.retain_mut(|part| {
                if let Some(mut history) = stretch.take_from(&mut part.history) {
                    if let TemporalHistory::Instances(document) = &mut history {
                        document.settle_versions(stretch.timeproperty());
                    }
                    taken.push(as_answer(part.registration.clone(), part.mode, history)); // clone: the part waits for more of its source
                }
                part.history.instance_count() > 0
            });
            if parts.is_empty() {
                self.waiting.swap_remove(entity_id);
            }
        }
        taken
    }
}

/// `history` as the answer of the source of `registration`, registered in `mode`.
pub(super) fn as_answer(registration: Option<Identifier>, mode: ForwardingMode, history: TemporalHistory) -> ForwardedTemporalEntities {
    ForwardedTemporalEntities {
        registration_id: registration,
        mode,
        entities: vec![history],
        warnings: Vec::new(),
        linked_map: None,
        partial_pages: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use crate::executor::{
        history_fixture::{answer, at, held, identifier, vehicle},
        settled_stretch::SettledStretch,
        source_parts::SourceParts,
    };
    use andromeda_federation::outcome::ForwardedTemporalEntities;
    use andromeda_ngsi_ld_lexicon::time_prop::TimeProp;
    use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
    use andromeda_ngsi_ld_query::temporal::instance_page::PageDirection;
    use pretty_assertions::assert_eq;
    use std::num::NonZeroU32;

    /// The `speed` days of every part of `answers`, in order.
    fn days(answers: &[ForwardedTemporalEntities]) -> Vec<Vec<u32>> {
        let parts = answers.iter().flat_map(|answer| &answer.entities).filter_map(TemporalHistory::instances);
        parts.map(|document| held(document).0).collect()
    }

    /// What a second source answers with `entities`.
    fn of_another_source(entities: Vec<TemporalDocument>) -> ForwardedTemporalEntities {
        ForwardedTemporalEntities {
            registration_id: Some("urn:ngsi-ld:ContextSourceRegistration:2".parse().expect("a valid identifier")),
            ..answer(entities)
        }
    }

    /// What a source answers in the next pass goes on from what waits of it, so
    /// two alike are two, and those of another source are the same two.
    #[test]
    fn the_answers_of_one_source_are_one_part() {
        let whole = SettledStretch::whole(TimeProp::Observed);
        for (second, together) in [
            (answer as fn(Vec<TemporalDocument>) -> _, vec![vec![2, 2]]),
            (of_another_source, vec![vec![2], vec![2]]),
        ] {
            let mut parts = SourceParts::default();
            parts.gather([answer(vec![vehicle(1, "Vehicle", &[2], false)])]);
            parts.gather([second(vec![vehicle(1, "Vehicle", &[2], false)])]);
            assert_eq!(days(&parts.take(&[identifier(1)], whole)), together);
        }
    }

    /// Two sources answer parts of vehicle 1 on different pages: a page of it
    /// takes both, and an older instance waits for the page that settles it.
    #[test]
    fn the_parts_of_an_entity_are_taken_together_as_far_as_they_are_settled() {
        let mut parts = SourceParts::default();
        parts.gather([
            answer(vec![vehicle(2, "Vehicle", &[5], false), vehicle(1, "Vehicle", &[2, 4], false)]),
            of_another_source(vec![vehicle(1, "Vehicle", &[1], false), vehicle(3, "Vehicle", &[], false)]),
        ]);
        let backward = PageDirection::Backward { requested: NonZeroU32::MIN };
        let from = |day: Option<u32>| SettledStretch::read_to(backward, day.map(at), TimeProp::Observed);
        let one_and_three = [identifier(1), identifier(3)];

        assert_eq!(parts.of(&one_and_three).count(), 3);
        assert_eq!(days(&parts.take(&one_and_three, from(Some(3)))), vec![vec![4], vec![]]);
        assert_eq!(parts.entities().collect::<Vec<_>>(), [&identifier(2), &identifier(1)]);
        assert_eq!(days(&parts.take(&one_and_three, from(None))), vec![vec![2], vec![1]]);
        assert_eq!(parts.entities().collect::<Vec<_>>(), [&identifier(2)]);
        parts.forget(&[identifier(2)].into_iter().collect());
        assert_eq!(parts.entities().count(), 0);
    }
}
