//! A Temporal Evolution the commit's own entity write established before the
//! commit's history is applied, as the application takes it.
//!
//! A commit recording its history in its own transaction knows what that
//! history makes of an Entity's Temporal Evolution, and the create or update
//! that writes the Entity's identity row writes the evolution there in the
//! same version of the row. The application then reads the evolution rather
//! than writing the row a second time, and writes only what the entity write
//! left to it.

use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_stored_values::entity_type_name_key::EntityTypeNameKey;

/// A Temporal Evolution the commit's own create or update wrote in the
/// identity row, exactly as the commit's one intent for the Entity
/// establishes or extends it: created at the commit's instant where it was
/// missing, modified at it, and recorded under the types the intent states.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EstablishedEvolution {
    /// The Entity.
    pub id: Identifier,
    /// The type keys the evolution was recorded under before the write, in
    /// stored order; `None` where the write brought it into being.
    pub held_type_keys: Option<Vec<EntityTypeNameKey>>,
    /// Which of its type memberships the write landed.
    pub memberships: EstablishedMemberships,
}

/// Which type memberships of an established Temporal Evolution the entity
/// write landed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EstablishedMemberships {
    /// A create minted every membership on both sides with the identity row.
    Landed,
    /// The application lands the membership of every type the evolution
    /// gained.
    Owed,
}
