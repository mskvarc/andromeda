//! A periodic subscription over Entities whose names the broker no longer holds in memory sends its first notification
//! at its first grid point.

use andromeda_test_suite::{broker, broker_role::BrokerRole, namespace::Namespace, notification_sink::NotificationSink, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Entity, Lossless, NgsiLdMediaType},
    query::{EntitySelector, builders::SelectorTypeBuilder},
    subscription::{Endpoint, NotificationParams, Subscription},
};
use std::time::{Duration, Instant};
use tokio::time::sleep;

/// Twice the forgetful broker's `database.name_cache.idle_eviction_after`, so every name the Vehicles hold has gone
/// unused long enough to be forgotten.
const NAMES_FORGOTTEN: Duration = Duration::from_secs(4);

/// The first grid point a `timeInterval` of 1 falls on, and the sweeps the stack runs every second around it.
const FIRST_NOTIFICATION: Duration = Duration::from_secs(3);

/// Pins: on a broker forgetting a dictionary name unused for two seconds, in a tenant holding three Vehicles with a
/// `speed` Property and an `isParkedIn` Relationship, a Subscription with `timeInterval` 1 and no `q` or `attrs` to
/// their type, created four seconds after them, sends its first notification within three seconds, carrying the three
/// Vehicles
/// Clause: 5.8.6, 5.2.12
/// Tenant: private (the subject is the tenant's one background connection, which the periodic read holds; the shared
/// tenant's other periodic work would hold it too)
/// Recorded: Andromeda configuration, not v1.9.1: the forgetful broker forgets a dictionary name unused for two seconds
/// (`database.name_cache.idle_eviction_after`), so the periodic read meets keys whose names it reads from the
/// dictionary; the stack sweeps every second, and the bound is the interval plus two sweeps
#[gtest]
#[tokio::test]
async fn a_ntf_trg_9019_a_periodic_subscription_over_entities_whose_names_were_forgotten_notifies_at_its_first_grid_point() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::client(BrokerRole::Forgetful)?;
    let sink = NotificationSink::start().await?;
    let tenant = broker::private_tenant(&broker, &namespace).await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let parking_id = namespace.urn("Parking", 1)?;
    let mut vehicle_ids = Vec::new();
    for n in 1..=3 {
        let vehicle_id = namespace.urn("Vehicle", n)?;
        let vehicle = Entity::builder()
            .id(vehicle_id.clone())
            .entity_type(vehicle_type.clone())
            .property("speed", 20)
            .relationship("isParkedIn", parking_id.clone())
            .build()?;
        tenant.entities().create(&vehicle).send().await?.done()?;
        vehicle_ids.push(vehicle_id.to_string());
    }
    sleep(NAMES_FORGOTTEN).await;
    let subscription = Subscription::builder()
        .id(namespace.subscription_id("periodic")?)
        .entities([EntitySelector::new(SelectorTypeBuilder::from(&vehicle_type).build()?)])
        .time_interval(1)
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint("periodic")?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    let created = Instant::now();
    tenant.subscriptions().create(&subscription).send().await?;
    let first = sink.wait_for("periodic", 1).await?;
    expect_that!(created.elapsed(), le(FIRST_NOTIFICATION));
    let mut notified: Vec<String> = first
        .entities(Lossless::Normalized)?
        .data()
        .iter()
        .map(|entity| entity.id.to_string())
        .collect();
    notified.sort_unstable();
    expect_that!(notified, eq(&vehicle_ids));
    Ok(())
}
