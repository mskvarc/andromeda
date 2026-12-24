//! The copies a run of attempts still asks a context source to delete that their
//! registration names no more.
//!
//! The deletion of a copy under an identifier this broker minted is recorded under
//! the registration, whose source is another one by now and answers that it holds
//! none, which ends a deletion. So a run holds each such copy here until it lets
//! go of it. Until then the background pass asks nobody about the copy, and
//! whoever asks another source, the removal of the registration or a run at the
//! source after this one, does not take such an answer for the last word.
//!
//! A registration can name a third source while the run at the first goes on, and
//! what the first still holds is then asked for at the second as well. Each run
//! holds the copy, and the last one to let go of it hands it on.
//!
//! A copy under an identifier its source assigned is known to its run alone, since
//! another source may hold a subscription of its own under it.
//!
//! The runs end with the tenant's runtime and what they hold ends with them. Nobody
//! can ask the source before after that, so the one the registration names is
//! asked for whatever is still owed.

use crate::minted_subscription_id::IdentifierOrigin;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use dashmap::DashMap;
use std::sync::Arc;

/// Whether the source a registration named before may store a copy after it answered
/// that it holds none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LateArrival {
    /// Until the instant recorded with the deletion the copy is owed, if one is.
    AsRecorded,
    /// The request that places the copy ended without a verdict, so it may at any
    /// time the run asks it.
    Possible,
}

/// The copies held, each with the number of runs that hold it.
#[derive(Debug, Default)]
pub(crate) struct LeftCopies {
    /// How many runs hold a copy, by the identifier it carries at its source.
    runs: DashMap<Identifier, usize>,
}

impl LeftCopies {
    /// The copy `remote` for one run, held until the run drops it when its deletion
    /// is owed. `arrival` says whether its source may still come to store it.
    pub(crate) fn take(self: &Arc<Self>, remote: Identifier, arrival: LateArrival) -> LeftCopy {
        match IdentifierOrigin::of(&remote) {
            IdentifierOrigin::Minted => LeftCopy::Owed(self.hold(remote, arrival)),
            IdentifierOrigin::Assigned => LeftCopy::Unowed(remote),
        }
    }

    /// Hold `remote` for one run, until what this answers is dropped.
    fn hold(self: &Arc<Self>, remote: Identifier, arrival: LateArrival) -> CopyHold {
        *self.runs.entry(remote.clone()).or_default() += 1; // clone: the hold outlives the call and names the copy it lets go of
        CopyHold {
            remote,
            arrival,
            copies: Arc::clone(self),
        }
    }

    /// Whether a run holds `remote`.
    pub(crate) fn is_held(&self, remote: &Identifier) -> bool {
        self.runs.contains_key(remote)
    }
}

/// One copy at the source its registration named before, as one run has it.
#[derive(Debug)]
pub(crate) enum LeftCopy {
    /// Under an identifier this broker minted. Its deletion is owed at the
    /// registration, so another source can be asked for it.
    Owed(CopyHold),
    /// Under this identifier, which its source assigned. No other source is ever
    /// asked about it.
    Unowed(Identifier),
}

impl LeftCopy {
    /// The identifier the copy carries at its source.
    pub(crate) const fn remote(&self) -> &Identifier {
        match self {
            LeftCopy::Owed(hold) => hold.remote(),
            LeftCopy::Unowed(remote) => remote,
        }
    }
}

/// One copy as one run holds it, which its drop lets go of.
#[derive(Debug)]
pub(crate) struct CopyHold {
    /// The identifier the copy carries at its source.
    remote: Identifier,
    /// Whether that source may still come to store it.
    arrival: LateArrival,
    /// Where it is held.
    copies: Arc<LeftCopies>,
}

impl CopyHold {
    /// The identifier the copy carries at its source.
    pub(crate) const fn remote(&self) -> &Identifier {
        &self.remote
    }

    /// Whether that source may store the copy after it answered that it holds none.
    pub(crate) const fn arrival(&self) -> LateArrival {
        self.arrival
    }

    /// Let go of the copy, answering the identifier it carries at its source.
    pub(crate) fn let_go(self) -> Identifier {
        self.remote.clone() // clone: the drop that ends the hold reads it
    }
}

impl Drop for CopyHold {
    fn drop(&mut self) {
        self.copies.runs.remove_if_mut(&self.remote, |_, runs| {
            *runs = runs.saturating_sub(1);
            *runs == 0
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::left_copies::{LateArrival, LeftCopies, LeftCopy};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use std::sync::Arc;

    #[test]
    fn a_copy_two_runs_hold_is_held_until_both_let_go_of_it() {
        let copies = Arc::new(LeftCopies::default());
        let remote: Identifier = "urn:ngsi-ld:Subscription:forwarded-1".parse().expect("a URI");
        let first = copies.take(remote.clone(), LateArrival::AsRecorded);
        let second = copies.take(remote.clone(), LateArrival::Possible);

        drop(first);
        assert!(copies.is_held(&remote));

        drop(second);
        assert!(!copies.is_held(&remote));
        assert!(copies.runs.is_empty());
    }

    /// The other source may hold a copy of its own under the same identifier, which
    /// a hold would keep from being deleted there.
    #[test]
    fn a_copy_under_an_identifier_its_source_assigned_is_not_held() {
        let copies = Arc::new(LeftCopies::default());
        let remote: Identifier = "urn:ngsi-ld:Subscription:1".parse().expect("a URI");

        let left = copies.take(remote.clone(), LateArrival::AsRecorded);

        assert!(matches!(left, LeftCopy::Unowed(_)));
        assert!(!copies.is_held(&remote));
    }
}
