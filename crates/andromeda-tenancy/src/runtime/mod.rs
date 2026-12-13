//! Holding a bounded set of tenant runtimes open, and letting go of the rest.

pub mod lease;

mod admission;
mod admission_mode;
mod admitted_database;
mod cached_runtime;
mod catch_up_rest;
mod eviction;
mod eviction_rank;
mod flight;
mod last_used;
mod overdue_report;
mod pass_cutoffs;
mod process_epoch;
mod provisional_sweep;
mod registered_resolution;
mod resident_view;
mod shed_report;
pub mod slot_ticket;
mod teardown;
#[cfg(test)]
mod tests;
mod wake;
mod wake_hold;
pub mod wake_pass;
mod wake_room;
mod woken_place;
mod woken_release;
mod woken_residency;

use crate::{
    administration::TenantAdministration,
    database::TenantDatabase,
    error::TenancyError,
    lifecycle::TenantLifecycle,
    pending_work::PendingWorkProbe,
    provisional::Establishment,
    registered_tenant::RegisteredTenant,
    residency::TenantResidency,
    runtime::{
        cached_runtime::CachedRuntime,
        catch_up_rest::CatchUpRest,
        flight::Flights,
        lease::{LeaseOrigin, RuntimeLease},
        overdue_report::OverdueReport,
        pass_cutoffs::PassCutoffs,
        shed_report::report_shed,
        slot_ticket::SlotTicket,
        wake_hold::HoldRenewal,
        woken_place::WokenPlaces,
    },
    state_factory::{TenantRuntime, TenantStateFactory},
    status::TenantStatus,
    tenant_listing::TenantListing,
    tenant_page_start::TenantPageStart,
    tenant_record::TenantRecord,
    tenant_ref::TenantRef,
    tenant_view::TenantView,
    wake_alarm::WakeAlarm,
    wake_backlog::WakeBacklog,
    wake_schedule::TenantWakeSchedule,
    waker::WakerPolicy,
};
use andromeda_configuration::schema::tenancy::TenancyConfig;
use andromeda_ngsi_ld_lexicon::{tenant::TenantName, tenant_database_name::TenantDatabaseName};
use andromeda_task_runtime::keyed_slots::KeyedSlots;
use andromeda_telemetry::tenancy::set_runtimes_cached;
use async_trait::async_trait;
use dashmap::DashMap;
use std::sync::{Arc, Weak};
use tokio::sync::{Mutex, Notify, Semaphore};
use tokio_util::sync::CancellationToken;

/// Manages per-tenant runtimes: builds them on demand, hands them out, and
/// evicts the ones nobody is using.
///
/// Generic over both halves of "where does this tenant live" and "what does it
/// need" so that neither the store nor the composition root has to be named
/// here. The unnamed default tenant is never evicted, by any of the eviction
/// paths in [`eviction`].
pub struct TenantRuntimeManager<D: TenantDatabase, F: TenantStateFactory> {
    /// This manager, for the cold builds that run detached from the request
    /// that launched them.
    this: Weak<TenantRuntimeManager<D, F>>,
    /// Limits and intervals.
    config: TenancyConfig,
    /// Where each tenant's data lives.
    database: Arc<D>,
    /// How a tenant's runtime is built.
    factory: Arc<F>,
    /// The runtimes currently held open.
    runtimes: DashMap<TenantRef, CachedRuntime<F::State, F::Runtime>>,
    /// Per-tenant build locks that single-flight a cold start.
    ///
    /// Without this, N concurrent first requests for one tenant would each
    /// build a whole runtime and N-1 would be thrown away after opening their
    /// connection pools. Concurrent requests share one lock; the first builds,
    /// the rest re-check `runtimes` under the lock and reuse what it inserted.
    build_locks: DashMap<TenantRef, Arc<Mutex<()>>>,
    /// Bounds how many tenant runtimes are cold-built, and new tenants
    /// provisioned, at once.
    ///
    /// A permit is acquired only past the second cache check, so it is taken
    /// for a genuine cold build and never for a cache hit. The request
    /// launching a build or a provisioning takes it and hands it to the work,
    /// which holds it until it ends, before the cache trim. A burst of first
    /// requests for distinct tenants therefore cannot open more than this many
    /// connection pools and migrator connections at once.
    build_permits: Arc<Semaphore>,
    /// The provisioning under way for each new tenant, each run to its end in
    /// a supervised slot whatever becomes of the request that asked for it.
    provisioning: Flights<TenantName, TenantDatabaseName>,
    /// The cold build under way for each tenant, run the same way. Its outcome
    /// is a lease that keeps the built runtime resident until every request
    /// waiting for it has taken its own.
    builds: Flights<TenantRef, RuntimeLease>,
    /// The slots evicted runtimes are torn down in, which bound how many are
    /// alive at once.
    ///
    /// Every eviction path reserves a slot before it removes a runtime from the
    /// cache and tears the runtime down in it, so an evicted runtime is always
    /// inside one of these slots: the runtimes alive at once (cached plus being
    /// torn down) stay bounded however slowly their pools close, instead of
    /// piling up behind a teardown queue. A request that evicts waits at most
    /// for a free slot, never for the teardown it offers. Finished by
    /// [`shutdown_all`](Self::shutdown_all) after the server stops.
    teardown_slots: KeyedSlots<SlotTicket>,
    /// The slots an excess-evicted tenant's next wake is probed for and
    /// recorded in, so a thrashing cache cannot flood the pooler with probes.
    ///
    /// Separate from [`teardown_slots`](Self::teardown_slots) because the wake
    /// is scheduled after the runtime has been released: holding a teardown
    /// slot across the probe would slow teardown, and with it every cold build
    /// waiting for room, to the pace of the probe. Finished by
    /// [`shutdown_all`](Self::shutdown_all) after the teardown slots.
    wake_slots: KeyedSlots<SlotTicket>,
    /// Woken when the last lease on a retired runtime drops, so the janitor
    /// releases a suspended tenant's runtime as soon as nothing holds it.
    release_signal: Arc<Notify>,
    /// Reads a dormant tenant's database for the earliest instant it has work
    /// due, so the janitor retains a tenant with imminent work and the waker
    /// loads only a tenant that has some.
    probe: Arc<dyn PendingWorkProbe>,
    /// The persistent, replica-shared record of when each tenant is next woken.
    schedule: Arc<dyn TenantWakeSchedule>,
    /// The timing policy the janitor and the waker follow.
    waker: WakerPolicy,
    /// Rung when this process records a wake due before the waker's sleep
    /// ends.
    alarm: Arc<WakeAlarm>,
    /// The places woken builds in flight hold beside the cached runtimes, and
    /// the turn concurrent wakes take them in.
    woken_places: WokenPlaces,
    /// The wakes this process deferred and has not since served.
    backlog: WakeBacklog,
    /// The cutoff of the last wake pass, which tells a wake a pass passed over
    /// from one that fell due during it.
    pass_cutoffs: PassCutoffs,
    /// The gauges and the warning the overdue wakes of each pass are reported
    /// by.
    overdue_report: OverdueReport,
    /// When the wake pass next reads the tenants behind the server's extension
    /// versions.
    catch_up_rest: CatchUpRest,
    /// When the wake pass last renewed the wakes the loaded tenants hold.
    hold_renewal: HoldRenewal,
}

impl<D: TenantDatabase, F: TenantStateFactory> TenantRuntimeManager<D, F> {
    /// A manager over the given registry, factory, pending-work probe and wake
    /// schedule, provisioning new tenants and building runtimes in
    /// `loading_slots`.
    ///
    /// The slots belong to whoever supervises them. Finishing them at shutdown
    /// cuts off every provisioning and build still under way, which the next
    /// request for the tenant resumes.
    pub fn new(
        config: TenancyConfig,
        database: Arc<D>,
        factory: Arc<F>,
        probe: Arc<dyn PendingWorkProbe>,
        schedule: Arc<dyn TenantWakeSchedule>,
        loading_slots: KeyedSlots<SlotTicket>,
    ) -> Arc<TenantRuntimeManager<D, F>> {
        let build_permits = Arc::new(Semaphore::new(config.build.max_concurrent.get()));
        let teardown_slots = KeyedSlots::new(config.residency.max_concurrent_evictions, CancellationToken::new());
        let wake_slots = KeyedSlots::new(config.residency.max_concurrent_evictions, CancellationToken::new());
        let waker = WakerPolicy::new(
            config.residency.min_wake_interval.duration(),
            config.residency.woken_lifetime.duration(),
            config.residency.idle_eviction_after.duration(),
            config.residency.max_wakes_per_pass.get(),
        );
        Arc::new_cyclic(|this| TenantRuntimeManager {
            this: Weak::clone(this),
            config,
            database,
            factory,
            runtimes: DashMap::new(),
            build_locks: DashMap::new(),
            build_permits,
            provisioning: Flights::new(loading_slots.clone()),
            builds: Flights::new(loading_slots),
            teardown_slots,
            wake_slots,
            release_signal: Arc::new(Notify::new()),
            probe,
            schedule,
            waker,
            alarm: Arc::new(WakeAlarm::new()),
            woken_places: WokenPlaces::default(),
            backlog: WakeBacklog::default(),
            pass_cutoffs: PassCutoffs::default(),
            overdue_report: OverdueReport::default(),
            catch_up_rest: CatchUpRest::default(),
            hold_renewal: HoldRenewal::default(),
        })
    }

    /// The alarm the waker waits on beside its sleep.
    #[must_use]
    pub fn wake_alarm(&self) -> &WakeAlarm {
        &self.alarm
    }

    /// A fresh eviction origin for `runtime` about to enter the cache, wired to
    /// this manager's release signal and to the runtime's activity.
    fn new_origin(&self, runtime: &F::Runtime) -> Arc<LeaseOrigin> {
        LeaseOrigin::new(Arc::clone(&self.release_signal), Arc::clone(&self.alarm), runtime.activity())
    }

    /// Publish the current number of cached runtimes to the tenancy gauge.
    ///
    /// Called after every insert and eviction so `andromeda_tenant_runtimes_cached`
    /// tracks the live count without a per-tenant label.
    fn record_cache_size(&self) {
        set_runtimes_cached(self.runtimes.len());
    }

    /// Whether a runtime for `tenant` is currently held open in the cache.
    ///
    /// The residency half of a tenant's computed `TenantState`: a cheap
    /// in-memory read that never touches a tenant database.
    fn residency(&self, tenant: &TenantRef) -> TenantResidency {
        if self.runtimes.contains_key(tenant) {
            TenantResidency::Resident
        } else {
            TenantResidency::NotResident
        }
    }

    /// Release a suspended tenant's runtime, or retire it when a request still
    /// holds it.
    ///
    /// The runtime is retired before the eviction is attempted, so a lease that
    /// drops between the two still wakes the janitor to release it; admission
    /// refuses a retired runtime in the meantime.
    async fn release_suspended(&self, tenant: &TenantRef) {
        if let Some(cached) = self.runtimes.get(tenant) {
            cached.origin.retire();
        }
        self.evict_named(tenant).await;
    }

    /// Settle a provisional tenant against its database, recording on its
    /// cached runtime, if one is open, that a tenant found to exist does.
    async fn establish_tenant(&self, name: &TenantName) -> Result<Establishment, TenancyError> {
        let establishment = self.database.establish(name).await?;
        let tenant = TenantRef::Named(name.clone());
        if establishment == Establishment::Established
            && let Some(cached) = self.runtimes.get(&tenant)
        {
            cached.establish();
        }
        Ok(establishment)
    }

    /// The registry row of an established tenant, settling a provisional one
    /// first, or `None` when no tenant of that name exists.
    async fn established_record(&self, name: &TenantName) -> Result<Option<TenantRecord>, TenancyError> {
        match self.database.registered_tenant(name).await? {
            Some(RegisteredTenant::Established(record)) => Ok(Some(record)),
            None => Ok(None),
            Some(RegisteredTenant::Provisional { .. }) => match self.establish_tenant(name).await? {
                Establishment::Empty => Ok(None),
                Establishment::Established => match self.database.registered_tenant(name).await? {
                    Some(RegisteredTenant::Established(record)) => Ok(Some(record)),
                    Some(RegisteredTenant::Provisional { .. }) | None => Ok(None),
                },
            },
        }
    }

    /// Return a resumed tenant's runtime to service if a suspend retired it while
    /// a request held it and it is still cached.
    fn reinstate(&self, tenant: &TenantRef) {
        if let Some(cached) = self.runtimes.get(tenant) {
            cached.origin.reinstate();
        }
    }
}

#[async_trait]
impl<D: TenantDatabase + TenantLifecycle, F: TenantStateFactory> TenantAdministration for TenantRuntimeManager<D, F> {
    async fn tenant(&self, name: &TenantName) -> Result<Option<TenantView>, TenancyError> {
        report_shed(self.tenant_view(name)).await
    }

    async fn list_tenants(&self, start: &TenantPageStart, limit: u32) -> Result<TenantListing, TenancyError> {
        report_shed(self.tenant_listing(start, limit)).await
    }

    async fn set_admin_status(&self, name: &TenantName, status: TenantStatus) -> Result<Option<TenantView>, TenancyError> {
        report_shed(self.apply_admin_status(name, status)).await
    }
}

impl<D: TenantDatabase + TenantLifecycle, F: TenantStateFactory> TenantRuntimeManager<D, F> {
    /// One tenant's view, or `None` when no such tenant is registered.
    async fn tenant_view(&self, name: &TenantName) -> Result<Option<TenantView>, TenancyError> {
        let Some(record) = self.established_record(name).await? else {
            return Ok(None);
        };
        let residency = self.residency(&TenantRef::Named(name.clone()));
        Ok(Some(TenantView::new(record, residency)))
    }

    /// The page of the tenant collection `start` and `limit` select.
    async fn tenant_listing(&self, start: &TenantPageStart, limit: u32) -> Result<TenantListing, TenancyError> {
        // Every provisional tenant is settled before the page is read, so a
        // tenant whose creating operation has answered is listed and counted,
        // and one whose creating operation was refused is not.
        for name in self.database.provisional_tenants().await? {
            self.establish_tenant(&name).await?;
        }
        let (records, total) = self.database.list_tenant_records(start, limit).await?;
        let views = records
            .into_iter()
            .map(|record| {
                let residency = self.residency(&TenantRef::Named(record.tenant_name.clone()));
                TenantView::new(record, residency)
            })
            .collect();
        Ok(TenantListing::new(views, total))
    }

    /// Apply an administrative state to a tenant and return its resulting view.
    async fn apply_admin_status(&self, name: &TenantName, status: TenantStatus) -> Result<Option<TenantView>, TenancyError> {
        // A status change on a tenant that does not exist is a 404 for the
        // caller, so nothing is written for an unregistered name or for a
        // provisional tenant that holds no information.
        if self.established_record(name).await?.is_none() {
            return Ok(None);
        }
        self.database.set_status(name, status).await?;
        let tenant = TenantRef::Named(name.clone());
        // Suspending releases the runtime at once so its pool closes
        // deterministically; a runtime a request still holds is retired and
        // released as soon as that hold drops, and admission refuses the tenant
        // in the meantime.
        match status {
            TenantStatus::Suspended => self.release_suspended(&tenant).await,
            TenantStatus::Active => self.reinstate(&tenant),
        }
        self.tenant_view(name).await
    }
}
