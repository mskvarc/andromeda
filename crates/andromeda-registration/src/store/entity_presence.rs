//! The answer a registration write reads off the local Entities when it asks
//! whether the broker already holds what a proxied registration would claim
//! (clauses 5.9.2.4 and 5.9.3.4).

/// Whether the local Entities answer an admission question with an Entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityPresence {
    /// At least one local Entity answers the question.
    Present,
    /// No local Entity answers the question.
    Absent,
}
