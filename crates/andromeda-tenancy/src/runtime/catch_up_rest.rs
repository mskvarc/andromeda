//! Resting the wake pass's read of the tenants behind the server's extension
//! versions once a read has found none.
//!
//! The read takes the platform's whole tenant list, and every pass with budget
//! left would run it, several times a second while wakes are frequent. A
//! tenant falls behind only when the server starts shipping a newer version of
//! an extension, which an upgrade of its packages does, so a read that found no
//! tenant behind finds none again until then. Resting the read for
//! [`CATCH_UP_REST`] after such a read postpones the catch-up after an upgrade
//! by at most that long.

use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

/// How long the read rests after a read that found no tenant behind.
const CATCH_UP_REST: Duration = Duration::from_mins(1);

/// When the wake pass next reads the tenants behind the server's extension
/// versions.
#[derive(Debug, Default)]
pub(super) struct CatchUpRest {
    /// The instant before which the read rests, `None` while it does not.
    resting_until: Mutex<Option<Instant>>,
}

/// What a catch-up read found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CatchUpFinding {
    /// Some tenant is behind.
    Behind,
    /// No tenant is behind.
    NoneBehind,
}

impl CatchUpRest {
    /// Whether the read rests at `now`.
    pub(super) fn rests_at(&self, now: Instant) -> bool {
        self.lock().is_some_and(|until| now < until)
    }

    /// Record what a read at `now` found: one that found no tenant behind
    /// rests the next read, one that found some does not.
    pub(super) fn read(&self, now: Instant, finding: CatchUpFinding) {
        *self.lock() = match finding {
            CatchUpFinding::Behind => None,
            CatchUpFinding::NoneBehind => now.checked_add(CATCH_UP_REST),
        };
    }

    /// The resting instant, whatever a panicking holder left: every write
    /// leaves a whole value.
    fn lock(&self) -> MutexGuard<'_, Option<Instant>> {
        self.resting_until.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use crate::runtime::catch_up_rest::{CATCH_UP_REST, CatchUpFinding, CatchUpRest};
    use std::time::{Duration, Instant};

    #[test]
    fn the_read_does_not_rest_before_any_read() {
        assert!(!CatchUpRest::default().rests_at(Instant::now()));
    }

    #[test]
    fn a_read_that_found_no_tenant_behind_rests_the_read_for_the_rest_interval() {
        let rest = CatchUpRest::default();
        let read_at = Instant::now();

        rest.read(read_at, CatchUpFinding::NoneBehind);

        assert!(rest.rests_at(read_at));
        assert!(rest.rests_at(read_at + CATCH_UP_REST.saturating_sub(Duration::from_millis(1))));
        assert!(!rest.rests_at(read_at + CATCH_UP_REST));
    }

    #[test]
    fn a_read_that_found_a_tenant_behind_ends_the_rest() {
        let rest = CatchUpRest::default();
        let read_at = Instant::now();
        rest.read(read_at, CatchUpFinding::NoneBehind);

        rest.read(read_at, CatchUpFinding::Behind);

        assert!(!rest.rests_at(read_at));
    }
}
