//! A split filter reads the version of an instance that stands, whether this broker or a source has it.

use andromeda_test_suite::{
    body_json::json_count,
    broker::{self, BrokerClient},
    broker_role::BrokerRole,
    captured_rooms::capture_nothing,
    cleanup::Cleanup,
    listed_and_counted::queried_and_counted,
    namespace::Namespace,
    peer_role::PeerRole,
    raw_temporal,
    room_readings::{Room, WINDOW},
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{
        GeoProperty,
        InstanceId,
        Property,
        evolution::TemporalEntity,
        geometry::{Position, Shape},
    },
    query::{EntitySplitting, q, temporal_query::TemporalQuery},
    snapshot::QueryDocument,
};

/// Pins: broker A and broker B hold one temperature of a Room and one location of it under one `instanceId` each, one of
/// them as 9 at (9, 0), observed at 08:00, and the other as 1 at (1, 0), observed at 12:00, whichever of them has which.
/// Query Temporal Evolution under `splitEntities` with `q=temperature>5`, and with a geoquery near (9, 0), answers no Room,
/// as `temporalValues` and as `aggregatedValues`, and with `q=temperature<5` it lists and counts the 1. A Snapshot of the
/// query with `q=temperature>5` holds no Room
/// Clause: 5.7.4.4, 4.5.5.3, 5.16.1.4
/// Recorded: the filters apply "after the Entity information from different Context Sources and local information, if there
/// is any, has been aggregated", and the aggregated Entity has the version observed last
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7559_a_split_filter_reads_the_version_two_brokers_leave_standing() -> Result<()> {
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let holders: [(&BrokerClient, &BrokerClient); 2] = [(&broker, &broker_b), (&broker_b, &broker)];
    for (case, (earlier, later)) in ["the later at broker B", "the later at broker A"].into_iter().zip(holders) {
        let namespace = Namespace::fresh();
        let room = Room::of(&namespace, 1)?;
        let (temperature, location) = (
            namespace.urn_text("instance", 1).parse::<InstanceId>()?,
            namespace.urn_text("instance", 2).parse::<InstanceId>()?,
        );
        for (holder, value, hour) in [(earlier, 9_i64, 8), (later, 1, 12)] {
            let observed = format!("2026-11-06T{hour:02}:00:00Z");
            let point = Shape::Point(Position::try_new(if value == 9 { 9.0 } else { 1.0 }, 0.0)?);
            let evolution = TemporalEntity::builder()
                .id(room.id.clone())
                .entity_type(room.entity_type.clone())
                .identified("temperature", temperature.clone(), Property::builder(value).observed_at(observed.parse()?))
                .identified("location", location.clone(), GeoProperty::builder(point).observed_at(observed.parse()?))
                .build()?;
            holder.temporal().create_or_update(&evolution).send().await?;
        }
        broker
            .registrations()
            .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);

        let near = [
            ("georel", "near;maxDistance==1000"),
            ("geometry", "Point"),
            ("coordinates", "[9,0]"),
            ("geoproperty", "location"),
        ];
        let aggregated = [("format", "aggregatedValues"), ("aggrMethods", "totalCount")];
        for filter in [&[("q", "temperature>5")][..], &near] {
            for form in [&[("format", "temporalValues")][..], &aggregated] {
                let asking = [
                    WINDOW.as_slice(),
                    &[("type", room.entity_type.as_str()), ("splitEntities", "true")],
                    form,
                    filter,
                ]
                .concat();
                let answer = raw_temporal::query(&broker, &asking).await?;
                expect_that!(answer.body(), json_count("$", 0), "{case}: {asking:?}");
            }
        }
        let below = [WINDOW.as_slice(), &[("q", "temperature<5"), ("splitEntities", "true")]].concat();
        expect_that!(queried_and_counted(&broker, &room, &below).await?, elements_are![eq(&1)], "{case}");

        let split = QueryDocument::temporal_builder(TemporalQuery::after("2026-11-06T00:00:00Z".parse()?))
            .entities([room.entity_type.as_str()])
            .q(q::attr("temperature").gt(5).build()?)
            .split_entities(EntitySplitting::Split)
            .build()?;
        let snapshot_id = capture_nothing(&broker, &namespace, [split]).await?;
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
