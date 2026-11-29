//! The wake each tenant this broker keeps loaded holds on its schedule row.
//!
//! A loaded tenant records its next wake only when it is unloaded, after its
//! due work is read. A broker that stops or dies unloads none of the tenants it
//! holds, so while a tenant is loaded its row holds a wake one
//! `min_wake_interval` out instead of none: the hold is written as the tenant
//! enters the cache and whenever a wake or the reconciliation sweep finds it
//! loaded, and the wake pass renews the holds of every loaded tenant in one
//! statement before it claims, so no pass claims a hold while its broker runs. A
//! broker that stops leaves each hold to lapse within `min_wake_interval` of
//! its last renewal, and the next broker wakes the tenant then, as an unload at
//! that renewal would have.
//!
//! The hold is timed before the loaded tenants are read. A renewal racing an
//! unload may overwrite the wake the unload recorded, but only with one due no
//! later than `min_wake_interval` after that unload, which is when the unload
//! would have woken a tenant with work due at once.

use crate::{database::TenantDatabase, runtime::TenantRuntimeManager, state_factory::TenantStateFactory, tenant_ref::TenantRef, waker::WakerPolicy};
use andromeda_ngsi_ld_lexicon::tenant::TenantName;
use std::{
    slice,
    sync::{Mutex, MutexGuard, PoisonError},
    time::SystemTime,
};
use tracing::warn;

/// When the wake pass last renewed the holds of the loaded tenants.
#[derive(Debug, Default)]
pub(super) struct HoldRenewal {
    /// The instant of the last renewal, `None` before the first.
    renewed_at: Mutex<Option<SystemTime>>,
}

impl HoldRenewal {
    /// Whether a pass at `now` renews the holds, under `waker`'s timing.
    fn is_due(&self, now: SystemTime, waker: &WakerPolicy) -> bool {
        self.lock().is_none_or(|renewed_at| now >= waker.hold_renewal(renewed_at))
    }

    /// Record a renewal at `at`.
    fn renewed(&self, at: SystemTime) {
        *self.lock() = Some(at);
    }

    /// The renewal instant, whatever a panicking holder left: every write
    /// leaves a whole value.
    fn lock(&self) -> MutexGuard<'_, Option<SystemTime>> {
        self.renewed_at.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<D: TenantDatabase, F: TenantStateFactory> TenantRuntimeManager<D, F> {
    /// Hold the wake of `tenant`, which this broker keeps loaded.
    ///
    /// A write failure is logged: the wake the row held before then wakes the
    /// tenant, which is found loaded and held again.
    pub(super) async fn hold_wake(&self, tenant: &TenantName) {
        let now = SystemTime::now();
        if let Err(error) = self.schedule.hold(slice::from_ref(tenant), now, self.waker.held_wake(now)).await {
            warn!(tenant = tenant.as_str(), error = %error, "failed to hold the wake of a loaded tenant");
        }
    }

    /// Renew the hold of every named tenant this broker keeps loaded, at a
    /// pass at `now` half a `min_wake_interval` or more after the last
    /// renewal.
    ///
    /// The renewal is counted even when its write fails, so passes running
    /// back to back do not retry it each time: a hold that lapses is claimed,
    /// found loaded and held again.
    pub(super) async fn renew_holds(&self, now: SystemTime) {
        if !self.hold_renewal.is_due(now, &self.waker) {
            return;
        }
        let held_at = SystemTime::now();
        let loaded: Vec<TenantName> = self
            .runtimes
            .iter()
            .filter_map(|entry| match entry.key() {
                // clone: the names outlive the iteration's shard guards
                TenantRef::Named(name) => Some(name.clone()),
                TenantRef::UnnamedDefault => None,
            })
            .collect();
        self.hold_renewal.renewed(held_at);
        if loaded.is_empty() {
            return;
        }
        if let Err(error) = self.schedule.hold(&loaded, held_at, self.waker.held_wake(held_at)).await {
            warn!(tenants = loaded.len(), error = %error, "failed to renew the wakes the loaded tenants hold");
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{runtime::wake_hold::HoldRenewal, waker::WakerPolicy};
    use std::time::{Duration, SystemTime};

    fn policy() -> WakerPolicy {
        WakerPolicy::new(Duration::from_secs(30), Duration::from_mins(1), Duration::from_mins(15), 4)
    }

    #[test]
    fn the_first_pass_renews_the_holds() {
        assert!(HoldRenewal::default().is_due(SystemTime::now(), &policy()));
    }

    #[test]
    fn holds_are_renewed_again_half_a_min_wake_interval_after_their_last_renewal() {
        let renewal = HoldRenewal::default();
        let renewed_at = SystemTime::UNIX_EPOCH + Duration::from_secs(10_000);

        renewal.renewed(renewed_at);

        assert!(!renewal.is_due(renewed_at + Duration::from_millis(14_999), &policy()));
        assert!(renewal.is_due(renewed_at + Duration::from_secs(15), &policy()));
    }
}
