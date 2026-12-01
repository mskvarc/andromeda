//! One reload of a branch of the subscription cache, from the mark its listing
//! is read under to the swap of the index built from it.
//!
//! The index is built and the mutations journaled meanwhile are replayed onto
//! it without the index lock; the exclusive guard is taken only to replay what
//! arrived since and to swap the built index in. The index it replaces is
//! dropped after the guard is released. A pass dropped before it swaps, as a
//! failed or cancelled listing leaves it, closes its journal and changes
//! nothing.

use crate::{
    cache::{
        SubscriptionCache,
        branch_reload::{JournaledChange, JournaledMutation, Settlement},
    },
    candidate_index::CandidateIndex,
    refresh_order::RefreshTicket,
};
use andromeda_context_space::context_target::ContextTarget;

/// A reload of one branch whose listing is read under `mark`.
#[derive(Debug)]
pub(super) struct ReloadPass<'c> {
    /// The cache reloaded.
    cache: &'c SubscriptionCache,
    /// The branch reloaded.
    target: &'c ContextTarget,
    /// The ticket the listing is read under, `None` once the pass has closed
    /// its journal.
    mark: Option<RefreshTicket>,
    /// How far into the branch's journal the built index has been replayed.
    replayed: usize,
}

impl<'c> ReloadPass<'c> {
    /// Open the journal of `target` and draw the mark, before the listing is
    /// sent. Both happen under the journal's entry lock, which every mutation
    /// takes too, so a mutation newer than the mark is journaled.
    pub(super) fn begin(cache: &'c SubscriptionCache, target: &'c ContextTarget) -> ReloadPass<'c> {
        let mark = {
            let mut branch = cache.reloads.entry(target.clone()).or_default(); // clone: the cache keeps the branch's reload state under its own key
            branch.open();
            cache.refreshes.ticket()
        };
        ReloadPass {
            cache,
            target,
            mark: Some(mark),
            replayed: 0,
        }
    }

    /// Replay onto `built` the mutations journaled since the last catch-up
    /// that are newer than the listing, without the index lock.
    pub(super) fn catch_up(&mut self, built: &mut CandidateIndex) {
        let Some(mark) = self.mark else {
            return;
        };
        let pending: Vec<JournaledMutation> = self.cache.reloads.get(self.target).map_or_else(Vec::new, |branch| {
            let (newer, journaled) = branch.newer_than(mark, self.replayed);
            let pending = newer.cloned().collect(); // clone: the journal's entry lock is released before the replay places each geoQ
            self.replayed = journaled;
            pending
        });
        for mutation in pending {
            replay(built, &mutation.change);
        }
    }

    /// Put `built` in force for the branch, unless a newer listing is in force
    /// already: under one exclusive guard, replay what was journaled since the
    /// last catch-up and swap.
    ///
    /// The pass keeps its mark until the journal is closed, so a panic under
    /// the guard still closes it when the pass drops.
    pub(super) fn swap(mut self, mut built: CandidateIndex) {
        let Some(mark) = self.mark else {
            return;
        };
        let replaced = {
            let mut indices = self.cache.indices.write();
            let Some(mut branch) = self.cache.reloads.get_mut(self.target) else {
                return;
            };
            let (newer, _) = branch.newer_than(mark, self.replayed);
            for mutation in newer {
                replay(&mut built, &mutation.change);
            }
            let replaced = match branch.settle(mark) {
                Settlement::Swap => indices.insert(self.target.clone(), built), // clone: the index map owns its keys
                Settlement::Stale => Some(built),
            };
            branch.close();
            self.mark = None;
            replaced
        };
        drop(replaced);
    }
}

impl Drop for ReloadPass<'_> {
    fn drop(&mut self) {
        if self.mark.take().is_some()
            && let Some(mut branch) = self.cache.reloads.get_mut(self.target)
        {
            branch.close();
        }
    }
}

/// Apply one journaled mutation to `built`, as the cache applied it to the
/// index in force.
fn replay(built: &mut CandidateIndex, change: &JournaledChange) {
    match change {
        JournaledChange::Upserted(indexed) => built.insert(indexed.clone()), // clone: the journal keeps its entry for the other reloads building
        JournaledChange::Removed(id) => {
            built.remove(id);
        }
    }
}
