//! What an update states about the members the census counts.
//!
//! Every census count is read off a search row's type array and its two
//! instance arrays ([`delta`](crate::entity::census::delta)). An update that
//! knows it leaves those as the stored rows hold them changes no count, and
//! its statement carries no census part at all: no ledger is planned, locked
//! or written.

/// Whether the Entities an update writes may change the members the census
/// counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CountedMembers {
    /// Some Entity may change a type, or the name or family of an attribute
    /// instance, or how many instances it holds, or nothing is known of what
    /// the stored rows hold: the statement counts what its search write
    /// changed.
    MayChange,
    /// Every Entity keeps the types and the attribute instance names and
    /// families its stored search row holds. Sound only where each write lands
    /// against the version whose state it was compared with, so the row it
    /// rewrites is the projection of that state.
    AsStored,
}

impl CountedMembers {
    /// What a batch states when one more Entity of it states `entity`: it
    /// keeps the counted members only if every Entity does.
    #[must_use]
    pub const fn and(self, entity: CountedMembers) -> CountedMembers {
        match (self, entity) {
            (CountedMembers::AsStored, CountedMembers::AsStored) => CountedMembers::AsStored,
            (CountedMembers::MayChange, CountedMembers::AsStored | CountedMembers::MayChange) | (CountedMembers::AsStored, CountedMembers::MayChange) => {
                CountedMembers::MayChange
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::entity::census::counted_members::CountedMembers::{AsStored, MayChange};

    #[test]
    fn a_batch_keeps_the_counted_members_only_when_every_entity_does() {
        pretty_assertions::assert_eq!(AsStored.and(AsStored), AsStored);
        pretty_assertions::assert_eq!(AsStored.and(MayChange), MayChange);
        pretty_assertions::assert_eq!(MayChange.and(AsStored), MayChange);
        pretty_assertions::assert_eq!(MayChange.and(MayChange), MayChange);
    }
}
