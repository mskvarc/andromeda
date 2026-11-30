//! A late observation answers the window it was observed in.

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
    query::{geoquery, temporal_query},
};

/// Pins: a Vehicle created outside a square 0.02 degree wide observed at 2026-03-10T12:00, then given a location
/// inside the square observed a day earlier at 2026-03-09T12:05 through Add Attributes to Temporal Evolution, answers
/// a temporal geoquery within the square between 2026-03-09T12:00 and 13:00, and not one between 2026-03-10T11:30
/// and 12:30: an instance is in a window by the instant its Temporal Property records, whenever it was written
/// Clause: 5.7.4.4, 4.10, 4.11, 5.6.12
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9391_a_late_observation_answers_the_window_it_was_observed_in() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle_id = namespace.urn("Vehicle", "late")?;
    let created = TemporalEntity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .geo_property(
            "location",
            GeoProperty::builder(Shape::Point(Position::try_new(4.6, 52.6)?)).observed_at("2026-03-10T12:00:00Z".parse()?),
        )
        .build()?;
    broker.temporal().create_or_update(&created).send().await?.created()?;
    let late = TemporalEntity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .geo_property(
            "location",
            GeoProperty::builder(Shape::Point(Position::try_new(4.5, 52.5)?)).observed_at("2026-03-09T12:05:00Z".parse()?),
        )
        .build()?;
    broker.temporal().add_attributes(&vehicle_id, &late.attributes).send().await?;
    let zone = || rectangle_polygon(4.49, 52.49, 4.51, 52.51);
    let a_day_back = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(temporal_query::between("2026-03-09T12:00:00Z".parse()?, "2026-03-09T13:00:00Z".parse()?))
        .geo_q(geoquery::within(zone()?))
        .entity_type(&vehicle_type)
        .send()
        .await?;
    expect_that!(a_day_back.items(), len(eq(1)));
    expect_that!(a_day_back.items(), nth(0, has_id(&vehicle_id)));
    let written_window = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(temporal_query::between("2026-03-10T11:30:00Z".parse()?, "2026-03-10T12:30:00Z".parse()?))
        .geo_q(geoquery::within(zone()?))
        .entity_type(&vehicle_type)
        .send()
        .await?;
    expect_that!(written_window.items(), len(eq(0)));
    Ok(())
}
