//! A part recorded under another type than a query names keys none of its groups.

use andromeda_test_suite::{
    body_json::{json_absent, json_equals},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    raw_temporal,
    recording_relay::RecordingRelay,
    room_readings::WINDOW,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{EntityTypeName, Property, evolution::TemporalEntity},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
};

/// Pins: broker A holds a Vehicle as a Bus in the zone north from 06:00 on, and the edge broker the same Vehicle as a Car with the
/// speed 10 at 09:00. Query for the Cars as `groupedValues` avg by zone, with `splitEntities` and without, answers the
/// average 10 under `@none` alone, and a query for the Cars and the Buses, like Retrieve, answers it under north alone
/// Clause: 4.5.19, 5.7.3.4, 5.7.4.4
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. The local part of a query is of
/// "all the Entities found locally, that meet all of the following conditions", the match of the Entity Types among them
#[gtest]
#[tokio::test]
async fn a_fed_tmp_7623_a_part_of_another_type_keys_no_group() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let id = namespace.urn("Vehicle", 1)?;
    let (car, bus) = (namespace.entity_type("Car")?, namespace.entity_type("Bus")?);
    let evolution = |entity_type: &EntityTypeName| TemporalEntity::builder().id(id.clone()).entity_type(entity_type.clone());
    let zone = Property::builder("north").observed_at("2026-11-06T06:00:00Z".parse()?);
    let speed = Property::builder(10).observed_at("2026-11-06T09:00:00Z".parse()?);
    let of_a_bus = evolution(&bus).property("zone", zone).build()?;
    let of_a_car = evolution(&car).property("speed", speed).build()?;
    broker.temporal().create_or_update(&of_a_bus).send().await?;
    broker::client(BrokerRole::Edge)?.temporal().create_or_update(&of_a_car).send().await?;
    let relay = RecordingRelay::start(BrokerRole::Edge)?;
    let registration = CSourceRegistration::builder(relay.endpoint().clone())
        .id(namespace.registration_id(1)?)
        .information([RegistrationInfo::builder().entities([EntityInfo::new(car.clone())]).build()?])
        .operations([DistributedOperation::QueryTemporal, DistributedOperation::RetrieveTemporal])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);

    let grouped = [
        WINDOW.as_slice(),
        &[("attrs", "speed"), ("format", "groupedValues"), ("aggrMethods", "avg"), ("aggrGroupBy", "zone")],
    ]
    .concat();
    let both = format!("{car},{bus}");
    for (types, group, absent) in [(car.as_str(), "['@none']", ".north"), (both.as_str(), ".north", "['@none']")] {
        for split in ["true", "false"] {
            let asking = [grouped.as_slice(), &[("type", types), ("splitEntities", split)]].concat();
            let answer = raw_temporal::query(&broker, &asking).await?;
            expect_that!(answer.body(), json_equals(&format!("$[0].speed.avg{group}[0][0]"), 10), "{types} split {split}");
            expect_that!(answer.body(), json_absent(&format!("$[0].speed.avg{absent}")), "{types} split {split}");
        }
    }
    let retrieved = raw_temporal::retrieve(&broker, &id, &grouped).await?;
    expect_that!(retrieved.body(), json_equals("$.speed.avg.north[0][0]", 10));
    expect_that!(retrieved.body(), json_absent("$.speed.avg['@none']"));
    Ok(())
}
