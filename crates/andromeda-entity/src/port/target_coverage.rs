//! Which targets of a Relationship a context source is registered for (clauses
//! 4.5.23.1 and 5.12).
//!
//! A tenant's Relationships may name any number of entities that nobody holds.
//! Only one a registration matches can be asked for, so only those count
//! towards what a request may gather (clause 4.12).
//!
//! An auxiliary source "is only included if it is supplementary to the context
//! data otherwise available" (clause 4.3.6.2): it never supplies a missing
//! entity, but it may add an Attribute to one that exists.

use crate::port::linked_target::LinkedTarget;
use andromeda_ngsi_ld_lexicon::entity_type_name::EntityTypeName;
use andromeda_ngsi_ld_model::{
    registration::info::RegistrationInfo,
    registration_matching::{
        entity_specification::{EntitySpecification, TypeConstraint},
        registered_entities::{registered_identifiers, registered_types},
    },
};
use andromeda_ngsi_ld_query::filter::{listed_holders::RegisteredIdentifiers, reading::source_held_targets::TargetHolders};
use std::slice::from_ref;

/// What the registrations serving a query of certain types register.
#[derive(Debug, Clone, Default)]
pub struct TargetCoverage {
    /// What the exclusive, redirect and inclusive ones do: their sources hold
    /// entities of their own.
    pub holding: Vec<RegistrationInfo>,
    /// What the auxiliary ones do: their sources supplement entities held
    /// elsewhere.
    pub supplementing: Vec<RegistrationInfo>,
}

/// A target the registrations of context sources match, by the types they match
/// it by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredTarget {
    /// The target.
    pub target: LinkedTarget,
    /// Who may supply it.
    pub supply: TargetSupply,
}

/// Whether a target is asked of the context sources registered for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetSupply {
    /// The store holds a part of it, or a source registered for it holds
    /// entities of its own: it is asked for.
    Held,
    /// Auxiliary sources alone are registered for it by the types known of it,
    /// so it is asked for once a further type of it leads to a source that may
    /// hold it.
    Supplemented,
}

impl TargetCoverage {
    /// Whether a source may hold the whole of `target`: a registration of one that
    /// holds entities of its own matches it by one of its types and by its
    /// identifier.
    #[must_use]
    pub fn covers(&self, target: &LinkedTarget) -> bool {
        self.holding_matches(&EntitySpecification::of_entity(&target.types, &target.id))
    }

    /// Whether a source that holds entities of its own is registered for one of
    /// `entity_type` at all.
    #[must_use]
    pub fn names(&self, entity_type: &EntityTypeName) -> bool {
        self.holding_matches(&EntitySpecification {
            types: TypeConstraint::OneOf(from_ref(entity_type)),
            ids: &[],
            id_pattern: None,
        })
    }

    /// The split `target` as the sources are registered for it, `None` for one
    /// none is.
    ///
    /// Only the types a source is registered for the target by lead to a part of
    /// it, so the others are left out: a target is asked for again once it gains one
    /// of the first and never for one of the second.
    #[must_use]
    pub fn registration_of(&self, target: LinkedTarget) -> Option<RegisteredTarget> {
        let registered_by = |blocks: &[RegistrationInfo], entity_type: &EntityTypeName| {
            blocks
                .iter()
                .any(|block| registered_types(block, &target.id, from_ref(entity_type)).next().is_some())
        };
        let held = |entity_type: &EntityTypeName| registered_by(&self.holding, entity_type);
        let supply = if target.holders == TargetHolders::StoreAndSources || target.types.iter().any(held) {
            TargetSupply::Held
        } else {
            TargetSupply::Supplemented
        };
        let registered = |entity_type: &&EntityTypeName| held(entity_type) || registered_by(&self.supplementing, entity_type);
        let types: Vec<EntityTypeName> = target.types.iter().filter(registered).cloned().collect(); // clone: the closure reading the target borrows it
        (!types.is_empty()).then(|| RegisteredTarget {
            target: LinkedTarget { types, ..target },
            supply,
        })
    }

    /// The identifiers the sources are registered for entities of `entity_type`
    /// by, none where none is registered for one. `None` where a source is
    /// registered for every entity of the type.
    #[must_use]
    pub fn identifiers_of(&self, entity_type: &EntityTypeName) -> Option<RegisteredIdentifiers> {
        registered_identifiers(self.holding.iter().chain(&self.supplementing), entity_type)
    }

    /// Whether a registration of a source that holds entities of its own matches
    /// `wanted`.
    fn holding_matches(&self, wanted: &EntitySpecification<'_>) -> bool {
        self.holding.iter().any(|registered| wanted.matches_entity_axis(registered))
    }
}

#[cfg(test)]
mod tests {
    use crate::port::{
        linked_target::LinkedTarget,
        target_coverage::{TargetCoverage, TargetSupply},
    };
    use andromeda_ngsi_ld_model::registration::info::RegistrationInfo;
    use andromeda_ngsi_ld_query::filter::reading::source_held_targets::TargetHolders;
    use sonic_rs::json;

    fn registered(entity_type: &str) -> Vec<RegistrationInfo> {
        vec![sonic_rs::from_value(&json!({"entities": [{"type": entity_type}]})).expect("a registration block")]
    }

    fn target(names: &[&str], holders: TargetHolders) -> LinkedTarget {
        LinkedTarget {
            id: "urn:r:1".parse().expect("an identifier"),
            types: names
                .iter()
                .map(|name| format!("https://example.com/{name}").parse().expect("a type"))
                .collect(),
            holders,
        }
    }

    /// Clause 4.3.6.2: an auxiliary source is asked for an entity stored here
    /// and never for one nobody else holds, whole or split.
    #[test]
    fn an_auxiliary_source_covers_only_an_entity_stored_here() {
        let coverage = TargetCoverage {
            holding: registered("https://example.com/Room"),
            supplementing: registered("https://example.com/Floor"),
        };
        for (entity_type, holders, covered) in [
            ("Room", TargetHolders::Sources, true),
            ("Room", TargetHolders::StoreAndSources, true),
            ("Floor", TargetHolders::Sources, false),
            ("Floor", TargetHolders::StoreAndSources, true),
            ("Hall", TargetHolders::StoreAndSources, false),
        ] {
            let target = target(&[entity_type], holders);
            if holders == TargetHolders::Sources {
                pretty_assertions::assert_eq!(coverage.covers(&target), covered, "{entity_type}");
            }
            let asked_for = coverage
                .registration_of(target)
                .is_some_and(|registered| registered.supply == TargetSupply::Held);
            pretty_assertions::assert_eq!(asked_for, covered, "{entity_type} {holders:?}");
        }
    }

    /// Clause 5.12: a registration is matched by type, so a type of the target no
    /// source is registered for it by leads to no part of it.
    #[test]
    fn a_split_target_is_asked_for_by_the_types_a_source_is_registered_for_it_by() {
        let of_floors = json!({"entities": [{"type": "https://example.com/Floor", "idPattern": "^urn:f:"}]});
        let coverage = TargetCoverage {
            holding: [registered("https://example.com/Room"), vec![sonic_rs::from_value(&of_floors).expect("a block")]].concat(),
            supplementing: registered("https://example.com/Hall"),
        };
        for (names, asked_by, supply) in [
            (&["Room", "Cellar", "Hall", "Floor"][..], &["Room", "Hall"][..], Some(TargetSupply::Held)),
            (&["Cellar", "Hall"], &["Hall"], Some(TargetSupply::Supplemented)),
            (&["Cellar", "Floor"], &[], None),
        ] {
            let registration = coverage.registration_of(target(names, TargetHolders::Sources));
            let types: Vec<String> = registration
                .iter()
                .flat_map(|registered| &registered.target.types)
                .map(|name| name.to_string().replace("https://example.com/", ""))
                .collect();
            pretty_assertions::assert_eq!(types, asked_by, "{names:?}");
            pretty_assertions::assert_eq!(registration.map(|registered| registered.supply), supply, "{names:?}");
        }
    }
}
