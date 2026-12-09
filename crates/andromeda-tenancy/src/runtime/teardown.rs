//! Carrying out a runtime eviction: the conditional removal, the bounded
//! teardown slot every eviction path reserves before it removes a runtime, and
//! the wake each excess-evicted tenant is rescheduled for.

use crate::{
    database::TenantDatabase,
    pending_work::{PendingWork, PendingWorkError},
    runtime::{
        TenantRuntimeManager,
        cached_runtime::CachedRuntime,
        last_used::LastUsed,
        slot_ticket::{SlotTicket, offer_reserved, offer_ticketed},
    },
    state_factory::{TenantRuntime, TenantStateFactory},
    teardown_bound::TeardownBound,
    tenant_ref::TenantRef,
    waker::WakerPolicy,
};
use andromeda_ngsi_ld_lexicon::{tenant::TenantName, tenant_database_name::TenantDatabaseName};
use andromeda_task_runtime::keyed_slots::SlotReservation;
use andromeda_telemetry::tenancy::{EvictionReason, record_eviction};
use futures::stream::{FuturesUnordered, StreamExt};
use std::{collections::HashSet, convert::Infallible, sync::Arc, time::SystemTime};
use tokio::{
    sync::mpsc,
    time::{Instant, timeout_at},
};
use tracing::{Instrument, debug, info_span, warn};

/// When a tenant should next be woken given what its probe found: the policy's
/// due instant when it read cleanly, or a retry instant when the probe failed
/// (a failed probe is retried, never left unscheduled).
pub(super) fn next_wake_at(waker: &WakerPolicy, work: &Result<PendingWork, PendingWorkError>, now: SystemTime) -> Option<SystemTime> {
    match work {
        Ok(work) => waker.next_wake(*work, now),
        Err(_) => Some(waker.retry_wake(now)),
    }
}

/// Tear an evicted runtime down in the teardown slot `slot` holds, detached
/// from the caller.
pub(super) fn offer_teardown<R: TenantRuntime>(slot: SlotReservation<SlotTicket>, runtime: R) {
    offer_reserved(slot, runtime.shutdown(TeardownBound::GracePeriods));
}

impl<D: TenantDatabase, F: TenantStateFactory> TenantRuntimeManager<D, F> {
    /// Remove every cached tenant runtime and shut them all down at once, by
    /// `deadline`.
    ///
    /// Called after the HTTP server stops accepting traffic, so no new runtime
    /// can be resolved while the cache is drained. The teardown slots bound
    /// how many runtimes a running broker tears down beside its traffic; a
    /// stopping broker has no traffic left to protect, and tearing its
    /// runtimes down a slot at a time would make its stop time grow with the
    /// number loaded. Each runtime stops its tasks by `deadline`, and a
    /// teardown still running then is abandoned and logged with its tenant.
    /// The teardowns and wakes the eviction paths left running are waited for
    /// by the same deadline, after which the teardown and wake slots are
    /// finished. No wake is recorded for the tenants removed: each keeps the
    /// wake it holds while loaded, which falls due within `min_wake_interval`
    /// of its last renewal, so the next broker wakes it as it would wake a
    /// tenant unloaded then.
    pub async fn shutdown_all(&self, deadline: Instant) {
        let tenants = self.runtimes.iter().map(|entry| entry.key().clone()).collect::<Vec<_>>();
        let mut stopping = HashSet::with_capacity(tenants.len());
        let mut teardowns = FuturesUnordered::new();
        for tenant in tenants {
            if let Some((removed, cached)) = self.runtimes.remove(&tenant) {
                let span = info_span!("tenant_shutdown", tenant = %removed);
                let teardown = cached.runtime.shutdown(TeardownBound::Deadline(deadline)).instrument(span);
                teardowns.push(async move {
                    teardown.await;
                    removed
                });
                stopping.insert(tenant);
            }
        }
        self.record_cache_size();
        let loaded = async {
            let settled = timeout_at(deadline, async {
                while let Some(stopped) = teardowns.next().await {
                    stopping.remove(&stopped);
                }
            })
            .await;
            if settled.is_err() {
                for tenant in &stopping {
                    warn!(event = "tenant_shutdown_cut_off", tenant = %tenant, "a tenant was still shutting down when the broker's stop deadline passed");
                }
            }
        };
        tokio::join!(loaded, self.finish_evictions_by(deadline));
    }

    /// Remove and release each named runtime that is still idle and unleased
    /// since it was chosen for eviction, returning how many were released.
    ///
    /// Each candidate carries the `last_used` instant it was picked at. Removal
    /// is conditional on that instant still matching and on the runtime still
    /// being unleased, so a runtime a request touched or leased between the
    /// sweep's snapshot and this removal is spared, so a request holding its
    /// `Arc` is never handed a torn-down runtime. `reason` is what the eviction
    /// counter records for each release.
    ///
    /// Each removal first reserves a teardown slot, so the removed runtimes are
    /// torn down concurrently up to the eviction bound and never pile up alive
    /// behind it. This call awaits them all: the janitor sweeps, the orphan
    /// eviction and a suspend have no request waiting on them (a suspend in
    /// fact promises its pool is closed once it answers), so they settle the
    /// teardown here. An excess eviction of a named tenant instead detaches its
    /// teardown and the wake probe that follows it. Once the teardown slots
    /// are finished the broker is stopping, and the candidates left stay
    /// cached.
    pub(super) async fn evict_all(&self, candidates: Vec<(TenantRef, LastUsed)>, reason: EvictionReason) -> usize {
        // Each awaited teardown holds a sender until it ends and none sends, so
        // the channel reads closed once every one of them has ended.
        let (held, mut ended) = mpsc::channel::<Infallible>(1);
        let mut evicted = 0;
        for (tenant, chosen_at) in candidates {
            let Ok(slot) = self.teardown_slots.reserve().await else {
                break;
            };
            let Some(cached) = self.remove_unleased(&tenant, chosen_at) else {
                continue;
            };
            record_eviction(reason);
            evicted += 1;
            // An excess eviction leaves a still-registered tenant dormant, so it
            // is shut down and its due work scheduled detached: the probe reads
            // the database only after shutdown has committed any in-flight
            // delivery. An orphan, a suspended tenant (or the unnamed default)
            // is never woken, so its teardown is awaited here with no wake
            // scheduled.
            if matches!(reason, EvictionReason::Excess)
                && let TenantRef::Named(name) = &tenant
            {
                self.offer_shutdown_then_schedule(slot, cached, name);
            } else {
                let held = held.clone();
                let runtime = cached.runtime;
                offer_reserved(slot, async move {
                    runtime.shutdown(TeardownBound::GracePeriods).await;
                    drop(held);
                });
            }
        }
        drop(held);
        let None = ended.recv().await;
        if evicted > 0 {
            self.record_cache_size();
        }
        evicted
    }

    /// Release one excess runtime in a teardown slot the caller reserved,
    /// returning whether it was released.
    ///
    /// The removal is conditional exactly as in [`evict_all`](Self::evict_all);
    /// the teardown, and for a named tenant the wake probe after it, is
    /// detached so the caller waits on neither. A runtime spared from removal
    /// frees the slot.
    pub(super) fn evict_holding(&self, slot: SlotReservation<SlotTicket>, tenant: &TenantRef, chosen_at: LastUsed) -> bool {
        let Some(cached) = self.remove_unleased(tenant, chosen_at) else {
            return false;
        };
        record_eviction(EvictionReason::Excess);
        match tenant {
            TenantRef::Named(name) => self.offer_shutdown_then_schedule(slot, cached, name),
            TenantRef::UnnamedDefault => offer_teardown(slot, cached.runtime),
        }
        self.record_cache_size();
        true
    }

    /// Trim the cache back to `runtime_max_cached` after a cold insert, detaching
    /// each victim's teardown so the resolving request does not wait on it.
    ///
    /// Concurrent cold builds can each find room before any of them inserts, so
    /// the cache may briefly exceed its cap by up to `max_concurrent_builds`;
    /// this brings it back. `protect` is the tenant this cold build just
    /// inserted: it is filtered out of the candidates, and it is leased by the
    /// resolving request in any case, so a request is never handed a runtime
    /// whose pool this trim closed. A victim is released only while a teardown
    /// slot is free: when every slot is busy the trim stops rather than queue
    /// runtimes alive behind the teardowns, and the next cold build's room-making
    /// or the janitor's trim picks the overshoot up.
    pub(super) fn detach_trim_excess_runtimes(&self, protect: &TenantRef) {
        let excess: Vec<(TenantRef, LastUsed)> = self.excess_runtimes().into_iter().filter(|(tenant, _)| tenant != protect).collect();
        for (tenant, chosen_at) in excess {
            let Ok(slot) = self.teardown_slots.try_reserve() else {
                break;
            };
            self.evict_holding(slot, &tenant, chosen_at);
        }
        self.record_cache_size();
    }

    /// Remove a cached runtime if it is still unleased and untouched since it
    /// was chosen at `chosen_at`, telling a waker sleeping for room that a
    /// place freed.
    pub(super) fn remove_unleased(&self, tenant: &TenantRef, chosen_at: LastUsed) -> Option<CachedRuntime<F::State, F::Runtime>> {
        let removed = self
            .runtimes
            .remove_if(tenant, |_, cached| cached.last_used() == chosen_at && !cached.is_leased())
            .map(|(_, cached)| cached);
        if removed.is_some() {
            self.alarm.room_opened();
        }
        removed
    }

    /// Shut a runtime down in the teardown slot `slot` holds, then learn when
    /// its due work should wake it and record that in a wake slot, detached
    /// from the caller.
    ///
    /// The runtime answers from memory when nothing changed since it last read
    /// its obligations, and otherwise its database is probed. The shutdown
    /// precedes both deliberately. A delivery the runtime was mid-flight commits
    /// and releases its pool during shutdown, so an answer taken first could
    /// miss the obligation it landed and record a null wake, stranding the
    /// evicted tenant until the slow reconciliation sweep found it. Asking after
    /// shutdown reads the settled state instead: the delivery's commit voids
    /// the runtime's last read. The teardown slot is released as soon as the
    /// runtime is gone, so a slow probe never holds back the next eviction; the
    /// wake waits for a wake slot instead, so a thrashing cache cannot flood
    /// the pooler with probes. A tenant whose probe then finds nothing due
    /// records a null wake and is not claimed, so an obligation-free workload
    /// adds no wake load.
    fn offer_shutdown_then_schedule(&self, slot: SlotReservation<SlotTicket>, cached: CachedRuntime<F::State, F::Runtime>, tenant: &TenantName) {
        let tenant = tenant.clone(); // clone: the detached task outlives this call
        let database: TenantDatabaseName = cached.database().clone(); // clone: the detached task outlives the cache entry
        let existence = cached.existence();
        let runtime = cached.runtime;
        let owed = runtime.due_work();
        let probe = Arc::clone(&self.probe);
        let schedule = Arc::clone(&self.schedule);
        let wake_slots = self.wake_slots.clone();
        let waker = self.waker;
        let alarm = Arc::clone(&self.alarm);
        offer_reserved(slot, async move {
            runtime.shutdown(TeardownBound::GracePeriods).await;
            let now = SystemTime::now();
            offer_ticketed(&wake_slots, async move {
                let work = if let Some(work) = owed.settled_work() {
                    Ok(work)
                } else {
                    probe.earliest_pending_work(&database, existence).await
                };
                let wake_at = next_wake_at(&waker, &work, now);
                match schedule.record(&tenant, now, wake_at).await {
                    Ok(()) => {
                        if let Some(wake_at) = wake_at {
                            alarm.recorded(wake_at);
                        }
                    }
                    Err(error) => debug!(%error, %tenant, "recording an excess-evicted tenant's wake failed"),
                }
            });
        });
    }

    /// Await every detached teardown and wake the manager still holds.
    ///
    /// Used by tests that need the request-path teardown to have settled
    /// before they inspect the shutdown count.
    #[cfg(test)]
    pub(super) async fn await_evictions(&self) {
        self.teardown_slots.settled().await;
        self.wake_slots.settled().await;
    }

    /// Await every detached teardown and wake the manager still holds, then
    /// finish the teardown and wake slots, abandoning whatever still runs at
    /// `deadline`.
    ///
    /// The teardown slots settle first: each excess teardown offers its
    /// tenant's wake as it ends, so once they have settled every wake to wait
    /// for has been offered.
    async fn finish_evictions_by(&self, deadline: Instant) {
        let settled = timeout_at(deadline, async {
            self.teardown_slots.settled().await;
            self.wake_slots.settled().await;
        })
        .await;
        let remaining = self.teardown_slots.finish().await.saturating_add(self.wake_slots.finish().await);
        if settled.is_err() {
            warn!(
                event = "eviction_teardown_cut_off",
                remaining, "unloaded tenants were still shutting down when the broker's stop deadline passed"
            );
        }
    }
}
