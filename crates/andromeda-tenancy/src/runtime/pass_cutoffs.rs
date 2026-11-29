//! The instant before which a due wake a pass leaves unclaimed was already
//! due when an earlier pass ran.
//!
//! A pass claims at most its budget of the wakes due at its cutoff, the
//! longest due first, and the next pass runs at once when it spent the budget.
//! A wake that fell due after the previous pass's cutoff has had no pass pass
//! it over yet: the next pass claims it in turn, so it is not overdue. One
//! that was already due when the previous pass ran and is still unclaimed has
//! been passed over: more wakes are due than the broker loads. A process's
//! first pass follows no earlier one of its own, and every wake due before it
//! waited for a broker that did not load it, so for that pass the cutoff is
//! its own.

use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    time::SystemTime,
};

/// The cutoff of the last pass that began.
#[derive(Debug, Default)]
pub(super) struct PassCutoffs {
    /// When the last pass began, if one has.
    previous: Mutex<Option<SystemTime>>,
}

impl PassCutoffs {
    /// Record that a pass begins at `now`, returning the instant before which
    /// a due wake it leaves unclaimed has been passed over: the previous pass's
    /// cutoff, or `now` for a first pass. A cutoff later than `now`, as after
    /// the clock went back, is taken as `now`.
    pub(super) fn begin(&self, now: SystemTime) -> SystemTime {
        let mut previous = self.lock();
        let passed_over_before = previous.map_or(now, |at| at.min(now));
        *previous = Some(now);
        passed_over_before
    }

    /// The last cutoff, whatever a panicking holder left: every write leaves
    /// a whole value.
    fn lock(&self) -> MutexGuard<'_, Option<SystemTime>> {
        self.previous.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use crate::runtime::pass_cutoffs::PassCutoffs;
    use pretty_assertions::assert_eq;
    use std::time::{Duration, SystemTime};

    fn at(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
    }

    #[test]
    fn a_first_pass_counts_from_its_own_cutoff_and_each_later_one_from_the_pass_before_it() {
        let cutoffs = PassCutoffs::default();

        assert_eq!(cutoffs.begin(at(100)), at(100));
        assert_eq!(cutoffs.begin(at(101)), at(100));
        assert_eq!(cutoffs.begin(at(130)), at(101));
    }

    #[test]
    fn a_clock_that_went_back_counts_from_the_new_cutoff() {
        let cutoffs = PassCutoffs::default();

        assert_eq!(cutoffs.begin(at(100)), at(100));
        assert_eq!(cutoffs.begin(at(50)), at(50));
        assert_eq!(cutoffs.begin(at(60)), at(50));
    }
}
