//! A temporal geo-query over a createdAt window answers from the instances written in it.

use andromeda_test_suite::{broker, identity_matcher::has_id, namespace::Namespace, nth::nth, outcome::Upserted, rectangle_polygon::rectangle_polygon};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        GeoProperty,
        NgsiLdMediaType,
        evolution::TemporalEntity,
        geometry::{Position, Shape},
    },
    query::{
        geoquery,
        temporal_query::{self, TemporalProperty},
    },
};

/// Pins: of two Vehicles each with one location instance observed at 2026-03-05T12:05, one inside a square 0.02
/// degree wide and one outside it, Query Temporal Evolution of Entities within the square with timerel after
/// 2000-01-01 on `createdAt` answers the first alone, as it does over the same window on `observedAt`: the instances the
/// geoquery is checked against are those within the window on the requested Temporal Property
/// Clause: 5.7.4.4, 4.10, 4.11
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9394_a_geo_query_over_a_created_at_window_answers_from_the_instances_written_in_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let inside_id = namespace.urn("Vehicle", "inside")?;
    let outside_id = namespace.urn("Vehicle", "outside")?;
    for (id, x, y) in [(&inside_id, 4.5, 52.5), (&outside_id, 4.6, 52.6)] {
        let evolution = TemporalEntity::builder()
            .id(id.clone())
            .entity_type(vehicle_type.clone())
            .geo_property(
                "location",
                GeoProperty::builder(Shape::Point(Position::try_new(x, y)?)).observed_at("2026-03-05T12:05:00Z".parse()?),
            )
            .build()?;
        broker.temporal().create_or_update(&evolution).send().await?.created()?;
    }
    for property in [TemporalProperty::CreatedAt, TemporalProperty::ObservedAt] {
        let page = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .temporal()
            .query(temporal_query::after("2000-01-01T00:00:00Z".parse()?).time_property(property))
            .geo_q(geoquery::within(rectangle_polygon(4.49, 52.49, 4.51, 52.51)?))
            .entity_type(&vehicle_type)
            .send()
            .await?;
        expect_that!(page.items(), len(eq(1)), "{property}");
        expect_that!(page.items(), nth(0, has_id(&inside_id)), "{property}");
    }
    Ok(())
}
