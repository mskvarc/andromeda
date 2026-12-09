//! What one batch create or update landed, and which Temporal Evolutions it
//! wrote beside the current state it wrote.

use crate::entity::{landed_entity::LandedEntity, written_entities::WrittenEntities, written_evolution::WrittenEvolution};

/// The Entities one batch create or update landed or refused, and the
/// evolutions it wrote for them.
#[derive(Debug)]
pub struct WrittenStates {
    /// Every Entity the statement gave its current state, and every one whose
    /// write it refused because it holds a later instant (clause 4.8).
    pub written: WrittenEntities<LandedEntity>,
    /// The landed Entities whose Temporal Evolution the statement wrote
    /// beside their current state. An Entity it was not asked to establish
    /// one for, and an identity row a create revived, keep the evolution they
    /// held, so none of those is here.
    pub evolutions: Vec<WrittenEvolution>,
}

impl WrittenStates {
    /// A statement that wrote nothing and refused nothing.
    #[must_use]
    pub const fn none() -> WrittenStates {
        WrittenStates {
            written: WrittenEntities::none(),
            evolutions: Vec::new(),
        }
    }
}
