//! An entity no method obtains a value for is answered from every holder of it.

use andromeda_test_suite::{
    aggregation_matcher::{has_aggregate, period},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
    peer_role::PeerRole,
    projected_rooms::hourly,
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        EntityId,
        Input,
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
};

/// Pins: over a Room only broker B holds, with a String name alone, and a Room brokers A and B each hold with a name and
/// the temperatures 27 and 21 in one hour, Retrieve and Query as `aggregatedValues` avg per hour answer, without a
/// warning, both Rooms with an empty avg for the name, and the temperature average 24 for the shared one
/// Clause: 4.5.0, 4.5.19, 4.5.5, 5.7.3.4, 5.7.4.4
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7494_an_entity_no_method_obtains_a_value_for_is_answered_from_every_holder() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_type = namespace.entity_type("Room")?;
    let named_id = namespace.urn("Room", 1)?;
    let shared_id = namespace.urn("Room", 2)?;
    let part = |id: &EntityId, temperature: Option<i64>, observed: &str| -> Result<TemporalEntity<Input>> {
        let room = TemporalEntity::builder()
            .id(id.clone())
            .entity_type(room_type.clone())
            .property("name", Property::builder("Lab").observed_at(observed.parse()?));
        Ok(match temperature {
            Some(temperature) => room.property("temperature", Property::builder(temperature).observed_at(observed.parse()?)),
            None => room,
        }
        .build()?)
    };
    let held_here = part(&shared_id, Some(27), "2026-11-06T08:30:00Z")?;
    broker.temporal().create_or_update(&held_here).send().await?.created()?;
    for held_there in [
        part(&named_id, None, "2026-11-06T08:00:00Z")?,
        part(&shared_id, Some(21), "2026-11-06T08:00:00Z")?,
    ] {
        broker_b.temporal().create_or_update(&held_there).send().await?.created()?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let valueless = || has_aggregate("name", AggregationMethod::Avg, len(eq(0)));
    let averaged = || has_aggregate("temperature", AggregationMethod::Avg, all!(len(eq(1)), nth(0, period().value(24))));
    let heads = broker.with_heads().with_accept(Accept::any());
    for id in [&named_id, &shared_id] {
        let retrieved = heads
            .temporal()
            .retrieve_aggregated(id)
            .selection(hourly(AggregationMethod::Avg)?)
            .send()
            .await?;
        expect_that!(retrieved.outcome.body(), valueless(), "{id}");
        expect_that!(retrieved.head.headers().get("ngsild-warning"), none(), "{id}");
        if id == &shared_id {
            expect_that!(retrieved.outcome.body(), averaged());
        }
    }
    let queried = heads
        .temporal()
        .query_aggregated(hourly(AggregationMethod::Avg)?)
        .entity_type(&room_type)
        .send()
        .await?;
    expect_that!(queried.outcome.items(), len(eq(2)));
    for room in queried.outcome.items() {
        expect_that!(room, valueless(), "{}", room.id);
    }
    let shared = queried.outcome.items().iter().find(|room| room.id == shared_id).or_fail()?;
    expect_that!(shared, averaged());
    expect_that!(queried.head.headers().get("ngsild-warning"), none());
    Ok(())
}
