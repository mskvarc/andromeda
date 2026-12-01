//! What a reload of one branch's candidate index needs from the mutations
//! applied to that branch while it builds.
//!
//! A reload lists the branch's active subscriptions and builds a fresh index
//! from the listing without the index lock, then swaps it in under one short
//! exclusive guard. The listing is read under a mark drawn from the counter
//! every read's ticket comes from, so it counts as one read of every
//! subscription, begun at the mark. Each mutation, an insert or a removal,
//! carries the ticket of the read it came from and is ordered against the
//! listing by it, as the reads of one subscription are ordered among
//! themselves:
//!
//! - A mutation newer than the mark is journaled while a reload builds and
//!   replayed onto the built index before the swap, so the swap neither loses
//!   a subscription put in force nor resurrects one removed meanwhile.
//! - A mutation older than the listing in force is not applied: the listing
//!   was read after it and already holds what it read, or something newer.
//! - A build older than the listing in force, finished after a newer reload
//!   swapped in, is dropped.
//!
//! The journal and the mark in force change only while the index lock is held
//! exclusively or under this state's own entry lock, which every mutation
//! takes inside the index guard, so a mutation is either applied before a
//! reload opens or journaled for it.

use crate::{indexed_subscription::IndexedSubscription, refresh_order::RefreshTicket};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;

/// One mutation of a branch's subscriptions in force.
#[derive(Clone, Debug)]
pub(crate) enum JournaledChange {
    /// The subscription was put in force as it stands here, its place
    /// already prepared.
    Upserted(IndexedSubscription),
    /// The subscription with this identifier was taken out of force.
    Removed(Identifier),
}

/// A mutation applied while a reload built, with the ticket of the read it
/// came from.
#[derive(Clone, Debug)]
pub(crate) struct JournaledMutation {
    /// The ticket of the read the mutation came from.
    pub(crate) ticket: RefreshTicket,
    /// The mutation.
    pub(crate) change: JournaledChange,
}

/// Whether a mutation takes effect in the index in force.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Admission {
    /// The mutation is newer than the listing in force: it takes effect.
    Apply,
    /// The listing in force was read after the mutation's read: it is
    /// dropped.
    Stale,
}

/// Whether a finished build replaces the index in force.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Settlement {
    /// The build's listing is the newest: it is swapped in.
    Swap,
    /// A newer listing is in force already: the build is dropped.
    Stale,
}

/// The reload state of one branch.
#[derive(Debug, Default)]
pub(crate) struct BranchReload {
    /// The mark of the listing the index in force was built from, `None`
    /// before the first reload.
    listed_at: Option<RefreshTicket>,
    /// The reloads of the branch building now.
    building: usize,
    /// The mutations applied since the earliest reload building now opened,
    /// in the order they were applied; empty while none builds.
    journal: Vec<JournaledMutation>,
}

impl BranchReload {
    /// Open the journal for one reload about to list the branch.
    pub(crate) const fn open(&mut self) {
        self.building = self.building.saturating_add(1);
    }

    /// Whether a mutation read under `ticket` takes effect, journaling it as
    /// `change` names it while a reload builds.
    pub(crate) fn admit(&mut self, ticket: RefreshTicket, change: impl FnOnce() -> JournaledChange) -> Admission {
        if self.listed_at.is_some_and(|listed_at| ticket < listed_at) {
            return Admission::Stale;
        }
        if self.building > 0 {
            self.journal.push(JournaledMutation { ticket, change: change() });
        }
        Admission::Apply
    }

    /// The journaled mutations from position `from` on that are newer than
    /// `mark`, with the position after the last journaled one.
    pub(crate) fn newer_than(&self, mark: RefreshTicket, from: usize) -> (impl Iterator<Item = &JournaledMutation>, usize) {
        let pending = self.journal.get(from..).unwrap_or_default();
        (pending.iter().filter(move |mutation| mutation.ticket > mark), self.journal.len())
    }

    /// Settle a build whose listing was read under `mark`, recording it as the
    /// listing in force when it is the newest.
    pub(crate) fn settle(&mut self, mark: RefreshTicket) -> Settlement {
        if self.listed_at.is_some_and(|listed_at| listed_at > mark) {
            return Settlement::Stale;
        }
        self.listed_at = Some(mark);
        Settlement::Swap
    }

    /// Whether no reload builds and nothing is journaled.
    #[cfg(test)]
    pub(crate) const fn is_idle(&self) -> bool {
        self.building == 0 && self.journal.is_empty()
    }

    /// Close the journal for one reload that settled or was abandoned,
    /// dropping it once no reload builds.
    pub(crate) fn close(&mut self) {
        self.building = self.building.saturating_sub(1);
        if self.building == 0 {
            self.journal.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        cache::branch_reload::{Admission, BranchReload, JournaledChange, Settlement},
        refresh_order::RefreshOrder,
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use pretty_assertions::assert_eq;

    fn removal() -> JournaledChange {
        JournaledChange::Removed("urn:ngsi-ld:Subscription:journaled".parse::<Identifier>().expect("a valid identifier"))
    }

    #[test]
    fn a_mutation_applied_while_no_reload_builds_is_not_journaled() {
        let counter = RefreshOrder::default();
        let mut branch = BranchReload::default();
        assert_eq!(branch.admit(counter.ticket(), removal), Admission::Apply);
        assert!(branch.is_idle());
    }

    #[test]
    fn only_the_mutations_newer_than_the_mark_are_replayed_from_the_cursor_on() {
        let counter = RefreshOrder::default();
        let mut branch = BranchReload::default();
        let before = counter.ticket();
        branch.open();
        let mark = counter.ticket();
        let after = counter.ticket();
        let later = counter.ticket();
        for ticket in [before, after, later] {
            assert_eq!(branch.admit(ticket, removal), Admission::Apply);
        }
        let (newer, journaled) = branch.newer_than(mark, 0);
        assert_eq!(newer.map(|mutation| mutation.ticket).collect::<Vec<_>>(), vec![after, later]);
        assert_eq!(journaled, 3);
        let (newer, _) = branch.newer_than(mark, 2);
        assert_eq!(newer.map(|mutation| mutation.ticket).collect::<Vec<_>>(), vec![later]);
    }

    #[test]
    fn a_mutation_read_before_the_listing_in_force_is_stale() {
        let counter = RefreshOrder::default();
        let mut branch = BranchReload::default();
        let before = counter.ticket();
        branch.open();
        let mark = counter.ticket();
        assert_eq!(branch.settle(mark), Settlement::Swap);
        branch.close();
        assert_eq!(branch.admit(before, removal), Admission::Stale);
        assert_eq!(branch.admit(counter.ticket(), removal), Admission::Apply);
    }

    #[test]
    fn a_build_older_than_the_listing_in_force_is_stale() {
        let counter = RefreshOrder::default();
        let mut branch = BranchReload::default();
        let older = counter.ticket();
        let newer = counter.ticket();
        assert_eq!(branch.settle(newer), Settlement::Swap);
        assert_eq!(branch.settle(older), Settlement::Stale);
    }

    #[test]
    fn the_journal_is_kept_until_the_last_reload_building_closes() {
        let counter = RefreshOrder::default();
        let mut branch = BranchReload::default();
        branch.open();
        branch.open();
        assert_eq!(branch.admit(counter.ticket(), removal), Admission::Apply);
        branch.close();
        assert_eq!(branch.newer_than(counter.ticket(), 0).1, 1);
        branch.close();
        assert!(branch.is_idle());
    }
}
