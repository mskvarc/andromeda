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
use std::collections::BTreeSet;

/// The instances of one attribute the answers leave standing.
#[derive(Debug, Default, PartialEq)]
pub struct SettledInstances {
    /// The positions, among the held instances given, of those an answered one
    /// stands in place of, in order.
    pub displaced: Vec<usize>,
    /// The answered instances that stand: in place of a held one, or beside
    /// them.
    pub answered: Vec<InstanceDocument>,
}

impl SettledInstances {
    /// Join each of `answers`, the instances one inclusive, exclusive or
    /// redirecting holder answered of the attribute, with `held` in turn, as
    /// merging the holders' evolutions in that order does.
    #[must_use]
    pub fn of(mut held: Vec<InstanceDocument>, answers: impl IntoIterator<Item = Vec<InstanceDocument>>) -> SettledInstances {
        let given = held.len();
        let mut displaced = BTreeSet::new();
        for answer in answers {
            let joining = join_answered(&mut held, answer);
            displaced.extend(joining.replaced.into_iter().filter(|position| *position < given));
        }
        let answered = held
            .into_iter()
            .enumerate()
            .filter(|(position, _)| *position >= given || displaced.contains(position))
            .map(|(_, instance)| instance)
            .collect();
        SettledInstances {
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
            SettledInstances::of(held(), [answer]),
            SettledInstances {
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
                SettledInstances::of(vec![held.clone()], answers.map(|answer| vec![answer.clone()])),
                SettledInstances {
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
        assert_eq!(SettledInstances::of(held(), [vec![alike.clone()]]), SettledInstances::default());
        let twice = SettledInstances::of(held(), [vec![alike.clone(), alike.clone()]]);
        assert_eq!((twice.displaced, twice.answered), (Vec::new(), vec![alike]));
    }
}
