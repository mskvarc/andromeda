//! The places in the runtime cache that woken builds in flight hold.
//!
//! A wake pass wakes the tenants it claimed concurrently, and a wake takes a
//! place before it builds a runtime: a free one, or one it makes by unloading
//! a runtime no request holds. The place counts as taken beside the cached
//! runtimes until the build has cached its runtime, lost the tenant to a
//! request or failed, so a wake checking for room while others still build
//! sees their places as taken. Checking for room, unloading to make it and
//! taking the place run one wake at a time, so two wakes never count one free
//! place twice or unload the same runtime, and the wakes of one pass never
//! cache more runtimes than they found places for.
//!
//! A request takes no place here and never waits for the turn. Its cold build
//! counts the places woken builds hold as taken when it makes room for itself,
//! so it unloads a runtime rather than fill a place a wake is about to cache
//! its runtime into.

use crate::{database::TenantDatabase, runtime::TenantRuntimeManager, state_factory::TenantStateFactory, tenant_ref::TenantRef};
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::{Mutex, MutexGuard};

/// The places woken builds in flight hold, and the turn wakes take them in.
#[derive(Default)]
pub(super) struct WokenPlaces {
    /// Held by the one wake checking for room, unloading a runtime to make
    /// some and taking a place.
    turn: Mutex<()>,
    /// How many places woken builds in flight hold.
    held: AtomicUsize,
}

impl WokenPlaces {
    /// Wait for the turn to take a place, which no other wake has until this
    /// one takes its place or lets the turn go.
    async fn turn(&self) -> PlaceTurn<'_> {
        PlaceTurn {
            places: self,
            _turn: self.turn.lock().await,
        }
    }

    /// How many places woken builds in flight hold.
    fn held(&self) -> usize {
        self.held.load(Ordering::Acquire)
    }
}

/// One wake's turn to take a place.
struct PlaceTurn<'a> {
    /// The places the turn takes from.
    places: &'a WokenPlaces,
    /// Keeps every other wake from taking a place while this one decides.
    _turn: MutexGuard<'a, ()>,
}

impl<'a> PlaceTurn<'a> {
    /// Take a place, ending the turn.
    fn take(self) -> WokenPlace<'a> {
        self.places.held.fetch_add(1, Ordering::AcqRel);
        WokenPlace { held: &self.places.held }
    }
}

/// A place a woken build in flight holds, given back when it drops.
#[must_use = "a place is given back as soon as it drops"]
pub(super) struct WokenPlace<'a> {
    /// The count of held places this one is part of.
    held: &'a AtomicUsize,
}

impl Drop for WokenPlace<'_> {
    fn drop(&mut self) {
        self.held.fetch_sub(1, Ordering::AcqRel);
    }
}

impl<D: TenantDatabase, F: TenantStateFactory> TenantRuntimeManager<D, F> {
    /// The places taken: the runtimes cached and the places woken builds in
    /// flight hold.
    pub(super) fn places_taken(&self) -> usize {
        self.runtimes.len().saturating_add(self.woken_places.held())
    }

    /// Take a place for the woken `tenant_ref`, unloading runtimes until a
    /// place is free under `max_resident`, or `None` when no place can be made.
    ///
    /// A cache past its cap is unloaded down under it, so a wake never leaves
    /// more runtimes cached than the cap. Each unload removes one runtime, so
    /// the runtimes cached when the turn begins bound how many it unloads.
    pub(super) async fn take_place_for_woken(&self, tenant_ref: &TenantRef) -> Option<WokenPlace<'_>> {
        let turn = self.woken_places.turn().await;
        let max_resident = self.config.residency.max_resident.get();
        for _ in 0..self.runtimes.len() {
            if self.places_taken() < max_resident {
                break;
            }
            if !self.unload_for_woken(tenant_ref).await {
                return None;
            }
        }
        (self.places_taken() < max_resident).then(|| turn.take())
    }

    /// Unload one runtime for the woken `tenant_ref`, returning whether one
    /// was unloaded.
    ///
    /// The runtime unloaded is the least recently used no request holds that
    /// is past any woken lifetime. With none, a woken runtime whose work has
    /// run gives up its own place first: a request may have taken the place
    /// the wake pass counted on.
    async fn unload_for_woken(&self, tenant_ref: &TenantRef) -> bool {
        self.evict_one_for_wake(tenant_ref).await || (self.release_drained_woken(1).await > 0 && self.evict_one_for_wake(tenant_ref).await)
    }

    /// Take a free place, unloading nothing, or `None` when every place is
    /// taken.
    pub(super) async fn take_free_place(&self) -> Option<WokenPlace<'_>> {
        let turn = self.woken_places.turn().await;
        (self.places_taken() < self.config.residency.max_resident.get()).then(|| turn.take())
    }
}

#[cfg(test)]
mod tests {
    use crate::runtime::woken_place::WokenPlaces;
    use pretty_assertions::assert_eq;
    use std::time::Duration;
    use tokio::time::timeout;

    #[tokio::test]
    async fn a_taken_place_is_held_until_it_drops() {
        let places = WokenPlaces::default();

        let first = places.turn().await.take();
        let second = places.turn().await.take();
        assert_eq!(places.held(), 2);
        drop(first);
        assert_eq!(places.held(), 1);
        drop(second);
        assert_eq!(places.held(), 0);
    }

    #[tokio::test]
    async fn a_turn_waits_until_the_turn_before_it_ends() {
        let places = WokenPlaces::default();
        let deciding = places.turn().await;

        assert!(
            timeout(Duration::from_millis(50), places.turn()).await.is_err(),
            "a second wake decides only once the first has"
        );
        let held = deciding.take();
        let next = timeout(Duration::from_millis(50), places.turn()).await;
        assert!(next.is_ok(), "taking the place ends the turn");
        drop(next);
        drop(held);
    }
}
