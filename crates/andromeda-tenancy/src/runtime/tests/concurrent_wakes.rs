//! A wake pass wakes every tenant it claimed at once, each taking its place in
//! the cache before it builds, so the wakes of one pass build side by side
//! without caching more runtimes than the cache has places for.
//!
//! Every scenario runs at the default `max_wakes_per_pass` of 4.

use crate::{
    creation_policy::TenantCreationPolicy,
    error::TenancyError,
    pending_work::{PendingWork, PendingWorkError, PendingWorkProbe},
    runtime::{
        TenantRuntimeManager,
        tests::{FakeProbe, FakeRegistry, FakeRuntime, FakeSchedule, bounded_config, config, loading_slots, named, until_unleased, wake_pass::FakeCatchUp},
        wake_pass::{NextWakePass, WakePassReport},
    },
    state_factory::TenantStateFactory,
    tenant_existence::TenantExistence,
    tenant_ref::TenantRef,
    wake_backlog::OverdueWakes,
};
use andromeda_configuration::schema::tenancy::TenancyConfig;
use andromeda_ngsi_ld_lexicon::tenant_database_name::TenantDatabaseName;
use async_trait::async_trait;
use pretty_assertions::assert_eq;
use std::{
    num::NonZeroUsize,
    slice,
    sync::{
        Arc,
        Mutex as StdMutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime},
};
use tokio::{
    task::JoinHandle,
    time::{sleep, timeout},
};
use tokio_util::sync::CancellationToken;

/// The manager the scenarios run.
type Manager = TenantRuntimeManager<FakeRegistry, GatedWakeFactory>;

/// How long a claim is leased in these scenarios.
const LEASE: Duration = Duration::from_mins(1);

/// A factory whose builds wait at a gate the scenario shuts and opens.
struct GatedWakeFactory {
    /// How many builds were entered.
    built: AtomicUsize,
    /// Shared shutdown counter handed to every runtime it builds.
    shutdowns: Arc<AtomicUsize>,
    /// The gate builds wait at, cancelled while it is open.
    gate: StdMutex<CancellationToken>,
}

impl GatedWakeFactory {
    /// A factory whose gate is open.
    fn open() -> GatedWakeFactory {
        let gate = CancellationToken::new();
        gate.cancel();
        GatedWakeFactory {
            built: AtomicUsize::new(0),
            shutdowns: Arc::new(AtomicUsize::new(0)),
            gate: StdMutex::new(gate),
        }
    }

    /// Shut the gate: a build entered from now on waits until it opens.
    fn shut(&self) {
        *self.gate.lock().expect("the gate is never poisoned") = CancellationToken::new();
    }

    /// Open the gate, letting every waiting build through.
    fn open_gate(&self) {
        self.gate.lock().expect("the gate is never poisoned").cancel();
    }

    /// How many builds were entered.
    fn built(&self) -> usize {
        self.built.load(Ordering::SeqCst)
    }

    /// How many runtimes it built were shut down.
    fn shutdowns(&self) -> usize {
        self.shutdowns.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl TenantStateFactory for GatedWakeFactory {
    type State = String;
    type Runtime = FakeRuntime;

    async fn build(&self, _tenant: &TenantRef, database: &TenantDatabaseName) -> Result<(Arc<String>, FakeRuntime), TenancyError> {
        self.built.fetch_add(1, Ordering::SeqCst);
        let gate = self.gate.lock().expect("the gate is never poisoned").clone();
        gate.cancelled().await;
        Ok((Arc::new(database.as_str().to_owned()), FakeRuntime::unscheduled(&self.shutdowns)))
    }
}

/// A probe finding every tenant's work due since one instant, which answers
/// only once its gate opens.
struct GatedProbe {
    /// The instant every tenant's work fell due.
    due: SystemTime,
    /// How many probes were entered.
    asked: AtomicUsize,
    /// Cancelled once the probes may answer.
    gate: CancellationToken,
}

impl GatedProbe {
    /// A shut probe finding work due since `due`.
    fn shut(due: SystemTime) -> GatedProbe {
        GatedProbe {
            due,
            asked: AtomicUsize::new(0),
            gate: CancellationToken::new(),
        }
    }

    /// How many probes were entered.
    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    /// Let every waiting probe answer.
    fn open(&self) {
        self.gate.cancel();
    }
}

#[async_trait]
impl PendingWorkProbe for GatedProbe {
    async fn earliest_pending_work(&self, _database: &TenantDatabaseName, _existence: TenantExistence) -> Result<PendingWork, PendingWorkError> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.gate.cancelled().await;
        Ok(PendingWork::DueAt(self.due))
    }
}

/// A manager of `registered` tenants under `tenancy`, building through
/// `factory` and probing through `probe`, whose schedule holds `due` due.
fn manager(tenancy: TenancyConfig, registered: &[String], factory: &Arc<GatedWakeFactory>, probe: Arc<dyn PendingWorkProbe>, due: &[String]) -> Arc<Manager> {
    let registered: Vec<&str> = registered.iter().map(String::as_str).collect();
    let due: Vec<&str> = due.iter().map(String::as_str).collect();
    TenantRuntimeManager::new(
        tenancy,
        Arc::new(FakeRegistry::new(&registered)),
        Arc::clone(factory),
        probe,
        Arc::new(FakeSchedule::claiming(&due)),
        loading_slots(),
    )
}

/// The tenant names `<prefix>1` to `<prefix><count>`.
fn names(prefix: &str, count: usize) -> Vec<String> {
    (1..=count).map(|index| format!("{prefix}{index}")).collect()
}

/// `first` and `second` together, as the registry takes them.
fn both(first: &[String], second: &[String]) -> Vec<String> {
    first.iter().chain(second).cloned().collect()
}

/// A probe finding every tenant's work due now.
fn due_now() -> Arc<dyn PendingWorkProbe> {
    Arc::new(FakeProbe::due_at(SystemTime::now()))
}

/// Run one pass on its own task, so the scenario watches its wakes while they
/// run.
fn spawn_pass(manager: &Arc<Manager>) -> JoinHandle<WakePassReport> {
    let manager = Arc::clone(manager);
    tokio::spawn(async move {
        let now = SystemTime::now();
        manager
            .run_wake_pass(&FakeCatchUp::listing(&[]), now, now + LEASE)
            .await
            .expect("the pass completes")
    })
}

/// Wait until `holds` does, failing with `what` after five seconds.
async fn until(what: &str, holds: impl Fn() -> bool + Sync) {
    timeout(Duration::from_secs(5), async {
        while !holds() {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect(what);
}

/// Load every tenant of `tenants` for a request and let it go again.
async fn load_for_requests(manager: &Manager, tenants: &[String]) {
    for tenant in tenants {
        drop(
            manager
                .resolve_state(&TenantRef::Named(named(tenant)), TenantCreationPolicy::MustExist)
                .await
                .expect("the tenant resolves"),
        );
    }
    until_unleased(manager).await;
}

/// Whether `name` has a runtime in the cache.
fn resident(manager: &Manager, name: &str) -> bool {
    manager.runtimes.contains_key(&TenantRef::Named(named(name)))
}

/// How many of `tenants` have a runtime in the cache.
fn resident_count(manager: &Manager, tenants: &[String]) -> usize {
    tenants.iter().filter(|tenant| resident(manager, tenant)).count()
}

#[tokio::test]
async fn a_pass_builds_every_tenant_it_claimed_side_by_side() {
    let due = names("due", 4);
    let factory = Arc::new(GatedWakeFactory::open());
    let manager = manager(config(true, 64), &due, &factory, due_now(), &due);
    factory.shut();

    let pass = spawn_pass(&manager);
    until("every claimed tenant builds at once", || factory.built() == 4).await;
    assert_eq!(manager.runtimes.len(), 0, "no build finishes while the gate is shut");
    factory.open_gate();
    let report = pass.await.expect("the pass joins");

    assert_eq!((report.scheduled, report.overdue, report.next), (4, None, NextWakePass::Immediately));
    assert_eq!(resident_count(&manager, &due), 4);
}

#[tokio::test]
async fn the_wakes_of_a_pass_build_no_more_at_once_than_the_build_bound_allows() {
    let due = names("due", 4);
    let factory = Arc::new(GatedWakeFactory::open());
    let manager = manager(bounded_config(64, 2, 8), &due, &factory, due_now(), &due);
    factory.shut();

    let pass = spawn_pass(&manager);
    until("two wakes build", || factory.built() == 2).await;
    sleep(Duration::from_millis(50)).await;
    assert_eq!(factory.built(), 2, "the other two wakes wait for a build permit");
    factory.open_gate();
    let report = pass.await.expect("the pass joins");

    assert_eq!((report.scheduled, factory.built()), (4, 4));
    assert_eq!(resident_count(&manager, &due), 4);
}

#[tokio::test]
async fn wakes_into_a_full_cache_unload_one_runtime_for_each_they_cache_and_never_overfill_it() {
    let (loaded, due) = (names("loaded", 6), names("due", 4));
    let factory = Arc::new(GatedWakeFactory::open());
    let manager = manager(config(true, 6), &both(&loaded, &due), &factory, due_now(), &due);
    load_for_requests(&manager, &loaded).await;
    factory.shut();

    let pass = spawn_pass(&manager);
    until("every claimed tenant builds at once", || factory.built() == loaded.len() + due.len()).await;
    assert_eq!(
        (manager.runtimes.len(), manager.places_taken()),
        (2, 6),
        "each build in flight holds the place it unloaded a runtime for, and none has cached its runtime yet"
    );
    factory.open_gate();
    let report = pass.await.expect("the pass joins");
    manager.await_evictions().await;

    assert_eq!(report.scheduled, 4);
    assert_eq!((manager.runtimes.len(), manager.places_taken()), (6, 6), "the cache ends full, not past full");
    assert_eq!(resident_count(&manager, &due), 4);
    assert_eq!(resident_count(&manager, &loaded), 2);
    assert_eq!(factory.shutdowns(), 4, "one runtime was unloaded for each woken runtime cached");
}

#[tokio::test]
async fn a_request_cold_build_beside_wakes_in_flight_unloads_for_itself_and_the_cache_never_overfills() {
    let (loaded, due) = (names("loaded", 6), names("due", 4));
    let fresh = "fresh".to_owned();
    let factory = Arc::new(GatedWakeFactory::open());
    let registered = both(&both(&loaded, &due), slice::from_ref(&fresh));
    let manager = manager(config(true, 6), &registered, &factory, due_now(), &due);
    load_for_requests(&manager, &loaded).await;
    factory.shut();

    let pass = spawn_pass(&manager);
    until("every claimed tenant builds at once", || factory.built() == loaded.len() + due.len()).await;
    let request = {
        let manager = Arc::clone(&manager);
        let fresh = TenantRef::Named(named(&fresh));
        tokio::spawn(async move { manager.resolve_state(&fresh, TenantCreationPolicy::MustExist).await.map(drop) })
    };
    until("the request's cold build starts", || factory.built() == loaded.len() + due.len() + 1).await;
    assert_eq!(
        (manager.runtimes.len(), manager.places_taken()),
        (1, 5),
        "the cold build unloaded a runtime for itself instead of counting a place a wake holds as free"
    );
    factory.open_gate();
    pass.await.expect("the pass joins");
    request.await.expect("the request joins").expect("the tenant resolves");
    until_unleased(&manager).await;
    manager.await_evictions().await;

    assert_eq!((manager.runtimes.len(), manager.places_taken()), (6, 6), "the cache ends full, not past full");
    assert!(resident(&manager, &fresh));
    assert_eq!(resident_count(&manager, &due), 4);
    assert_eq!(resident_count(&manager, &loaded), 1);
}

#[tokio::test]
async fn wakes_that_find_fewer_places_than_their_pass_counted_defer_the_rest_and_report_them_overdue() {
    let (loaded, due) = (names("loaded", 6), names("due", 4));
    let fell_due = SystemTime::now() - Duration::from_secs(30);
    let probe = Arc::new(GatedProbe::shut(fell_due));
    let factory = Arc::new(GatedWakeFactory::open());
    let manager = manager(
        config(true, 6),
        &both(&loaded, &due),
        &factory,
        Arc::clone(&probe) as Arc<dyn PendingWorkProbe>,
        &due,
    );
    load_for_requests(&manager, &loaded).await;

    let pass = spawn_pass(&manager);
    until("every claimed tenant is probed at once", || probe.asked() == 4).await;
    let mut held = Vec::new();
    for tenant in &loaded[..4] {
        held.push(
            manager
                .resolve_state(&TenantRef::Named(named(tenant)), TenantCreationPolicy::MustExist)
                .await
                .expect("the tenant resolves"),
        );
    }
    probe.open();
    let report = pass.await.expect("the pass joins");

    assert_eq!((report.scheduled, report.next), (4, NextWakePass::Immediately));
    assert_eq!(
        report.overdue,
        NonZeroUsize::new(2).map(|count| OverdueWakes::new(count, fell_due)),
        "the two wakes left without a place are overdue since their work fell due"
    );
    assert_eq!(resident_count(&manager, &due), 2, "the two runtimes no request holds made two places");
    assert!(
        loaded[..4].iter().all(|tenant| resident(&manager, tenant)),
        "a runtime a request holds is never unloaded"
    );
    assert_eq!(manager.runtimes.len(), 6);
    drop(held);
}
