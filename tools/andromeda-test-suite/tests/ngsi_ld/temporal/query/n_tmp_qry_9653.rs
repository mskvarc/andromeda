//! An entity whose geo property instances meet a q and a geoquery apart is answered by its id and type.

use andromeda_test_suite::{
    attribute_matcher::geo_property,
    broker,
    evolution_matcher::has_evolution,
    identity_matcher::has_id,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{
        GeoProperty,
        OneOrMany,
        evolution::{TemporalAttributeName, TemporalEntity},
        geometry::{Position, Shape},
    },
    query::{geoquery, q, temporal_query},
};

/// Pins: over Kiosk 1 with a location far from a reference Point whose origin is gps and one near it without an origin, and
/// Kiosk 2 with one near location whose origin is gps, Query Temporal Evolution of Entities near the reference with
/// q=location.origin=="gps" answers Kiosk 1 by its id and type and Kiosk 2 with its location, and counts 2, without attrs and
/// with attrs=location
/// Clause: 5.7.4.4, 4.9, 4.10
/// Recorded: "those geospatial restrictions shall be checked against the `GeoProperty` instances that are within the
/// interval", and the q against all the instances too, so each location of Kiosk 1 meets one of them and selects it, and
/// neither is an instance "which meet the temporal, query and geoquery restrictions"
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9653_an_entity_whose_locations_meet_q_and_the_geoquery_apart_is_answered_by_its_id_and_type() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let kiosk_type = namespace.entity_type("Kiosk")?;
    let ids = [namespace.urn("Kiosk", 1)?, namespace.urn("Kiosk", 2)?];
    let near = || -> Result<Shape> { Ok(Shape::Point(Position::try_new(-8.5, 41.2)?)) };
    let far = Shape::Point(Position::try_new(2.35, 42.22)?);
    let kiosk = |number: usize| TemporalEntity::builder().id(ids[number].clone()).entity_type(kiosk_type.clone());
    let (at_eight, at_nine) = ("2026-11-06T08:00:00Z".parse()?, "2026-11-06T09:00:00Z".parse()?);
    let apart = kiosk(0)
        .geo_property("location", GeoProperty::builder(far).observed_at(at_eight).property("origin", "gps"))
        .geo_property("location", GeoProperty::builder(near()?).observed_at(at_nine))
        .build()?;
    let together = kiosk(1)
        .geo_property("location", GeoProperty::builder(near()?).observed_at(at_eight).property("origin", "gps"))
        .build()?;
    for evolution in [&apart, &together] {
        broker.temporal().create_or_update(evolution).send().await?.created()?;
    }
    let location: TemporalAttributeName = "location".parse()?;
    for attrs in [None, Some(vec![location])] {
        let page = broker
            .with_accept(Accept::any())
            .temporal()
            .query(temporal_query::after("2026-11-06T00:00:00Z".parse()?))
            .entity_type(&kiosk_type)
            .q(q::attr("location").sub_attr("origin").eq("gps"))
            .geo_q(geoquery::near_max(2000, Shape::Point(Position::try_new(-8.503, 41.202)?)))
            .maybe_attrs(attrs.clone())
            .count(ResultsCount::Include)
            .send()
            .await?;
        expect_that!((page.items().len(), page.total()), eq((2, Some(2))), "{attrs:?}");
        let emptied = page.items().first().or_fail()?;
        expect_that!(
            (&emptied.id, &emptied.entity_type),
            eq((&ids[0], &OneOrMany::one(kiosk_type.clone()))),
            "{attrs:?}"
        );
        expect_that!(emptied.attributes.len(), eq(0), "{attrs:?}");
        expect_that!(page.items(), nth(1, has_id(&ids[1])), "{attrs:?}");
        expect_that!(
            page.items(),
            nth(1, has_evolution("location", all!(len(eq(1)), nth(0, geo_property().geometry(near()?))))),
            "{attrs:?}"
        );
    }
    Ok(())
}
