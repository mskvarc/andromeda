//! A creating request's tenant is resolved without provisioning it while the
//! registry holds no row for it, and as any creating request otherwise.

use crate::{
    creation_policy::TenantCreationPolicy,
    error::TenancyError,
    runtime::{
        TenantRuntimeManager,
        tests::{FakeProbe, FakeRegistry, FakeSchedule, GatedFactory, Harness, config, harness, loading_slots, named},
    },
    tenant_ref::TenantRef,
};
use pretty_assertions::assert_eq;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{sync::Notify, time::sleep};

/// How many registered-only resolutions of one tenant run at once.
const CONCURRENT: usize = 8;

/// A manager over `registry` whose every build waits on `gate`, with its
/// factory.
fn gated(registry: &Arc<FakeRegistry>, gate: &Arc<Notify>) -> (Arc<TenantRuntimeManager<FakeRegistry, GatedFactory>>, Arc<GatedFactory>) {
    let factory = Arc::new(GatedFactory {
        built: AtomicUsize::new(0),
        shutdowns: Arc::new(AtomicUsize::new(0)),
        gate: Arc::clone(gate),
    });
    let manager = TenantRuntimeManager::new(
        config(true, 64),
        Arc::clone(registry),
        Arc::clone(&factory),
        Arc::new(FakeProbe::none()),
        Arc::new(FakeSchedule::inert()),
        loading_slots(),
    );
    (manager, factory)
}

/// Concurrent first requests to a cold registered tenant share its build lock,
/// so the registry is read once, by the request that builds the runtime.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_registered_only_resolutions_of_a_cold_tenant_read_the_registry_once() {
    let registry = Arc::new(FakeRegistry::new(&["acme"]));
    let gate = Arc::new(Notify::new());
    let (manager, factory) = gated(&registry, &gate);
    let tenant = TenantRef::Named(named("acme"));

    let handles: Vec<_> = (0..CONCURRENT)
        .map(|_| {
            let manager = Arc::clone(&manager);
            let tenant = tenant.clone();
            tokio::spawn(async move { manager.resolve_registered_state(&tenant).await })
        })
        .collect();
    sleep(Duration::from_millis(200)).await;
    assert_eq!(registry.lookups.load(Ordering::Relaxed), 1, "only the building request reads the registry");

    gate.notify_waiters();
    for handle in handles {
        let resolved = handle.await.expect("the task joins").expect("a registered tenant resolves");
        assert!(resolved.is_some(), "every request is served the registered tenant");
    }
    assert_eq!(registry.lookups.load(Ordering::Relaxed), 1);
    assert_eq!(factory.built.load(Ordering::Relaxed), 1);
    assert_eq!(registry.provisioned.load(Ordering::Relaxed), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_registered_only_resolutions_of_an_unregistered_tenant_provision_and_build_nothing() {
    let registry = Arc::new(FakeRegistry::new(&[]));
    let gate = Arc::new(Notify::new());
    let (manager, factory) = gated(&registry, &gate);
    let tenant = TenantRef::Named(named("acme"));

    let handles: Vec<_> = (0..CONCURRENT)
        .map(|_| {
            let manager = Arc::clone(&manager);
            let tenant = tenant.clone();
            tokio::spawn(async move { manager.resolve_registered_state(&tenant).await })
        })
        .collect();
    for handle in handles {
        let resolved = handle.await.expect("the task joins").expect("an unregistered tenant is no failure");
        assert!(resolved.is_none(), "nothing is served for a tenant the registry does not hold");
    }

    assert_eq!(registry.provisioned.load(Ordering::Relaxed), 0);
    assert_eq!(factory.built.load(Ordering::Relaxed), 0);
    assert!(registry.provisional().is_empty(), "no provisional row is written");
    assert!(!manager.runtimes.contains_key(&tenant), "no runtime is cached");
}

#[tokio::test]
async fn an_unregistered_tenant_resolves_to_none_and_is_neither_provisioned_nor_built() {
    let Harness {
        manager, registry, factory, ..
    } = harness(&[], true, 64);

    let resolved = manager
        .resolve_registered_state(&TenantRef::Named(named("acme")))
        .await
        .expect("an unregistered tenant is no failure");

    assert!(resolved.is_none(), "nothing is served for a tenant the registry does not hold");
    assert_eq!(registry.provisioned.load(Ordering::Relaxed), 0);
    assert_eq!(factory.built.load(Ordering::Relaxed), 0);
    assert!(registry.provisional().is_empty(), "no provisional row is written");
}

#[tokio::test]
async fn a_registered_tenant_resolves_to_its_state() {
    let Harness { manager, registry, .. } = harness(&["acme"], true, 64);

    let resolved = manager
        .resolve_registered_state(&TenantRef::Named(named("acme")))
        .await
        .expect("a registered tenant resolves");

    assert_eq!(resolved.map(|leased| leased.state.as_str().to_owned()).as_deref(), Some("db_acme"));
    assert_eq!(registry.provisioned.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn a_tenant_with_a_cached_runtime_resolves_without_reading_the_registry() {
    let Harness { manager, registry, .. } = harness(&["acme"], true, 64);
    let tenant = TenantRef::Named(named("acme"));
    let first = manager
        .resolve_state(&tenant, TenantCreationPolicy::MustExist)
        .await
        .expect("the tenant resolves");
    let lookups = registry.lookups.load(Ordering::Relaxed);

    let resolved = manager.resolve_registered_state(&tenant).await.expect("a cached tenant resolves");

    let state = resolved.map(|leased| leased.state).expect("a cached tenant is served");
    assert!(Arc::ptr_eq(&state, &first.state), "the cached runtime is the one served");
    assert_eq!(registry.lookups.load(Ordering::Relaxed), lookups);
}

#[tokio::test]
async fn a_named_tenant_on_a_single_tenant_deployment_is_refused() {
    let Harness { manager, registry, .. } = harness(&[], false, 64);

    let resolved = manager.resolve_registered_state(&TenantRef::Named(named("acme"))).await;

    assert!(matches!(resolved, Err(TenancyError::MultiTenancyDisabled)), "{:?}", resolved.err());
    assert_eq!(registry.lookups.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn the_unnamed_default_resolves_on_a_single_tenant_deployment() {
    let Harness { manager, .. } = harness(&[], false, 64);

    let resolved = manager
        .resolve_registered_state(&TenantRef::UnnamedDefault)
        .await
        .expect("the default tenant resolves");

    assert_eq!(resolved.map(|leased| leased.state.as_str().to_owned()).as_deref(), Some("andromeda"));
}

/// A provisional tenant is served to a creating request, as clause 5.5.10
/// leaves a tenant an earlier creating request made until it holds information.
#[tokio::test]
async fn a_provisional_tenant_is_served() {
    let Harness {
        manager, registry, factory, ..
    } = harness(&[], true, 64);
    registry.register_provisional("acme");

    let resolved = manager
        .resolve_registered_state(&TenantRef::Named(named("acme")))
        .await
        .expect("a provisional tenant resolves");

    assert_eq!(resolved.map(|leased| leased.state.as_str().to_owned()).as_deref(), Some("db_acme"));
    assert_eq!(factory.built.load(Ordering::Relaxed), 1);
    assert!(registry.is_provisional("acme"), "the tenant stays provisional until it holds information");
}
