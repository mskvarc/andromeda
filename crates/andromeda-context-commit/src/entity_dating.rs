//! Who gives an Entity the clause 4.8 times its current state holds.

use andromeda_ngsi_ld_model::entity_system_times::EntitySystemTimes;

/// Who gives an Entity its `createdAt` and `modifiedAt`.
///
/// Clause 4.8 has the broker date what a client enters and modifies, so the
/// write of a client never names a time. What a Snapshot stores was entered and
/// modified where its queries retrieved it from (clause 5.16.1.4).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum EntityDating {
    /// The commit does: a new Entity is created, and any other modified, at the
    /// instant the write was accepted.
    #[default]
    Commit,
    /// The Entity a Snapshot captured has these, and the instant of the commit
    /// for one that is missing.
    Captured(EntitySystemTimes),
}

impl EntityDating {
    /// The times the Entity was captured with, `None` for a write the commit
    /// dates alone.
    #[must_use]
    pub fn captured(&self) -> Option<EntitySystemTimes> {
        match self {
            EntityDating::Commit => None,
            EntityDating::Captured(times) => (!times.is_empty()).then_some(*times),
        }
    }
}
