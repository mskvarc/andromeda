//! A split temporal capture stores the locations its geoquery keeps of a merged entity, as the live query answers them.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    broker_role::BrokerRole,
    captured_rooms::capture,
    cleanup::Cleanup,
    evolution_matcher::has_evolution,
    identity_matcher::has_id,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
    peer_role::PeerRole,
    room_readings::Room,
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        DateTime,
        GeoProperty,
        evolution::TemporalEntity,
        geometry::{Position, Shape},
    },
    query::{EntitySplitting, geoquery, temporal_query::TemporalQuery},
    snapshot::QueryDocument,
};
use std::num::NonZeroU64;

/// Pins: a Snapshot on broker A whose one temporal query has `splitEntities` true and a near geoquery around Madrid, over
/// an inclusive registration of peer broker B, holds what the same query answers live: of a Room located in Madrid at
/// 08:00 and in Berlin at 09:00 at broker A, and in Madrid at 10:00 and in Berlin at 11:00 at broker B, the locations of
/// 08:00 and 10:00, and with `lastN` 1 the one of 10:00
/// Clause: 5.16.1.4, 5.7.4.4, 5.2.21, 4.10
/// Recorded: clause 5.7.4.4 checks the "geospatial restrictions [...] against the `GeoProperty` instances that are within
/// the interval" to select the Entity, and includes "only the Attribute instances (up to lastN) [...] which meet the
/// temporal, query and geoquery restrictions"
#[gtest]
#[tokio::test]
async fn n_snp_cre_9519_a_split_temporal_capture_stores_the_locations_its_geoquery_keeps() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room = Room::of(&namespace, 1)?;
    let madrid = Shape::Point(Position::try_new(-3.7038, 40.4168)?);
    let berlin = Shape::Point(Position::try_new(13.405, 52.52)?);
    let at = |hour: u32| format!("2026-11-06T{hour:02}:00:00Z").parse::<DateTime>();
    for (holder, hours) in [(&broker, [8, 9]), (&broker_b, [10, 11])] {
        let mut part = TemporalEntity::builder().id(room.id.clone()).entity_type(room.entity_type.clone());
        for (hour, place) in hours.into_iter().zip([&madrid, &berlin]) {
            part = part.geo_property("location", GeoProperty::builder(place.clone()).observed_at(at(hour)?));
        }
        holder.temporal().create_or_update(&part.build()?).send().await?.created()?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let last = window.clone().with_last_n(NonZeroU64::MIN);
    let reader = broker.with_accept(Accept::any());
    for (query, kept) in [(window.clone(), vec![8, 10]), (last, vec![10])] {
        let snapshot_id = capture(
            &broker,
            &namespace,
            [QueryDocument::temporal_builder(query.clone())
                .entities([room.entity_type.as_str()])
                .geo_q(geoquery::near_max(3000, madrid.clone()).build()?)
                .split_entities(EntitySplitting::Split)
                .build()?],
        )
        .await?;
        let live = reader
            .temporal()
            .query(query)
            .entity_type(&room.entity_type)
            .geo_q(geoquery::near_max(3000, madrid.clone()))
            .split_entities(EntitySplitting::Split)
            .send()
            .await?;
        let captured = reader
            .on_snapshot(&snapshot_id)
            .temporal()
            .query(window.clone())
            .entity_type(&room.entity_type)
            .send()
            .await?;
        for (answer, items) in [("live", live.items()), ("captured", captured.items())] {
            expect_that!(
                items,
                elements_are![all!(has_id(&room.id), has_evolution("location", len(eq(kept.len()))))],
                "{answer}"
            );
            for (index, hour) in kept.iter().enumerate() {
                let observed = any_attribute().observed_at(at(*hour)?);
                expect_that!(items, elements_are![has_evolution("location", nth(index, observed))], "{answer} at {hour}:00");
            }
        }
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
