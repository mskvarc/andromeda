//! A periodic Subscription of a tenant the broker holds loaded when it stops notifies within the wake bound of the
//! next start.

use andromeda_test_suite::{
    broker,
    broker_process::BrokerProcess,
    broker_role::BrokerRole,
    namespace::Namespace,
    notification_sink::NotificationSink,
    periodic_tenants::subscribe_periodic_tenants,
    tenant_set::TenantSet,
};
use chrono::{DateTime, TimeDelta, Utc};
use googletest::prelude::*;
use ngsi_ld::model::Lossless;

/// The tenants loaded after the periodic one, many times the three places the broker keeps beside the default tenant.
const OTHERS: usize = 40;
/// How many of them are brought up at once.
const CONCURRENCY: usize = 8;
/// The Subscription's `timeInterval`, in seconds.
const INTERVAL_SECONDS: u32 = 5;
/// The broker's `tenancy.residency.min_wake_interval`, in seconds.
const MIN_WAKE_SECONDS: i64 = 5;

/// Pins: on a broker keeping four tenants loaded, the default tenant among them, a tenant whose Subscription has
/// `timeInterval` 5 is unloaded by 40 tenants loaded after it and woken for its notifications; the broker receives
/// SIGTERM while it holds the tenant and is started again, and the first notification after the start is sent within
/// 6 seconds of the broker answering requests
/// Clause: 5.8.6, 5.2.12
/// Tenant: private, 41 of them (the subject is a whole broker process stopping with a tenant loaded for its due work)
/// Recorded: Andromeda configuration, not v1.9.1: a tenant loaded when the broker stops is loaded again for its due
/// work within `min_wake_interval` (5 s) of the next start; the bound is the interval plus a second of the tenant's
/// load and the notification's delivery
#[gtest]
#[tokio::test]
async fn a_ntf_trg_9018_a_periodic_subscription_of_a_tenant_loaded_when_the_broker_receives_sigterm_notifies_within_min_wake_interval_of_its_start()
-> Result<()> {
    let namespace = Namespace::fresh();
    let process = BrokerProcess::of(BrokerRole::Restarted)?;
    let broker = broker::client(BrokerRole::Restarted)?;
    let sink = NotificationSink::start().await?;
    let periodic = subscribe_periodic_tenants(&broker, &namespace, &sink, 1, INTERVAL_SECONDS).await?;
    let _others = TenantSet::provision(&broker, &Namespace::fresh(), OTHERS, CONCURRENCY).await?;
    let before_wake = sink.received(0).await?.len();
    sink.wait_for_at_least(0, before_wake + 2).await?;

    process.terminate().await?;
    process.start().await?;
    let started = Utc::now();
    let before_start = sink.received(0).await?.len();
    let received = sink.wait_for_at_least(0, before_start + 1).await?;

    let notified_at = DateTime::<Utc>::from(*received[before_start].entities(Lossless::Normalized)?.notified_at());
    drop(periodic);
    verify_that!(notified_at - started, le(TimeDelta::seconds(MIN_WAKE_SECONDS + 1)))
}
