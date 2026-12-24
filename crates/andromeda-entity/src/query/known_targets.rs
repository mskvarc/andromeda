//! The split Entities a filter has had the context sources asked for, and the
//! types they are known by (clauses 4.5.23.1 and 5.12).
//!
//! Several hops may name one entity, and it is asked for once. A registration
//! is matched by the types of what is asked for (clause 5.12), so a Relationship
//! declaring the entity of a further one leads to further sources, which it is
//! asked of then. A type it was declared of stays with it.

use crate::port::target_coverage::{RegisteredTarget, TargetSupply};
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use indexmap::IndexSet;
use std::collections::HashMap;

/// The types each target is known by, and those it was asked for by.
#[derive(Debug, Default)]
pub(crate) struct KnownTargets(HashMap<Identifier, KnownTarget>);

/// What is known of one target.
#[derive(Debug)]
struct KnownTarget {
    /// The types a source is registered for it by, in the order they were found.
    types: Vec<EntityTypeName>,
    /// How many of them, from the first, it was asked for by.
    asked_by: usize,
    /// Whether it is asked for.
    supply: TargetSupply,
}

impl KnownTarget {
    /// Whether it is held somewhere and known by a type it was not asked for by.
    fn is_due(&self) -> bool {
        self.supply == TargetSupply::Held && self.types.len() > self.asked_by
    }
}

/// A target to ask for.
#[derive(Debug)]
pub(crate) struct DueTarget {
    /// The entity.
    pub(crate) id: Identifier,
    /// Every type a source is registered for it by.
    pub(crate) types: Vec<EntityTypeName>,
    /// Those of them it was not asked for by yet.
    pub(crate) gained: Vec<EntityTypeName>,
}

impl KnownTargets {
    /// Take in `targets`, and answer those of them to ask for, taken as asked from
    /// here on: each, once, that is held somewhere and known by a type it was not
    /// asked for by. One only auxiliary sources are registered for is kept with its
    /// types until it is held.
    pub(crate) fn admit(&mut self, targets: Vec<RegisteredTarget>) -> Vec<DueTarget> {
        let mut due: IndexSet<Identifier> = IndexSet::with_capacity(targets.len());
        for RegisteredTarget { target, supply } in targets {
            let known = self.0.entry(target.id.clone()).or_insert_with(|| KnownTarget {
                // clone: the entity stays known once it is handed to the sources
                types: Vec::new(),
                asked_by: 0,
                supply,
            });
            if supply == TargetSupply::Held {
                known.supply = supply;
            }
            for entity_type in target.types {
                if !known.types.contains(&entity_type) {
                    known.types.push(entity_type);
                }
            }
            if known.is_due() {
                due.insert(target.id);
            }
        }
        due.into_iter().filter_map(|id| self.due(id)).collect()
    }

    /// `id` to ask for by every type it is known by, `None` where nothing is known of
    /// it.
    fn due(&mut self, id: Identifier) -> Option<DueTarget> {
        let known = self.0.get_mut(&id)?;
        let gained = known.types.iter().skip(known.asked_by).cloned().collect(); // clone: the types stay known once the target is handed to the sources
        known.asked_by = known.types.len();
        Some(DueTarget {
            id,
            types: known.types.clone(), // clone: the types stay known once the target is handed to the sources
            gained,
        })
    }

    /// How many entities were asked for.
    pub(crate) fn asked(&self) -> usize {
        self.0.values().filter(|known| known.asked_by > 0).count()
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        port::{
            linked_target::LinkedTarget,
            target_coverage::{RegisteredTarget, TargetSupply},
        },
        query::known_targets::KnownTargets,
    };
    use andromeda_ngsi_ld_lexicon::entity_type_name::EntityTypeName;
    use andromeda_ngsi_ld_query::filter::reading::source_held_targets::TargetHolders;

    fn target(id: &str, entity_type: &str) -> RegisteredTarget {
        RegisteredTarget {
            target: LinkedTarget {
                id: id.parse().expect("an identifier"),
                types: vec![entity_type.parse().expect("a type")],
                holders: TargetHolders::Sources,
            },
            supply: TargetSupply::Held,
        }
    }

    /// The targets due once `targets` are taken in, by their identifiers, their
    /// types and those of them they gained.
    fn due(known: &mut KnownTargets, targets: Vec<RegisteredTarget>) -> Vec<(String, String, String)> {
        let written = |types: &[EntityTypeName]| types.iter().map(ToString::to_string).collect::<Vec<_>>().join(" ");
        let due = known.admit(targets).into_iter();
        due.map(|due| (due.id.to_string(), written(&due.types), written(&due.gained))).collect()
    }

    fn entry(id: &str, types: &str, gained: &str) -> (String, String, String) {
        (id.to_owned(), types.to_owned(), gained.to_owned())
    }

    #[test]
    fn an_entity_is_due_once_under_every_type_and_again_by_a_further_one() {
        let mut known = KnownTargets::default();
        let first = vec![target("urn:r:1", "Room"), target("urn:r:2", "Room"), target("urn:r:1", "Hall")];
        pretty_assertions::assert_eq!(
            due(&mut known, first),
            [entry("urn:r:1", "Room Hall", "Room Hall"), entry("urn:r:2", "Room", "Room")]
        );
        pretty_assertions::assert_eq!(due(&mut known, vec![target("urn:r:2", "Room"), target("urn:r:1", "Hall")]), []);
        pretty_assertions::assert_eq!(due(&mut known, vec![target("urn:r:2", "Hall")]), [entry("urn:r:2", "Room Hall", "Hall")]);
        pretty_assertions::assert_eq!(known.asked(), 2);
    }

    /// Clause 4.3.6.2: an auxiliary source supplies no missing entity, so one it
    /// alone is registered for is asked for, by the type it supplements too, once
    /// a source that may hold it is.
    #[test]
    fn an_entity_only_auxiliary_sources_are_registered_for_waits_for_a_holder() {
        let supplemented = || RegisteredTarget {
            supply: TargetSupply::Supplemented,
            ..target("urn:r:1", "Hall")
        };
        let mut known = KnownTargets::default();
        pretty_assertions::assert_eq!(due(&mut known, vec![supplemented()]), []);
        pretty_assertions::assert_eq!(known.asked(), 0);
        pretty_assertions::assert_eq!(due(&mut known, vec![target("urn:r:1", "Room")]), [entry("urn:r:1", "Hall Room", "Hall Room")]);
        pretty_assertions::assert_eq!(due(&mut known, vec![supplemented()]), []);
        pretty_assertions::assert_eq!(known.asked(), 1);
    }
}
