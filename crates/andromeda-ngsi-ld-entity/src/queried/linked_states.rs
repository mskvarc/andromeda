//! The entity states a `q` hop crosses into (clause 4.9).
//!
//! A hop "makes a sub-query on matching target objects" (clause 4.9 EXAMPLE
//! 13): the entities a Relationship's objects name. Whoever evaluates a filter
//! in memory gathers those states beforehand and hands them to the evaluator
//! through this map.

use crate::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query_evaluation::queried_entity::linked_entities::{LinkedEntities, TargetDeclaration};
use std::{collections::HashMap, sync::Arc};

/// Linked entity states keyed by identifier.
#[derive(Clone, Debug, Default)]
pub struct LinkedStates(HashMap<Identifier, LinkedState>);

/// One linked entity's state.
#[derive(Clone, Debug)]
struct LinkedState {
    /// The state.
    state: Arc<EntityState>,
    /// Who holds it.
    holder: Holder,
}

/// Who holds a linked entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Holder {
    /// This broker's store, the whole or a part of it.
    Store,
    /// A context source alone.
    ContextSource,
}

impl LinkedStates {
    /// No linked state.
    #[must_use]
    pub fn new() -> LinkedStates {
        LinkedStates(HashMap::new())
    }

    /// Whether the map holds the state of `id`.
    #[must_use]
    pub fn holds(&self, id: &Identifier) -> bool {
        self.0.contains_key(id)
    }

    /// The state a hop reaches through a Relationship naming `id` and
    /// declaring of it what `declaration` says. Clause 4.5.23.1: an entity only
    /// a context source holds is retrievable through a Relationship annotated
    /// with an `objectType` alone.
    #[must_use]
    pub fn reached(&self, id: &Identifier, declaration: TargetDeclaration) -> Option<&EntityState> {
        self.0
            .get(id)
            .filter(|linked| linked.holder == Holder::Store || declaration == TargetDeclaration::Internal)
            .map(|linked| &*linked.state)
    }

    /// Hold `state`, which the store holds or holds a part of, under its
    /// identifier, replacing any state held there.
    pub fn insert(&mut self, state: Arc<EntityState>) {
        self.hold(state, Holder::Store);
    }

    /// Hold `state`, which only a context source holds, under its identifier.
    pub fn insert_from_source(&mut self, state: Arc<EntityState>) {
        self.hold(state, Holder::ContextSource);
    }

    /// Hold `state` as `holder` does.
    fn hold(&mut self, state: Arc<EntityState>, holder: Holder) {
        let id = state.id().clone(); // clone: the map keys the state by the identifier it also keeps
        self.0.insert(id, LinkedState { state, holder });
    }

    /// Whether the map holds no state.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<'a> LinkedEntities<'a> for &'a LinkedStates {
    type Entity = &'a EntityState;

    /// A Relationship object is an Entity's URI (clause 4.5.3); an object that
    /// is no identifier names no gathered state.
    fn linked(self, object: &str, declaration: TargetDeclaration) -> Option<&'a EntityState> {
        let id: Identifier = object.parse().ok()?;
        self.reached(&id, declaration)
    }
}

#[cfg(test)]
mod tests {
    use crate::{entity_state::EntityState, entity_types::EntityTypes, queried::linked_states::LinkedStates};
    use andromeda_ngsi_ld_query_evaluation::queried_entity::linked_entities::{LinkedEntities, TargetDeclaration};
    use std::sync::Arc;

    fn parking() -> Arc<EntityState> {
        Arc::new(EntityState::new(
            "urn:ngsi-ld:Parking:1".parse().expect("valid URI"),
            EntityTypes::one("https://example.com/Parking".parse().expect("valid type name")),
        ))
    }

    #[test]
    fn a_linked_state_is_found_by_its_identifier() {
        let mut linked = LinkedStates::new();
        linked.insert(parking());
        let found = (&linked)
            .linked("urn:ngsi-ld:Parking:1", TargetDeclaration::Undeclared)
            .expect("the parking is held");
        pretty_assertions::assert_eq!(found.id().as_str(), "urn:ngsi-ld:Parking:1");
    }

    #[test]
    fn an_object_naming_no_gathered_entity_links_nothing() {
        let mut linked = LinkedStates::new();
        linked.insert(parking());
        assert!((&linked).linked("urn:ngsi-ld:Parking:2", TargetDeclaration::Internal).is_none());
        assert!((&linked).linked("not a uri", TargetDeclaration::Internal).is_none());
    }

    /// Clause 4.5.23.1: "Relationships annotated with an objectType whose
    /// object is an Internal Linked Entity" are retrievable, and one without it
    /// only when the entity is stored locally.
    #[test]
    fn an_entity_only_a_source_holds_is_reached_through_an_annotated_relationship_alone() {
        let mut linked = LinkedStates::new();
        linked.insert_from_source(parking());
        assert!((&linked).linked("urn:ngsi-ld:Parking:1", TargetDeclaration::Internal).is_some());
        assert!((&linked).linked("urn:ngsi-ld:Parking:1", TargetDeclaration::Undeclared).is_none());
    }
}
