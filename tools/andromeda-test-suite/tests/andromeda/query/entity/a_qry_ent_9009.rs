//! A query over Entities whose names the broker no longer holds in memory answers on a tenant of one connection.

use andromeda_test_suite::{broker, broker_role::BrokerRole, identity_matcher::ids_in_order, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType},
    query::Locality,
};
use std::time::{Duration, Instant};
use tokio::time::sleep;

/// Twice the forgetful broker's `database.name_cache.idle_eviction_after`, so every name the Vehicles hold has gone
/// unused long enough to be forgotten.
const NAMES_FORGOTTEN: Duration = Duration::from_secs(4);

/// The longest the query may take: a read that waited for its own connection would wait out the acquire deadline.
const ANSWERED_WITHIN: Duration = Duration::from_secs(1);

/// Pins: on a broker forgetting a dictionary name unused for two seconds and serving the default tenant's requests on
/// one connection, Query Entities by type over three Vehicles with a `speed` Property and an `isParkedIn` Relationship,
/// sent four seconds after they were created, answers 200 within one second with the three Vehicles in identifier order
/// Clause: 5.7.2
/// Recorded: Andromeda configuration, not v1.9.1: the forgetful broker forgets a dictionary name unused for two seconds
/// (`database.name_cache.idle_eviction_after`) and opens one request connection for the default tenant
/// (`tenancy.default_tenant.max_connections`), so the read of the Vehicles reads their names from the dictionary through
/// the pool whose one connection the read takes
#[gtest]
#[tokio::test]
async fn a_qry_ent_9009_a_query_over_entities_whose_names_were_forgotten_answers_on_a_tenant_of_one_connection() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::client(BrokerRole::Forgetful)?;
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
        broker.entities().create(&vehicle).send().await?.done()?;
        vehicle_ids.push(vehicle_id);
    }
    sleep(NAMES_FORGOTTEN).await;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let sent = Instant::now();
    let answered = json.entities().query().entity_type(&vehicle_type).locality(Locality::Local).send().await?;
    expect_that!(sent.elapsed(), le(ANSWERED_WITHIN));
    expect_that!(answered.items(), ids_in_order(&vehicle_ids));
    Ok(())
}
