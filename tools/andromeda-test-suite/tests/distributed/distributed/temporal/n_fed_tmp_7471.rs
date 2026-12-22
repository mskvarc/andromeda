//! A split query decides q on the merged entity before its pick reduces the aggregates.

use andromeda_test_suite::{
    aggregation_matcher::{has_aggregate, period},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
    peer_role::PeerRole,
    projected_rooms::{Lists, hourly, members},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
    query::{EntitySplitting, q},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
};

/// Pins: Query Temporal Evolution of Entities as `aggregatedValues` max with `splitEntities` true, q=humidity>30 and
/// pick=id,type,temperature, over two Rooms whose temperature broker A holds and whose humidity, 40 and 10, broker B
/// holds, answers only the Room of humidity 40, with `id`, `type` and temperature
/// Clause: 5.7.4.4, 5.7.4.5, 4.21, 4.5.19
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7471_a_split_query_decides_q_on_the_merged_entity_before_its_pick_reduces_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_type = namespace.entity_type("Room")?;
    let humid_id = namespace.urn("Room", 1)?;
    for (id, temperature, humidity) in [(humid_id.clone(), 21, 40), (namespace.urn("Room", 2)?, 25, 10)] {
        for (holder, attribute, value) in [(&broker, "temperature", temperature), (&broker_b, "humidity", humidity)] {
            let part = TemporalEntity::builder()
                .id(id.clone())
                .entity_type(room_type.clone())
                .property(attribute, Property::builder(value).observed_at("2026-11-06T08:00:00Z".parse()?))
                .build()?;
            holder.temporal().create_or_update(&part).send().await?.created()?;
        }
    }
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(room_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .operations([DistributedOperation::RetrieveTemporal, DistributedOperation::QueryTemporal])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let page = broker
        .with_accept(Accept::any())
        .temporal()
        .query_projected_aggregated(hourly(AggregationMethod::Max)?)
        .entity_type(&room_type)
        .split_entities(EntitySplitting::Split)
        .q(q::attr("humidity").gt(30))
        .maybe_pick(Lists::picking("id,type,temperature")?.pick)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(1)));
    let reduced = page.items().first().or_fail()?;
    expect_that!(reduced.id.as_ref(), some(eq(&humid_id)));
    expect_that!(members(reduced), elements_are![eq(&"id"), eq(&"type"), eq(&"temperature")]);
    expect_that!(reduced, has_aggregate("temperature", AggregationMethod::Max, nth(0, period().value(21))));
    Ok(())
}
