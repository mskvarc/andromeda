//! This broker's part of the entity a retrieval names, before it is known whether
//! another holder has a part too (clause 5.7.3.4).
//!
//! Whether the entity has data in the window is asked of all of its parts together.
//! A part without any is not answered on its own, and the Scope it has in force when
//! the window opens still belongs to the entity where another part has some.

use crate::{error::TemporalError, service::TemporalReadResult, temporal_not_found_reason::TemporalNotFoundReason};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_document::TemporalDocument;

/// What this broker holds of a retrieved entity it records.
pub enum HeldPart {
    /// Data in the window, read as the retrieval asks for it.
    Answering(TemporalReadResult),
    /// Data in the window, and none of it, nor any other member, that the projection
    /// keeps.
    LeftNoMember(TemporalReadResult),
    /// No data in the window, and this Scope, in force when it opens.
    ScopeInForce(TemporalDocument),
    /// No data in the window, and no Scope in force that the projection keeps.
    WithoutData,
}

impl HeldPart {
    /// The part as the answer to the retrieval of `entity_id`, where no other holder
    /// is asked.
    ///
    /// Clause 5.7.3.4 removes an entity without data in the window, "thus it shall not
    /// appear in the final result set", and clause 5.7.3.5 reduces one "down to only
    /// contain the defined Entity members". One without data or without a member is no
    /// Temporal Evolution to represent.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::NotFound`] for either.
    pub(crate) fn decided_alone(self, entity_id: &Identifier) -> Result<TemporalReadResult, TemporalError> {
        let entity = || entity_id.clone(); // clone: the refusal owns the identifier it names
        match self {
            HeldPart::Answering(result) => Ok(result),
            HeldPart::LeftNoMember(_) => Err(TemporalError::NotFound(TemporalNotFoundReason::ProjectionLeftNothing { entity: entity() })),
            HeldPart::ScopeInForce(_) | HeldPart::WithoutData => Err(TemporalError::NotFound(TemporalNotFoundReason::NoInstanceSelected { entity: entity() })),
        }
    }
}
