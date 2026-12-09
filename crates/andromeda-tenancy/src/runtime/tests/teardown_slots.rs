//! An eviction tears every runtime it removes down in a teardown slot, and
//! removes no further runtime from the cache while every slot is held.

use crate::{
    creation_policy::TenantCreationPolicy,
    due_work::{DueWork, DueWorkSource},
    error::TenancyError,
    runtime::{
        TenantRuntimeManager,
        tests::{FakeDueWork, FakeProbe, FakeRegistry, FakeSchedule, Unobserved, bounded_config, loading_slots, named},
    },
    state_factory::{RuntimeActivity, TenantRuntime, TenantStateFactory},
    teardown_bound::TeardownBound,
    tenant_ref::TenantRef,
};
use andromeda_ngsi_ld_lexicon::tenant_database_name::TenantDatabaseName;
use async_trait::async_trait;
use pretty_assertions::assert_eq;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime},
};
use tokio::{
    sync::Semaphore,
    time::{sleep, timeout},
};

/// The runtimes the eviction removes.
const TENANTS: usize = 10;

/// The teardowns that may run at once.
const SLOTS: usize = 2;

/// What every teardown of one test observed, and the gate each waits at.
struct Teardowns {
    /// Teardowns running now.
    active: AtomicUsize,
    /// The most teardowns that ran at once.
    peak: AtomicUsize,
    /// Teardowns that ended.
    ended: AtomicUsize,
    /// Each permit the test adds lets one waiting teardown end.
    release: Semaphore,
}

/// A runtime whose teardown runs until the test releases it.
struct HeldTeardown {
    /// Shared with every runtime of the test.
    teardowns: Arc<Teardowns>,
}

#[async_trait]
impl TenantRuntime for HeldTeardown {
    async fn shutdown(self, _bound: TeardownBound) {
        let running = self.teardowns.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.teardowns.peak.fetch_max(running, Ordering::SeqCst);
        self.teardowns.release.acquire().await.expect("the test never closes the gate").forget();
        self.teardowns.active.fetch_sub(1, Ordering::SeqCst);
        self.teardowns.ended.fetch_add(1, Ordering::SeqCst);
    }

    fn activity(&self) -> Arc<dyn RuntimeActivity> {
        Arc::new(Unobserved)
    }

    fn next_periodic_due(&self) -> Option<SystemTime> {
        None
    }

    fn undelivered_changes(&self) -> usize {
        0
    }

    fn due_work(&self) -> Arc<dyn DueWorkSource> {
        Arc::new(FakeDueWork::answering(DueWork::Outstanding))
    }
}

/// Builds [`HeldTeardown`] runtimes.
struct HeldTeardownFactory {
    /// Shared with every runtime it builds.
    teardowns: Arc<Teardowns>,
}

#[async_trait]
impl TenantStateFactory for HeldTeardownFactory {
    type State = String;
    type Runtime = HeldTeardown;

    async fn build(&self, _tenant: &TenantRef, database: &TenantDatabaseName) -> Result<(Arc<String>, HeldTeardown), TenancyError> {
        Ok((
            Arc::new(database.as_str().to_owned()),
            HeldTeardown {
                teardowns: Arc::clone(&self.teardowns),
            },
        ))
    }
}

/// Wait until `holds` is true, failing the test when it does not within a
/// few seconds.
async fn until(holds: impl Fn() -> bool + Send + Sync) {
    timeout(Duration::from_secs(5), async {
        while !holds() {
            sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the condition holds in time");
}

#[tokio::test(start_paused = true)]
async fn an_eviction_removes_a_third_runtime_only_once_one_of_two_teardowns_ends() {
    let names: Vec<String> = (0..TENANTS).map(|index| format!("t{index}")).collect();
    let registry = Arc::new(FakeRegistry::new(&names.iter().map(String::as_str).collect::<Vec<_>>()));
    let teardowns = Arc::new(Teardowns {
        active: AtomicUsize::new(0),
        peak: AtomicUsize::new(0),
        ended: AtomicUsize::new(0),
        release: Semaphore::new(0),
    });
    let manager = TenantRuntimeManager::new(
        bounded_config(TENANTS, 8, SLOTS),
        Arc::clone(&registry),
        Arc::new(HeldTeardownFactory {
            teardowns: Arc::clone(&teardowns),
        }),
        Arc::new(FakeProbe::none()),
        Arc::new(FakeSchedule::inert()),
        loading_slots(),
    );
    for name in &names {
        drop(
            manager
                .resolve_state(&TenantRef::Named(named(name)), TenantCreationPolicy::MustExist)
                .await
                .expect("resolves"),
        );
    }
    for name in &names {
        registry.forget(name);
    }

    let eviction = tokio::spawn({
        let manager = Arc::clone(&manager);
        async move { manager.evict_orphan_runtimes().await }
    });
    until(|| teardowns.active.load(Ordering::SeqCst) == SLOTS).await;
    // The clock is paused, so this sleep ends only once the eviction is parked
    // on a teardown slot.
    sleep(Duration::from_millis(50)).await;
    assert_eq!(teardowns.active.load(Ordering::SeqCst), SLOTS);
    assert_eq!(
        manager.runtimes.len(),
        TENANTS - SLOTS,
        "the third runtime stays cached while both slots are held"
    );

    teardowns.release.add_permits(1);
    until(|| manager.runtimes.len() == TENANTS - SLOTS - 1).await;
    until(|| teardowns.active.load(Ordering::SeqCst) == SLOTS).await;
    sleep(Duration::from_millis(50)).await;
    assert_eq!(manager.runtimes.len(), TENANTS - SLOTS - 1, "one ended teardown makes room for one removal");

    teardowns.release.add_permits(TENANTS - 1);
    let evicted = timeout(Duration::from_secs(5), eviction)
        .await
        .expect("the eviction ends once every teardown has")
        .expect("the eviction task completes");
    assert_eq!(evicted, TENANTS);
    assert_eq!(teardowns.ended.load(Ordering::SeqCst), TENANTS, "the eviction awaited every teardown");
    assert_eq!(teardowns.peak.load(Ordering::SeqCst), SLOTS);
    assert_eq!(manager.runtimes.len(), 0);
}
