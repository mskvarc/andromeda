//! What the local part of a distributed write stands on: the registrations
//! its forwarding chose (clause 4.3.6.3).
//!
//! A distributed write chooses the registrations it is forwarded to before
//! its local part, and the local part stores what no exclusive or redirect
//! registration it chose claims. A registration written in between could
//! claim part of what the local part stores. A commit under a fence therefore
//! runs beside no registration write that may claim. When the registrations
//! changed after the write chose them, it commits nothing if an exclusive or
//! redirect registration now claims part of what it stores, so the write can
//! be sent again and choose again, and commits as chosen otherwise.

use andromeda_ngsi_ld_model::csource_change_revision::CsourceChangeRevision;

/// What the tenant's registrations stood at when a write chose those it is
/// forwarded to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RegistrationFence {
    /// The write considered no registration: a local one (clause 6.3.18), one
    /// on a Snapshot, which is never forwarded (clause 5.2.22), or one the
    /// broker makes itself. Its commit checks nothing.
    #[default]
    Unfenced,
    /// The tenant held no registration when the write chose. Its commit lands
    /// while the tenant still holds none, or while none it holds claims part
    /// of what the commit stores.
    NoneHeld,
    /// The tenant's registrations stood at this change revision when the write
    /// chose. Its commit lands while no later change has committed, or while
    /// no registration claims part of what the commit stores.
    AtRevision(CsourceChangeRevision),
}

/// Whether a fenced commit may land, as the registrations stand once no
/// registration write that may claim can commit beside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FenceStanding {
    /// The registrations are as the write chose them, or claim nothing the
    /// commit stores.
    Stands,
    /// A registration written after the write chose claims part of what the
    /// commit stores, so the commit lands nothing.
    Overtaken,
}

impl RegistrationFence {
    /// Whether a commit under the fence holds off the registration writes
    /// that may claim while it runs.
    #[must_use]
    pub const fn orders_claims(self) -> ClaimOrder {
        match self {
            RegistrationFence::Unfenced => ClaimOrder::Unordered,
            RegistrationFence::NoneHeld | RegistrationFence::AtRevision(_) => ClaimOrder::Ordered,
        }
    }
}

/// Whether a commit runs beside the registration writes that may claim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimOrder {
    /// The commit runs beside them.
    Unordered,
    /// The commit waits for the one committing and holds the next off until
    /// it ends.
    Ordered,
}

#[cfg(test)]
mod tests {
    use crate::registration_fence::{ClaimOrder, RegistrationFence};
    use andromeda_ngsi_ld_model::csource_change_revision::CsourceChangeRevision;

    #[test]
    fn only_a_write_that_chose_registrations_is_ordered_against_their_claims() {
        pretty_assertions::assert_eq!(RegistrationFence::Unfenced.orders_claims(), ClaimOrder::Unordered);
        pretty_assertions::assert_eq!(RegistrationFence::NoneHeld.orders_claims(), ClaimOrder::Ordered);
        pretty_assertions::assert_eq!(
            RegistrationFence::AtRevision(CsourceChangeRevision::from(3)).orders_claims(),
            ClaimOrder::Ordered
        );
    }
}
