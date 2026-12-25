//! The part of a split Entity one context source was asked for, and what it
//! answered (clauses 4.3.6.7 and 5.12).

use andromeda_federation::outcome::ForwardedEntities;
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::registration::{forwarding_mode::ForwardingMode, info::RegistrationInfo};
use std::sync::Arc;

/// What the source of one registration was asked of one Entity by one request, and
/// what came back.
#[derive(Debug, Clone)]
pub struct AskedPart {
    /// The Entity.
    pub id: Identifier,
    /// The registration that led to the source.
    pub registration: Identifier,
    /// The mode a part of it is merged by.
    pub mode: ForwardingMode,
    /// The information blocks of the registration the request was made for.
    pub information: Arc<[RegistrationInfo]>,
    /// The types the source is not asked for the Entity by again. Where it answered,
    /// these are all the request named, those of the Entities beside this one
    /// included. Where it did not, they are the ones the Entity was known by.
    pub types: Arc<[EntityTypeName]>,
    /// The part it answered, `None` where it holds none of these types or did not
    /// answer.
    pub state: Option<ReceivedState>,
}

impl AskedPart {
    /// Whether the source of `registration` was asked for what `block`, one of its
    /// blocks, registers.
    pub(crate) fn is_of(&self, registration: &Identifier, block: &RegistrationInfo) -> bool {
        self.registration == *registration && self.information.contains(block)
    }

    /// Whether the source adds to an Entity that exists and never supplies a missing
    /// one (clause 4.3.6.2).
    pub(crate) const fn is_supplement(&self) -> bool {
        match self.mode {
            ForwardingMode::Auxiliary => true,
            ForwardingMode::Inclusive | ForwardingMode::Exclusive | ForwardingMode::Redirect => false,
        }
    }

    /// The part as an answer to merge, without an Entity where there is none.
    pub(crate) fn to_answer(&self) -> ForwardedEntities {
        ForwardedEntities {
            registration_id: Some(self.registration.clone()), // clone: the merge orders the parts by who answered them
            mode: self.mode,
            information: Arc::clone(&self.information),
            entities: self.state.iter().cloned().collect(), // clone: a further answer is merged with this part again
            warnings: Vec::new(),
            linked_map: None,
        }
    }
}
