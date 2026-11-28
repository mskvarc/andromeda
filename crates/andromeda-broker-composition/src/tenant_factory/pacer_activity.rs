//! What the background pacer counts of a tenant's activity: when a request
//! last used it, how often its obligations may have changed, and how often its
//! data may have been written.
//!
//! The pacer decides by these counts alone. A verdict remembers the change
//! count it was read under and stands only while it holds; work only a write
//! can create remembers the write count it last ran under and runs again only
//! once it moved; a tenant a request used within the cadence holds connections
//! already, so its ticks neither read nor take turns.

use crate::tenant_factory::obligation_source::PassReach;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::time::Instant;

/// The counts of one tenant's activity the pacer decides by.
#[derive(Debug)]
pub(super) struct TenantActivity {
    /// How recent a use lets a tick run without reading or taking turns.
    cadence: Duration,
    /// The instant [`TenantActivity::last_used`] is measured from.
    origin: Instant,
    /// When a request last reached for or let go of the runtime, as
    /// nanoseconds after `origin` plus one; zero before the first use.
    last_used: AtomicU64,
    /// How many times the tenant's obligations may have changed since the
    /// pacer started: each request reaching for or letting go of the runtime,
    /// each background pass that ran to completion, and each piece of work a
    /// pass handed off that ended.
    changes: AtomicU64,
    /// How many times the tenant's data may have been written since the pacer
    /// started: each request reaching for or letting go of the runtime, and
    /// each background pass that may write more than its own obligation's
    /// bookkeeping.
    writes: AtomicU64,
}

impl TenantActivity {
    /// No activity yet, a use counting as recent for `cadence`.
    pub(super) fn new(cadence: Duration) -> TenantActivity {
        TenantActivity {
            cadence,
            origin: Instant::now(),
            last_used: AtomicU64::new(0),
            changes: AtomicU64::new(0),
            writes: AtomicU64::new(0),
        }
    }

    /// Note that a request reached for or let go of the runtime: what it
    /// committed may have changed both the obligations and the data.
    pub(super) fn record_use(&self) {
        let since_origin = Instant::now().saturating_duration_since(self.origin);
        let stamp = u64::try_from(since_origin.as_nanos()).unwrap_or(u64::MAX - 1).saturating_add(1);
        self.last_used.fetch_max(stamp, Ordering::AcqRel);
        self.record_change(PassReach::Data);
    }

    /// Note that the tenant may have changed as far as `reach`.
    pub(super) fn record_change(&self, reach: PassReach) {
        self.changes.fetch_add(1, Ordering::SeqCst);
        match reach {
            PassReach::Obligations => {}
            PassReach::Data => {
                self.writes.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    /// How many times the obligations may have changed.
    pub(super) fn changes(&self) -> u64 {
        self.changes.load(Ordering::SeqCst)
    }

    /// Whether a request reached for or let go of the runtime within the last
    /// cadence before `now`.
    pub(super) fn used_within_cadence(&self, now: Instant) -> bool {
        match self.last_used.load(Ordering::Acquire) {
            0 => false,
            stamp => now.saturating_duration_since(self.origin + Duration::from_nanos(stamp - 1)) < self.cadence,
        }
    }

    /// An observation for work only a write can create, taken now: work that
    /// owns it first runs after the tenant's next write.
    pub(super) fn written_observation(&self) -> AtomicU64 {
        AtomicU64::new(self.observation())
    }

    /// Whether the tenant may have been written since the work owning
    /// `observed` last ran, recording that it runs now.
    pub(super) fn written_since(&self, observed: &AtomicU64) -> bool {
        let writes = self.observation();
        observed.swap(writes, Ordering::AcqRel) != writes
    }

    /// Record that the work owning `observed` runs now, whatever was written.
    pub(super) fn observe(&self, observed: &AtomicU64) {
        observed.store(self.observation(), Ordering::Release);
    }

    /// The write count as an observation holds it: one more than the count,
    /// so an observation is never zero.
    fn observation(&self) -> u64 {
        self.writes.load(Ordering::SeqCst) + 1
    }
}

#[cfg(test)]
mod tests {
    use crate::tenant_factory::{obligation_source::PassReach, pacer_activity::TenantActivity};
    use std::time::Duration;
    use tokio::time::{Instant, advance};

    #[tokio::test(start_paused = true)]
    async fn a_use_is_recent_for_one_cadence() {
        let activity = TenantActivity::new(Duration::from_secs(30));
        assert!(!activity.used_within_cadence(Instant::now()), "no use yet");
        activity.record_use();
        advance(Duration::from_secs(29)).await;
        assert!(activity.used_within_cadence(Instant::now()));
        advance(Duration::from_secs(1)).await;
        assert!(!activity.used_within_cadence(Instant::now()));
    }

    #[test]
    fn a_change_of_the_obligations_alone_is_no_write() {
        let activity = TenantActivity::new(Duration::from_secs(30));
        let observed = activity.written_observation();
        activity.record_change(PassReach::Obligations);
        pretty_assertions::assert_eq!(activity.changes(), 1);
        assert!(!activity.written_since(&observed));
        activity.record_change(PassReach::Data);
        assert!(activity.written_since(&observed));
        assert!(!activity.written_since(&observed), "the write was observed");
    }
}
