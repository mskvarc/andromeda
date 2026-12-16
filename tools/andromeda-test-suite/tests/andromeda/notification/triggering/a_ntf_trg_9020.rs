//! A periodic subscription keeps its grid while another periodic subscription reads Entities whose names the broker
//! no longer holds in memory.

use andromeda_test_suite::{broker, broker_role::BrokerRole, namespace::Namespace, notification_sink::NotificationSink, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Entity, NgsiLdMediaType},
    query::{EntitySelector, builders::SelectorTypeBuilder},
    subscription::{Endpoint, NotificationParams, Subscription},
};
use std::time::Duration;
use tokio::time::sleep;

/// Twice the forgetful broker's `database.name_cache.idle_eviction_after`, so every name the Vehicles hold has gone
/// unused long enough to be forgotten.
const NAMES_FORGOTTEN: Duration = Duration::from_secs(4);

/// The window the Parking's grid is watched over once the Vehicles' Subscription exists.
const WINDOW: Duration = Duration::from_secs(4);

/// Pins: on a broker forgetting a dictionary name unused for two seconds, in a tenant where a Subscription with
/// `timeInterval` 1 to the type of one Parking notifies, three Vehicles are created and, four seconds later, a
/// Subscription with `timeInterval` 1 and no `q` or `attrs` to their type; the Parking's Subscription sends at least
/// three notifications in the four seconds after
/// Clause: 5.8.6, 5.2.12
/// Tenant: private (the subject is the tenant's one background connection, which each periodic read holds; the shared
/// tenant's other periodic work would hold it too)
/// Recorded: Andromeda configuration, not v1.9.1: the forgetful broker forgets a dictionary name unused for two seconds
/// (`database.name_cache.idle_eviction_after`), so the Vehicles' periodic read meets keys whose names it reads from the
/// dictionary; four grid points of one second fall in the window, and the bound leaves one to the stack's sweep of
/// every second
#[gtest]
#[tokio::test]
async fn a_ntf_trg_9020_a_periodic_subscription_keeps_its_grid_while_another_reads_entities_whose_names_were_forgotten() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::client(BrokerRole::Forgetful)?;
    let sink = NotificationSink::start().await?;
    let tenant = broker::private_tenant(&broker, &namespace).await?;
    let parking_type = namespace.entity_type("Parking")?;
    let parking_id = namespace.urn("Parking", 1)?;
    let parking = Entity::builder()
        .id(parking_id.clone())
        .entity_type(parking_type.clone())
        .property("free", 4)
        .build()?;
    tenant.entities().create(&parking).send().await?.done()?;
    let parking_subscription = Subscription::builder()
        .id(namespace.subscription_id("parking")?)
        .entities([EntitySelector::new(SelectorTypeBuilder::from(&parking_type).build()?)])
        .time_interval(1)
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint("parking")?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    tenant.subscriptions().create(&parking_subscription).send().await?;
    sink.wait_for("parking", 1).await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    for n in 1..=3 {
        let vehicle = Entity::builder()
            .id(namespace.urn("Vehicle", n)?)
            .entity_type(vehicle_type.clone())
            .property("speed", 20)
            .relationship("isParkedIn", parking_id.clone())
            .build()?;
        tenant.entities().create(&vehicle).send().await?.done()?;
    }
    sleep(NAMES_FORGOTTEN).await;
    let vehicle_subscription = Subscription::builder()
        .id(namespace.subscription_id("vehicles")?)
        .entities([EntitySelector::new(SelectorTypeBuilder::from(&vehicle_type).build()?)])
        .time_interval(1)
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint("vehicles")?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    let before = sink.received("parking").await?.len();
    tenant.subscriptions().create(&vehicle_subscription).send().await?;
    let after = sink.count_after("parking", WINDOW).await?;
    expect_that!(after - before, ge(3));
    Ok(())
}
