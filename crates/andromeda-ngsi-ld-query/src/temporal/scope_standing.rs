//! Whether a temporal read has a use for the Scope of the entities it reads
//! (clauses 4.18 and 4.21).

/// Whether a read keeps the reified Scope of a Temporal Evolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeStanding {
    /// The Scope stays.
    Kept,
    /// The Scope goes.
    LeftOut,
}
