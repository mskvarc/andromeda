//! Query Temporal Evolution answers a recorded geometry with its id.

use andromeda_test_suite::{attribute_matcher::geo_property, broker, evolution_matcher::has_evolution, namespace::Namespace, outcome::Upserted};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        GeoProperty,
        NgsiLdMediaType,
        RawJson,
        evolution::TemporalEntity,
        geometry::{Geometry, Position, Shape},
    },
    query::temporal_query,
};

/// Pins: Create or Update Temporal Evolution of a Kiosk whose one `location` instance, observed in 2020, is the Point
/// 1.5, 2.5 written with the member `id` holding a Geometry URN, and Query Temporal Evolution of Entities of type Kiosk
/// after 2019 answers the Kiosk with that one instance, the Point with that `id`
/// Clause: 4.4, 4.6.4, 4.5.6, 5.7.4
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9404_query_temporal_evolution_answers_a_recorded_geometry_with_its_id() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let kiosk_type = namespace.entity_type("Kiosk")?;
    let kiosk_id = namespace.urn("Kiosk", "geometry-id")?;
    let geometry_id = namespace.urn("Geometry", "depot")?;
    let depot = Geometry::from(Shape::Point(Position::try_new(1.5, 2.5)?))
        .with_foreign_member("id".parse()?, sonic_rs::to_string(geometry_id.as_str())?.parse::<RawJson>()?);
    let evolution = TemporalEntity::builder()
        .id(kiosk_id.clone())
        .entity_type(kiosk_type.clone())
        .geo_property("location", GeoProperty::builder(depot.clone()).observed_at("2020-01-01T12:00:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&evolution).send().await?.created()?;
    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(temporal_query::after("2019-01-01T00:00:00Z".parse()?))
        .entity_type(&kiosk_type)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(1)));
    let kiosk = page.items().first().or_fail()?;
    expect_that!(kiosk.id.to_string(), eq(&kiosk_id.to_string()));
    expect_that!(kiosk, has_evolution("location", all!(len(eq(1)), each(geo_property().geometry(depot)))));
    Ok(())
}
