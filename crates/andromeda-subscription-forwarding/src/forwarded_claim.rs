//! The placement of a copy of a local subscription at a registration's context
//! source: claimed before the copy is sent, and settled by what the source
//! answered.
//!
//! A source may notify under a copy as soon as it holds it, and this broker
//! answers a notification under an identifier it does not know with 404, which
//! the source takes as final. So the copy is recorded, and its identifier
//! routed, before it is sent. The claim also keeps two placements of the same
//! copy from both sending one, since the second finds the first recorded.
//!
//! A claim holds a lease until the source's answer settles it. A placement cut
//! off before that (by the request deadline, a shutdown or a crash) and one the
//! source gave no verdict on leave the claim standing, and the copy is sent
//! again under the identifier claimed once the lease has run out. A source
//! holding that copy already answers the second creation with `AlreadyExists`,
//! so it never holds two. Only a source refusing the copy as sent ends a claim
//! without one, since a source that is not reached now may be reached later. A
//! refusal for a reason that can pass, the credentials or the route, does so once
//! it has lasted a day. Any refusal can be decided before the source looks for the
//! copy, so the copy is then owed its deletion like any the source may hold.
//!
//! A claim is for the copy recorded at the registration, or for one that takes
//! its place where the source takes no update of it. The recorded copy then
//! stays recorded and goes on notifying until the source has accepted its
//! replacement, and the change from one to the other is one change of the
//! record. A notification under a claimed copy shows that its source holds it,
//! whatever became of the answer, so it settles the claim as an acceptance does,
//! and the source is not listened to under a replacement and the copy before it.

use crate::{copy_members::CopyMember, redirect_ledger::DebtKey};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use enumset::EnumSet;

/// Whether the placement of a copy was claimed at a registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForwardedClaim {
    /// The copy is recorded under a lease, and is to be sent.
    Claimed,
    /// Nothing was recorded, and nothing is to be sent: a copy of the
    /// subscription is recorded at the registration already, or the
    /// subscription, the registration or the copy to replace does not exist.
    Declined,
}

/// A placement whose source has not settled it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenClaim {
    /// The recorded copy itself was not confirmed by the source.
    Recorded,
    /// The copy under this identifier takes the recorded one's place once the
    /// source has accepted it.
    Replacement(Identifier),
}

/// What the source's answer says it holds under a claimed identifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeldCopy {
    /// The source accepted the copy as it was sent.
    AsSent {
        /// The members the copy was sent with.
        members: EnumSet<CopyMember>,
        /// The debt of the recorded copy when what was sent was read, `None`
        /// when it owed nothing. What was sent settles that debt and no later
        /// one.
        settles: Option<DebtKey>,
    },
    /// The source holds what an earlier send left, by its own answer or by a
    /// notification under it. That send was written from the state the claim
    /// names a debt for, so it settles that debt, and one written since stays.
    EarlierSend,
}

/// A placement its source has accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettledPlacement {
    /// The identifier the copy was claimed and sent under.
    pub claimed: Identifier,
    /// The identifier the source holds it under, which is the one it notifies
    /// under (clause 5.2.12).
    pub assigned: Identifier,
    /// What the source holds.
    pub held: HeldCopy,
}

/// Whether the record of a copy still stood when its placement settled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacementRecord {
    /// The copy is recorded as settled.
    Settled,
    /// The subscription or the registration was deleted, or the copy
    /// withdrawn, while the copy was on its way, so the source holds a copy
    /// nothing records.
    Gone,
}
