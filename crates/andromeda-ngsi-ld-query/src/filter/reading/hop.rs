//! One `rel{...}` step of a Query Term.

use crate::filter::reading::source_held_targets::SourceHeldTargets;
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, entity_type_iri::EntityTypeIri};

/// One clause 4.9 `LinkedEntityRelation` step: the Relationship crossed into
/// the Entities it names, and the types such an Entity must carry one of.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
pub struct Hop {
    /// The Relationship the hop crosses, expanded.
    pub(super) relationship: AttributeIri,
    /// The expanded types an Entity the hop reaches must carry one of, empty
    /// when the term names none.
    pub(super) guard_types: Vec<EntityTypeIri>,
    /// The entities the hop does not land on, `None` for none. A filter as
    /// written passes over none, and is serialised without the member.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) passed_over: Option<SourceHeldTargets>,
}

impl Hop {
    /// The Relationship the hop crosses.
    #[must_use]
    pub const fn relationship(&self) -> &AttributeIri {
        &self.relationship
    }

    /// The types an Entity the hop reaches must carry one of, empty when any
    /// Entity is admitted.
    #[must_use]
    pub const fn guard_types(&self) -> &[EntityTypeIri] {
        self.guard_types.as_slice()
    }

    /// The entities the hop does not land on: each was judged by all its parts
    /// beside the term that crosses it, `None` when none was.
    #[must_use]
    pub const fn passed_over(&self) -> Option<&SourceHeldTargets> {
        self.passed_over.as_ref()
    }
}
