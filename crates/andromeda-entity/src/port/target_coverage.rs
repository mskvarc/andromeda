//! Which targets of a Relationship a context source is registered for (clauses
//! 4.5.23.1 and 5.12).
//!
//! A tenant's Relationships may name any number of entities that nobody holds.
//! Only one a registration matches can be asked for, so only those count
//! towards what a request may gather (clause 4.12).

use crate::port::linked_target::LinkedTarget;
use andromeda_ngsi_ld_lexicon::entity_type_name::EntityTypeName;
use andromeda_ngsi_ld_model::{
    registration::info::RegistrationInfo,
    registration_matching::entity_specification::{EntitySpecification, TypeConstraint},
};
use std::slice::from_ref;

/// What the registrations serving a query of certain types register.
#[derive(Debug, Clone, Default)]
pub struct TargetCoverage(Vec<RegistrationInfo>);

impl TargetCoverage {
    /// The coverage of `registered`.
    #[must_use]
    pub const fn new(registered: Vec<RegistrationInfo>) -> TargetCoverage {
        TargetCoverage(registered)
    }

    /// Whether a source may hold `target`: a registration matches it by one of
    /// the types declared of it and by its identifier.
    #[must_use]
    pub fn covers(&self, target: &LinkedTarget) -> bool {
        self.matches(&EntitySpecification::of_entity(&target.object_types, &target.id))
    }

    /// Whether a source is registered for an entity of `object_type` at all.
    #[must_use]
    pub fn names(&self, object_type: &EntityTypeName) -> bool {
        self.matches(&EntitySpecification {
            types: TypeConstraint::OneOf(from_ref(object_type)),
            ids: &[],
            id_pattern: None,
        })
    }

    /// Whether a registration matches `wanted`.
    fn matches(&self, wanted: &EntitySpecification<'_>) -> bool {
        self.0.iter().any(|registered| wanted.matches_entity_axis(registered))
    }
}
