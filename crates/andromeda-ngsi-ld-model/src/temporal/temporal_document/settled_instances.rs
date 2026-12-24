//! What several holders' answers of one attribute make of the instances held
//! of it, told apart by who holds what stands (clauses 4.5.5.3 and 4.5.7).
//!
//! An evolution whose instances are all in memory is merged whole. One whose
//! held instances stay in a store is not: the store reads the few an answered
//! one may be, and has to learn which of them an answered one stands in place
//! of, and which answered ones stand beside those it holds. Both read the
//! answers through the one rule of the merge.

use crate::temporal::temporal_document::joined_instances::join_answered;
use andromeda_ngsi_ld_entity::document::instance_document::InstanceDocument;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use std::collections::BTreeSet;

/// The instances of one attribute the answers leave standing.
#[derive(Debug, Default, PartialEq)]
pub struct SettledInstances {
    /// The positions, among the held instances given, of those an answered one
    /// is too, in order.
    pub met: Vec<usize>,
    /// The positions, among the held instances given, of those an answered one
    /// stands in place of, or gives the `instanceId` they lack, in order.
    pub displaced: Vec<usize>,
    /// The instances that stand where the answers changed something: first the
    /// one in place of each displaced, in their order, then those the answers
    /// add to the held ones.
    pub answered: Vec<InstanceDocument>,
}

impl SettledInstances {
    /// Join `answers`, the instances each inclusive, exclusive or redirecting
    /// holder answered of the attribute, with `held`, as merging the holders'
    /// evolutions does. `is_superseded` says whether a version the store holds
    /// beside `held` stands in place of a record of the instance it is given the
    /// name of.
    #[must_use]
    pub fn of(
        mut held: Vec<InstanceDocument>,
        answers: impl IntoIterator<Item = Vec<InstanceDocument>>,
        is_superseded: impl Fn(&Identifier, &InstanceDocument) -> bool,
    ) -> SettledInstances {
        let given = held.len();
        let named_before: Vec<bool> = held.iter().map(|instance| instance.instance_id().is_some()).collect();
        let joining = join_answered(&mut held, answers.into_iter().collect(), is_superseded);
        let mut displaced: BTreeSet<usize> = joining.replaced.into_iter().collect();
        for (position, (named_before, instance)) in named_before.iter().zip(&held).enumerate() {
            if !named_before && instance.instance_id().is_some() {
                displaced.insert(position);
            }
        }
        let answered = held
            .into_iter()
            .enumerate()
            .filter(|(position, _)| *position >= given || displaced.contains(position))
            .map(|(_, instance)| instance)
            .collect();
        SettledInstances {
            met: joining.met,
            displaced: displaced.into_iter().collect(),
            answered,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::temporal::temporal_document::settled_instances::SettledInstances;
    use andromeda_ngsi_ld_entity::document::{instance_document::InstanceDocument, slot::Slot};
    use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time::system_instant::SystemInstant};
    use pretty_assertions::assert_eq;

    /// The instance `id` names, when given, observed on `day` of January and
    /// modified on `modified` of February.
    fn observed(id: Option<&str>, day: u32, modified: u32) -> InstanceDocument {
        InstanceDocument::builder()
            .observed_at(Some(Slot::Set(format!("2024-01-{day:02}T00:00:00Z").parse().expect("an instant"))))
            .modified_at(Some(format!("2024-02-{modified:02}T00:00:00Z").parse::<SystemInstant>().expect("an instant")))
            .instance_id(id.map(|id| id.parse::<Identifier>().expect("an identifier")))
            .build()
    }

    #[test]
    fn only_a_later_version_displaces_a_held_instance() {
        let held = || {
            vec![
                observed(Some("urn:i:1"), 1, 1),
                observed(Some("urn:i:2"), 2, 1),
                observed(Some("urn:i:3"), 3, 1),
            ]
        };
        let later = observed(Some("urn:i:2"), 9, 1);
        let answer = vec![observed(Some("urn:i:1"), 1, 1), later.clone(), observed(Some("urn:i:4"), 4, 1)];
        assert_eq!(
            SettledInstances::of(held(), [answer], |_, _| false),
            SettledInstances {
                met: vec![0, 1],
                displaced: vec![1],
                answered: vec![later, observed(Some("urn:i:4"), 4, 1)],
            }
        );
    }

    /// Whichever answer comes first, the latest version stands, and it counts
    /// once although two answers displaced the held one.
    #[test]
    fn the_latest_of_three_versions_stands_whoever_answers_first() {
        let (held, later, latest) = (
            observed(Some("urn:i:1"), 1, 1),
            observed(Some("urn:i:1"), 2, 1),
            observed(Some("urn:i:1"), 2, 2),
        );
        for answers in [[&later, &latest], [&latest, &later]] {
            assert_eq!(
                SettledInstances::of(vec![held.clone()], answers.map(|answer| vec![answer.clone()]), |_, _| false),
                SettledInstances {
                    met: vec![0],
                    displaced: vec![0],
                    answered: vec![latest.clone()],
                }
            );
        }
    }

    /// An answer that repeats a held instance without naming it adds none, and
    /// two alike in one answer are two.
    #[test]
    fn an_unnamed_instance_like_a_held_one_adds_none() {
        let held = || vec![observed(Some("urn:i:1"), 1, 2)];
        let alike = observed(None, 1, 1);
        let once = SettledInstances::of(held(), [vec![alike.clone()]], |_, _| false);
        assert_eq!((once.met, once.displaced, once.answered), (vec![0], Vec::new(), Vec::new()));
        let twice = SettledInstances::of(held(), [vec![alike.clone(), alike.clone()]], |_, _| false);
        assert_eq!((twice.met, twice.displaced, twice.answered), (vec![0], Vec::new(), vec![alike]));
    }

    /// The name an answer gives an instance held without one is new to the store
    /// that holds it, whichever of the two was modified later.
    #[test]
    fn a_held_instance_an_answer_names_is_displaced_by_the_named_one() {
        for (held_on, answered_on, stands_on) in [(1, 2, 2), (2, 1, 2), (1, 1, 1)] {
            assert_eq!(
                SettledInstances::of(
                    vec![observed(None, 1, held_on), observed(None, 2, 1)],
                    [vec![observed(Some("urn:i:1"), 1, answered_on)]],
                    |_, _| false
                ),
                SettledInstances {
                    met: vec![0],
                    displaced: vec![0],
                    answered: vec![observed(Some("urn:i:1"), 1, stands_on)],
                },
                "modified on day {held_on} here and {answered_on} there"
            );
        }
    }
}
