//! A split query puts an Entity together from the parts of the types it names.

use andromeda_test_suite::{
    body_json::{json_absent, json_count, json_equals},
    broker,
    broker_role::BrokerRole,
    captured_rooms::{capture, capture_nothing},
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    raw_temporal,
    room_readings::WINDOW,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{
        GeoProperty,
        InstanceId,
        Property,
        Scope,
        evolution::{ScopeInstance, TemporalEntity},
        geometry::{Position, Shape},
    },
    query::{EntitySplitting, q, temporal_query::TemporalQuery},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
    snapshot::QueryDocument,
};

/// Pins: broker A holds a Vehicle as a Bus, with the level 10, the location (9, 0) and the Scope /depot, and broker B the
/// same Vehicle as a Car, with the speed 1, a later version of which is the speed 50 of the Bus. Query Temporal Evolution for the Cars under `splitEntities` with `q=level>5`,
/// with a geoquery near (9, 0) and with `scopeQ=/depot`, before and after the Scope was set, answers no Vehicle, as
/// `temporalValues` and as `aggregatedValues`, and with `q=speed<5` it answers the speed alone. For the Cars and the
/// Buses, `q=level>5` answers both Attributes. A Snapshot of the query for the Cars with `q=level>5` holds no Vehicle, and
/// one for both types holds it
/// Clause: 5.7.4.4, 4.16, 5.16.1.4
/// Recorded: the local part of a split query is "all the Entities found locally, that meet all of the following
/// conditions", the match of the Entity Types among them, and the filters apply to the Entities put together from such parts
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7622_a_part_of_another_type_decides_no_split_filter() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let id = namespace.urn("Vehicle", 1)?;
    let (car, bus) = (namespace.entity_type("Car")?, namespace.entity_type("Bus")?);
    let at = |hour: u32| format!("2026-11-06T{hour:02}:00:00Z").parse();
    let speed = namespace.urn_text("instance", 1).parse::<InstanceId>()?;
    let place = Shape::Point(Position::try_new(9.0, 0.0)?);
    let of_a_bus = TemporalEntity::builder()
        .id(id.clone())
        .entity_type(bus.clone())
        .property("level", Property::builder(10).observed_at(at(8)?))
        .geo_property("location", GeoProperty::builder(place).observed_at(at(8)?))
        .identified("speed", speed.clone(), Property::builder(50).observed_at(at(12)?))
        .scope(ScopeInstance::new("/depot".parse::<Scope>()?).with_observed_at(at(6)?))
        .build()?;
    let of_a_car = TemporalEntity::builder()
        .id(id.clone())
        .entity_type(car.clone())
        .identified("speed", speed, Property::builder(1).observed_at(at(9)?))
        .build()?;
    broker.temporal().create_or_update(&of_a_bus).send().await?;
    broker_b.temporal().create_or_update(&of_a_car).send().await?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(namespace.registration_id(1)?)
        .information([RegistrationInfo::builder().entities([EntityInfo::new(car.clone())]).build()?])
        .operations([DistributedOperation::QueryTemporal, DistributedOperation::RetrieveTemporal])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);

    let near = [
        ("georel", "near;maxDistance==1000"),
        ("geometry", "Point"),
        ("coordinates", "[9,0]"),
        ("geoproperty", "location"),
    ];
    let past_the_scope = [("timerel", "after"), ("timeAt", "2026-11-06T07:00:00Z")];
    let listed = [("format", "temporalValues")];
    let counted = [("format", "aggregatedValues"), ("aggrMethods", "totalCount")];
    let of_the_cars = [("type", car.as_str()), ("splitEntities", "true")];
    for (window, filter) in [
        (&WINDOW, &[("q", "level>5")][..]),
        (&WINDOW, &near),
        (&WINDOW, &[("scopeQ", "/depot")]),
        (&past_the_scope, &[("scopeQ", "/depot")]),
    ] {
        for form in [&listed[..], &counted] {
            let asking = [window.as_slice(), &of_the_cars, form, filter].concat();
            let answer = raw_temporal::query(&broker, &asking).await?;
            expect_that!(answer.body(), json_count("$", 0), "{asking:?}");
        }
    }
    for (form, member) in [(&listed[..], "values"), (&counted, "totalCount")] {
        let slow = [WINDOW.as_slice(), &of_the_cars, form, &[("q", "speed<5")]].concat();
        let answer = raw_temporal::query(&broker, &slow).await?;
        expect_that!(answer.body(), json_equals(&format!("$[0].speed.{member}[0][0]"), 1), "{form:?}");
        expect_that!(answer.body(), json_absent("$[0].level"), "{form:?}");

        let both = format!("{car},{bus}");
        let of_both = [("type", both.as_str()), ("splitEntities", "true"), ("q", "level>5")];
        let answer = raw_temporal::query(&broker, &[WINDOW.as_slice(), &of_both, form].concat()).await?;
        expect_that!(answer.body(), json_count("$", 1), "{form:?}");
        expect_that!(answer.body(), json_count(&format!("$[0].level.{member}"), 1), "{form:?}");
        expect_that!(answer.body(), json_count(&format!("$[0].speed.{member}"), 1), "{form:?}");
    }

    let window = || -> Result<TemporalQuery> { Ok(TemporalQuery::after("2026-11-06T00:00:00Z".parse()?)) };
    let past_five = QueryDocument::temporal_builder(window()?)
        .entities([car.as_str()])
        .q(q::attr("level").gt(5).build()?)
        .split_entities(EntitySplitting::Split)
        .build()?;
    let nothing = capture_nothing(&broker, &namespace, [past_five]).await?;
    broker.snapshots().delete(&nothing).send().await?;
    let of_both = QueryDocument::temporal_builder(window()?)
        .entities([car.as_str(), bus.as_str()])
        .q(q::attr("level").gt(5).build()?)
        .split_entities(EntitySplitting::Split)
        .build()?;
    let held = capture(&broker, &namespace, [of_both]).await?;
    broker.snapshots().delete(&held).send().await?;
    Ok(())
}
