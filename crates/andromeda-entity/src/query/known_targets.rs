//! The split Entities the context sources were asked for on behalf of one answer, and
//! the types they are known by (clauses 4.5.23.1 and 5.12).
//!
//! Several hops may name one entity, and it is asked for once. A registration is
//! matched by the types of what is asked for (clause 5.12), so a Relationship
//! declaring the entity of a further one leads to further sources, which are asked for
//! it then. A type it was declared of stays with it.
//!
//! This is the one record of who was asked for what, by which types, and what came
//! back. A filter and the join of the same answer read it, so the join asks a source
//! only for what the filter did not.

use crate::port::{asked_part::AskedPart, split_target::SplitTarget, target_coverage::RegisteredTarget};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::filter::reading::source_held_targets::TargetHolders;
use indexmap::IndexSet;
use std::collections::HashMap;

/// Each target, with what the sources were asked of it.
#[derive(Debug, Default)]
pub(crate) struct KnownTargets(HashMap<Identifier, SplitTarget>);

/// What taking in targets came to.
#[derive(Debug, Default)]
pub(crate) struct AdmittedTargets {
    /// Those to ask for, each once.
    pub(crate) due: IndexSet<Identifier>,
    /// Those a part answered before is now one of: it was answered by a type they
    /// have gained.
    pub(crate) completed: IndexSet<Identifier>,
}

impl KnownTargets {
    /// Take in `targets`, `holders_of` saying who may hold one. To ask for are those a
    /// registration leads to a source from that was not asked for them by one of their
    /// types.
    pub(crate) fn admit(&mut self, targets: Vec<RegisteredTarget>, holders_of: impl Fn(&Identifier) -> TargetHolders) -> AdmittedTargets {
        let mut admitted = AdmittedTargets::default();
        for RegisteredTarget { target, coverage, .. } in targets {
            // clone: the map keys the target by the identifier it also keeps
            let known = self.0.entry(target.id.clone()).or_insert_with(|| SplitTarget {
                id: target.id.clone(),
                types: Vec::new(),
                holders: TargetHolders::Sources,
                asked: Vec::new(),
            });
            let (existed, owned) = (known.exists(), known.parts().count());
            known.holders = holders_of(&target.id);
            for entity_type in target.types {
                if !known.types.contains(&entity_type) {
                    known.types.push(entity_type);
                }
            }
            if known.parts().count() > owned {
                admitted.completed.insert(target.id.clone()); // clone: the target may be due too
            }
            // An auxiliary source is asked for one that exists alone (clause 4.3.6.2), so
            // one that has come to exist is asked of those any type of it leads to, which
            // the coverage of the gained type says nothing of.
            let came_to_exist = !existed && known.exists();
            if came_to_exist || coverage.leads_on(known) {
                admitted.due.insert(target.id);
            }
        }
        admitted
    }

    /// The targets `ids` name.
    pub(crate) fn targets<'k>(&'k self, ids: impl IntoIterator<Item = &'k Identifier>) -> Vec<&'k SplitTarget> {
        ids.into_iter().filter_map(|id| self.0.get(id)).collect()
    }

    /// Hold `asked` with the target it is about, and answer whether that has a part more.
    pub(crate) fn hold(&mut self, asked: AskedPart) -> bool {
        let Some(known) = self.0.get_mut(&asked.id) else {
            return false;
        };
        let owned = known.owns(&asked);
        known.asked.push(asked);
        owned && known.exists()
    }

    /// The parts the sources answered of `id`.
    pub(crate) fn parts_of(&self, id: &Identifier) -> impl Iterator<Item = &AskedPart> {
        self.0.get(id).into_iter().flat_map(SplitTarget::parts)
    }

    /// How many entities the sources were asked for, with those of `due` that are about
    /// to be.
    pub(crate) fn asked_with(&self, due: &IndexSet<Identifier>) -> usize {
        let is_counted = |target: &&SplitTarget| !target.asked.is_empty() || due.contains(&target.id);
        self.0.values().filter(is_counted).count()
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        port::{
            asked_part::AskedPart,
            linked_target::LinkedTarget,
            target_coverage::{RegisteredSource, RegisteredTarget, TargetCoverage},
        },
        query::{
            hop_tenant_test_double::{block, received, state},
            known_targets::{AdmittedTargets, KnownTargets},
        },
    };
    use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
    use andromeda_ngsi_ld_model::registration::forwarding_mode::ForwardingMode;
    use andromeda_ngsi_ld_query::filter::reading::source_held_targets::TargetHolders;
    use indexmap::IndexSet;
    use sonic_rs::json;
    use std::sync::Arc;

    /// The registration of the source that holds Rooms and Halls.
    const HOLDER: &str = "urn:csr:holder";

    /// The registration of the auxiliary source of Floors.
    const AUXILIARY: &str = "urn:csr:auxiliary";

    fn id(value: &str) -> Identifier {
        value.parse().expect("an identifier")
    }

    fn types(names: &[&str]) -> Vec<EntityTypeName> {
        names
            .iter()
            .map(|name| format!("https://example.com/{name}").parse().expect("a type"))
            .collect()
    }

    /// The entity `target`, declared of `entity_type`.
    fn declared(target: &str, entity_type: &str) -> RegisteredTarget {
        let source = |registration: &str, registered: &[&str]| RegisteredSource {
            registration: id(registration),
            information: registered.iter().map(|name| block(name)).collect(),
        };
        let coverage = Arc::new(TargetCoverage {
            holding: vec![source(HOLDER, &["Room", "Hall"])],
            supplementing: vec![source(AUXILIARY, &["Floor"])],
        });
        let target = LinkedTarget {
            id: id(target),
            types: types(&[entity_type]),
            holders: TargetHolders::Sources,
        };
        coverage.registration_of(target).expect("a source is registered for it")
    }

    fn admitted(known: &mut KnownTargets, targets: Vec<RegisteredTarget>) -> AdmittedTargets {
        known.admit(targets, |_| TargetHolders::Sources)
    }

    /// What the holder answered of `target`, asked for it by the types `named`: the part
    /// it holds of the type `held`.
    fn answered(target: &str, named: &[&str], held: Option<&str>) -> AskedPart {
        AskedPart {
            id: id(target),
            registration: id(HOLDER),
            mode: ForwardingMode::Inclusive,
            information: Arc::new([block("Room"), block("Hall")]),
            types: types(named).into(),
            state: held.map(|held| received(state(&json!([{"@id": target, "@type": [format!("https://example.com/{held}")]}])))),
        }
    }

    fn ids(names: &[&str]) -> IndexSet<Identifier> {
        names.iter().map(|name| id(name)).collect()
    }

    #[test]
    fn an_entity_is_due_once_under_every_type_and_again_by_one_it_was_not_asked_for_by() {
        let mut known = KnownTargets::default();
        let first = vec![declared("urn:r:1", "Room"), declared("urn:r:2", "Room"), declared("urn:r:1", "Hall")];
        let due = admitted(&mut known, first).due;
        pretty_assertions::assert_eq!(due, ids(&["urn:r:1", "urn:r:2"]));
        pretty_assertions::assert_eq!(known.asked_with(&due), 2);
        pretty_assertions::assert_eq!(known.targets(&due)[0].types, types(&["Room", "Hall"]));
        assert!(!known.hold(answered("urn:r:1", &["Room", "Hall"], None)));
        assert!(!known.hold(answered("urn:r:2", &["Room"], None)));

        let again = vec![declared("urn:r:2", "Room"), declared("urn:r:1", "Hall")];
        pretty_assertions::assert_eq!(admitted(&mut known, again).due, ids(&[]));
        pretty_assertions::assert_eq!(admitted(&mut known, vec![declared("urn:r:2", "Hall")]).due, ids(&["urn:r:2"]));
        pretty_assertions::assert_eq!(known.asked_with(&ids(&["urn:r:2"])), 2);
    }

    /// One request names the types of every entity it asks for, so the source answered
    /// Room 1 as the Hall another one is. The part is one of it once a Relationship
    /// declares it a Hall, and nobody is asked again.
    #[test]
    fn a_part_counts_once_the_entity_is_declared_of_the_type_it_was_answered_by() {
        let mut known = KnownTargets::default();
        admitted(&mut known, vec![declared("urn:r:1", "Room"), declared("urn:r:2", "Hall")]);
        assert!(!known.hold(answered("urn:r:1", &["Room", "Hall"], Some("Hall"))));
        pretty_assertions::assert_eq!(known.parts_of(&id("urn:r:1")).count(), 0);

        let AdmittedTargets { due, completed } = admitted(&mut known, vec![declared("urn:r:1", "Hall")]);
        pretty_assertions::assert_eq!(completed, ids(&["urn:r:1"]));
        pretty_assertions::assert_eq!(known.parts_of(&id("urn:r:1")).count(), 1);
        // It has come to exist, so an auxiliary source may add to it.
        pretty_assertions::assert_eq!(due, ids(&["urn:r:1"]));
        let again = admitted(&mut known, vec![declared("urn:r:1", "Hall")]);
        pretty_assertions::assert_eq!((again.due, again.completed), (ids(&[]), ids(&[])));
    }

    /// Clause 4.3.6.2: an auxiliary source supplies no missing entity, so one it
    /// alone is registered for is asked for, by the type it supplements too, once
    /// a source that may hold it is.
    #[test]
    fn an_entity_only_auxiliary_sources_are_registered_for_waits_for_a_holder() {
        let mut known = KnownTargets::default();
        let due = admitted(&mut known, vec![declared("urn:r:1", "Floor")]).due;
        pretty_assertions::assert_eq!(due, ids(&[]));
        pretty_assertions::assert_eq!(known.asked_with(&due), 0);
        let due = admitted(&mut known, vec![declared("urn:r:1", "Room")]).due;
        pretty_assertions::assert_eq!(due, ids(&["urn:r:1"]));
        pretty_assertions::assert_eq!(known.targets(&due)[0].types, types(&["Floor", "Room"]));
        pretty_assertions::assert_eq!(known.asked_with(&due), 1);
    }
}
