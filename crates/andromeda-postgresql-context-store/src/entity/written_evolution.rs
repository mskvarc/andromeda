//! The Temporal Evolution a create or update writes in the identity row
//! beside the current state it writes.
//!
//! A commit recording its history in its own transaction holds one intent per
//! Entity, stating the Entity's types at the commit's instant, so what that
//! history makes of the Entity's Temporal Evolution (clause 4.5.6) is known
//! before it is applied. The statement writing the identity row writes the
//! evolution in the same version of the row, and the history application
//! reads what it wrote instead of writing the row a second time. An Entity
//! whose history lands elsewhere has its evolution put back as the row held
//! it before the statement.

use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_stored_values::entity_type_name_key::EntityTypeNameKey;
use chrono::{DateTime, Utc};

/// The Temporal Evolution an identity row held before an update extended it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldEvolution {
    /// Its clause 4.8 `modifiedAt`.
    pub modified_at: DateTime<Utc>,
    /// The keys of the types it was recorded under, in stored order.
    pub type_keys: Vec<EntityTypeNameKey>,
}

/// The Temporal Evolution one statement wrote beside the current state of an
/// Entity, as its commit's history establishes or extends it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WrittenEvolution {
    /// A create minted the identity row with the evolution, created and
    /// modified at the commit's instant under the Entity's types, and with
    /// every type membership on both sides.
    Minted(Identifier),
    /// An update merged the commit's instant and the Entity's types into the
    /// evolution of the row, and wrote none of its type memberships.
    Merged {
        /// The Entity.
        id: Identifier,
        /// The evolution the row held before, `None` where the update brought
        /// it into being.
        held: Option<HeldEvolution>,
    },
}

impl WrittenEvolution {
    /// The Entity whose evolution was written.
    #[must_use]
    pub const fn id(&self) -> &Identifier {
        match self {
            WrittenEvolution::Minted(id) | WrittenEvolution::Merged { id, .. } => id,
        }
    }
}
