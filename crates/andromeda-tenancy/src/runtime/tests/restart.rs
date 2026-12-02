//! A broker that stops or dies leaves every tenant it held loaded to the next
//! broker over the same wake schedule, which wakes each of them within
//! `min_wake_interval` of its start without the reconciliation sweep.

use crate::{
    creation_policy::TenantCreationPolicy,
    runtime::{
        TenantRuntimeManager,
        tests::{
            FakeFactory,
            FakeProbe,
            FakeRegistry,
            config,
            loading_slots,
            named,
            wake_pass::FakeCatchUp,
            wake_timing::{TimedSchedule, resident, run_waker},
        },
    },
    tenant_ref::TenantRef,
    wake_schedule::TenantWakeSchedule,
};
use andromeda_configuration::{human_duration::HumanDuration, schema::tenancy::TenancyConfig};
use pretty_assertions::assert_eq;
use std::{
    sync::{Arc, atomic::AtomicUsize},
    time::{Duration, SystemTime},
};
use tokio::time::{Instant, sleep, timeout};

/// The manager the scenarios run.
type Manager = TenantRuntimeManager<FakeRegistry, FakeFactory>;

/// The brokers' `min_wake_interval`.
const MIN_WAKE: Duration = Duration::from_secs(2);

/// How late past `min_wake_interval` of the next broker's start the tenant may
/// be loaded: its hold falls due one `min_wake_interval` after the stopped
/// broker last held it, which is before the next broker starts, and the waker
/// wakes at that instant into a build of a few milliseconds.
const LOAD_ALLOWANCE: Duration = Duration::from_millis(250);

/// How a broker lets go of the tenants it holds.
#[derive(Clone, Copy)]
enum Stop {
    /// It dies: nothing is shut down.
    Killed,
    /// It shuts every loaded runtime down, as a SIGTERM does.
    Graceful,
}

/// Brokers keeping four tenants loaded and waking a tenant no earlier than
/// [`MIN_WAKE`] after it was unloaded.
fn tenancy() -> TenancyConfig {
    let mut tenancy = config(true, 4);
    tenancy.residency.min_wake_interval = HumanDuration::from_secs(MIN_WAKE.as_secs());
    tenancy
}

/// A broker over `schedule` whose tenants always have work due as they are
/// probed.
fn broker(registry: &Arc<FakeRegistry>, schedule: &Arc<TimedSchedule>) -> Arc<Manager> {
    TenantRuntimeManager::new(
        tenancy(),
        Arc::clone(registry),
        Arc::new(FakeFactory::new(Arc::new(AtomicUsize::new(0)))),
        Arc::new(FakeProbe::due_as_answered()),
        Arc::clone(schedule) as Arc<dyn TenantWakeSchedule>,
        loading_slots(),
    )
}

/// Wake `tenant` on `manager` with one pass, as its waker would.
async fn wake_once(manager: &Manager, schedule: &TimedSchedule, tenant: &str) {
    schedule.write(&named(tenant), Some(SystemTime::now()));
    let now = SystemTime::now();
    manager
        .run_wake_pass(&FakeCatchUp::listing(&[]), now, now + Duration::from_mins(1))
        .await
        .expect("the pass completes");
    assert!(resident(manager, tenant), "{tenant} is woken");
}

/// Let go of `manager` the way `stop` says.
async fn stop(manager: Arc<Manager>, stop: Stop) {
    match stop {
        Stop::Killed => drop(manager),
        Stop::Graceful => manager.shutdown_all(Instant::now() + Duration::from_secs(5)).await,
    }
}

/// How long after the next broker over `schedule` starts it loads `tenant`.
async fn loaded_after_start(registry: &Arc<FakeRegistry>, schedule: &Arc<TimedSchedule>, tenant: &str) -> Duration {
    let started = SystemTime::now();
    let next = broker(registry, schedule);
    let waker = tokio::spawn(run_waker(Arc::clone(&next)));
    let loaded = timeout(MIN_WAKE * 5, async {
        while !resident(&next, tenant) {
            sleep(Duration::from_millis(10)).await;
        }
        SystemTime::now()
    })
    .await
    .expect("the next broker loads the tenant");
    waker.abort();
    loaded.duration_since(started).unwrap_or_default()
}

/// A tenant woken on one broker is woken by the next within
/// `min_wake_interval` of its start, after the first stops as `how` says.
async fn assert_a_woken_tenant_is_woken_by_the_next_broker(how: Stop) {
    let registry = Arc::new(FakeRegistry::new(&["periodic"]));
    let schedule = Arc::new(TimedSchedule::default());
    let first = broker(&registry, &schedule);
    wake_once(&first, &schedule, "periodic").await;

    stop(first, how).await;
    let waited = loaded_after_start(&registry, &schedule, "periodic").await;

    assert!(waited <= MIN_WAKE + LOAD_ALLOWANCE, "loaded {waited:?} after the next broker started");
}

#[tokio::test]
async fn a_tenant_woken_by_a_broker_that_dies_is_woken_by_the_next_within_min_wake_interval_of_its_start() {
    assert_a_woken_tenant_is_woken_by_the_next_broker(Stop::Killed).await;
}

#[tokio::test]
async fn a_tenant_woken_by_a_broker_that_stops_gracefully_is_woken_by_the_next_within_min_wake_interval_of_its_start() {
    assert_a_woken_tenant_is_woken_by_the_next_broker(Stop::Graceful).await;
}

#[tokio::test]
async fn a_tenant_a_request_loaded_on_a_broker_that_dies_is_woken_by_the_next_within_min_wake_interval_of_its_start() {
    let registry = Arc::new(FakeRegistry::new(&["visited"]));
    let schedule = Arc::new(TimedSchedule::default());
    let first = broker(&registry, &schedule);
    drop(
        first
            .resolve_state(&TenantRef::Named(named("visited")), TenantCreationPolicy::MustExist)
            .await
            .expect("the tenant resolves"),
    );

    stop(first, Stop::Killed).await;
    let waited = loaded_after_start(&registry, &schedule, "visited").await;

    assert!(waited <= MIN_WAKE + LOAD_ALLOWANCE, "loaded {waited:?} after the next broker started");
}

#[tokio::test]
async fn a_tenant_loaded_past_several_min_wake_intervals_keeps_a_hold_that_never_falls_due_and_is_never_claimed_again() {
    let registry = Arc::new(FakeRegistry::new(&["periodic"]));
    let schedule = Arc::new(TimedSchedule::default());
    let first = broker(&registry, &schedule);
    schedule.write(&named("periodic"), Some(SystemTime::now()));
    let waker = tokio::spawn(run_waker(Arc::clone(&first)));

    // The waker renews the hold in the pass that runs as it lapses, one
    // `MIN_WAKE` after the last renewal. The hold is read half an interval
    // after a renewal: read at a renewal, it is the lapsed hold whenever that
    // pass has yet to run.
    sleep(MIN_WAKE * 3 + MIN_WAKE / 2).await;
    let held = schedule.wake_of("periodic");
    let now = SystemTime::now();
    waker.abort();

    assert!(resident(&first, "periodic"));
    assert_eq!(schedule.claims_of("periodic"), 1, "only the first wake claims it");
    assert!(held.is_some_and(|at| at > now && at <= now + MIN_WAKE), "it holds {held:?} at {now:?}");
    stop(first, Stop::Killed).await;
    let waited = loaded_after_start(&registry, &schedule, "periodic").await;
    assert!(waited <= MIN_WAKE + LOAD_ALLOWANCE, "loaded {waited:?} after the next broker started");
}
