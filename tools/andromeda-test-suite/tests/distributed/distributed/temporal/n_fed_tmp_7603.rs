//! A split aggregate counts the instances the listing keeps, whatever the filter reads of them.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    listed_and_counted::queried_and_counted,
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::{Room, WINDOW},
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use ngsi_ld::model::{
    DateTime,
    GeoProperty,
    LanguageMap,
    LanguageProperty,
    Property,
    evolution::TemporalEntity,
    geometry::{Position, Shape},
};

/// `hour` o'clock of the day the Room is read over.
fn at(hour: u32) -> Result<DateTime> {
    Ok(format!("2026-11-06T{hour:02}:00:00Z").parse()?)
}

/// Pins: broker A holds the temperatures 1 of 08:00 with the accuracy 2 and 2 of 09:00 with the accuracy 9 of a Room, a
/// humidity 40 and a location, and broker B the 3 of 10:00 with the accuracy 9, the 4 of 11:00 with the accuracy 2 and an
/// `expiresAt`, and a label. Under `splitEntities` a Query Temporal Evolution whose `q` reads the accuracy, the
/// `expiresAt`, the `observedAt`, the label in a language or the humidity, in alternatives and conjunctions and beside a
/// geoquery, lists the temperatures that meet it, and counts and compares the same ones as `aggregatedValues`
/// Clause: 5.7.4.4, 4.5.19, 4.9, 4.10
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7603_a_split_aggregate_counts_the_instances_a_filter_on_their_members_keeps() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room = Room::of(&namespace, 1)?;
    let temperature = |value: i64, accuracy: i64, hour| -> Result<_> { Ok(Property::builder(value).property("accuracy", accuracy).observed_at(at(hour)?)) };
    let evolution = || TemporalEntity::builder().id(room.id.clone()).entity_type(room.entity_type.clone());
    let here = evolution()
        .property("temperature", temperature(1, 2, 8)?)
        .property("temperature", temperature(2, 9, 9)?)
        .property("humidity", Property::builder(40).observed_at(at(9)?))
        .geo_property(
            "location",
            GeoProperty::builder(Shape::Point(Position::try_new(4.5, 52.5)?)).observed_at(at(8)?),
        )
        .build()?;
    let there = evolution()
        .property("temperature", temperature(3, 9, 10)?)
        .property("temperature", temperature(4, 2, 11)?.expires_at("2099-01-01T00:00:00Z".parse()?))
        .language_property(
            "label",
            LanguageProperty::builder(LanguageMap::try_from_pairs([("en", "hi"), ("nl", "hoi")])?).observed_at(at(10)?),
        )
        .build()?;
    broker.temporal().create_or_update(&here).send().await?;
    broker_b.temporal().create_or_update(&there).send().await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);

    let near = [("georel", "near;maxDistance==2000"), ("geometry", "Point"), ("coordinates", "[4.5,52.5]")];
    for (filter, beside, listed) in [
        ("temperature.accuracy>5", &[][..], &[2, 3][..]),
        ("temperature.expiresAt", &[], &[4]),
        ("temperature.observedAt>2026-11-06T09:30:00Z", &[], &[3, 4]),
        ("temperature<3|temperature.accuracy==9", &[], &[1, 2, 3]),
        ("temperature.accuracy>5;label[en]==\"hi\"", &[], &[2, 3]),
        ("temperature.accuracy>5;label[en]==\"bye\"", &[], &[]),
        ("temperature.accuracy>5|label[nl]==\"hoi\"", &[], &[1, 2, 3, 4]),
        ("(temperature.accuracy>5;humidity<50)|temperature==1", &[], &[1, 2, 3]),
        ("(temperature.accuracy>5;humidity>50)|temperature==1", &[], &[1]),
        ("temperature.accuracy>5", &near, &[2, 3]),
    ] {
        let parameters = [WINDOW.as_slice(), &[("q", filter), ("splitEntities", "true")], beside].concat();
        expect_that!(queried_and_counted(&broker, &room, &parameters).await?, eq(listed), "{filter} {beside:?}");
    }
    Ok(())
}
