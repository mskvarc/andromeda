//! A reference ring closing on a negative zero is closed on every query.

use andromeda_test_suite::{
    broker,
    config::SuiteConfig,
    identity_matcher::has_id,
    namespace::Namespace,
    negative_zero_ring::negative_zero_square,
    nth::nth,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Entity,
        GeoProperty,
        NgsiLdMediaType,
        geometry::{Position, Shape},
    },
    query::{geoquery, temporal_query},
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
};

/// Pins: with a `RingPoint` Entity located at `[5,5]` and observed at 2020-10-01T12:00:00Z, and a Context Source
/// Registration of `RingSource` Entities located at `[5,5]`, Query Entities, Query Temporal Evolution after
/// 2020-01-01T00:00:00Z and Query Context Source Registrations, each within the Polygon whose ring opens on `[0,0]` and
/// closes on `[-0,0.0]`, each answer 200 with that one Entity or Registration
/// Clause: 4.7.1, 4.10, 5.7.2, 5.7.4, 5.10.2
/// Recorded: IETF RFC 7946 section 3.1.6 requires the first and last positions of a linear ring to contain identical
/// values and only recommends an identical representation; `-0` and `0` are one value, so the reference ring is closed
#[gtest]
#[tokio::test]
async fn n_qry_geo_9119_a_reference_ring_closing_on_a_negative_zero_is_closed_on_every_query() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let ring_point_id = namespace.urn("RingPoint", 1)?;
    let ring_point_type = namespace.entity_type("RingPoint")?;
    let ring_source_type = namespace.entity_type("RingSource")?;
    let registration_id = namespace.registration_id("negative-zero")?;
    let ring_point = Entity::builder()
        .id(ring_point_id.clone())
        .entity_type(ring_point_type.clone())
        .geo_property(
            "location",
            GeoProperty::builder(Shape::Point(Position::try_new(5.0, 5.0)?)).observed_at("2020-10-01T12:00:00Z".parse()?),
        )
        .build()?;
    broker.entities().create(&ring_point).send().await?.done()?;
    let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
        .id(registration_id.clone())
        .information([RegistrationInfo::builder().entities([EntityInfo::new(ring_source_type.clone())]).build()?])
        .location(Shape::Point(Position::try_new(5.0, 5.0)?))
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .geo_q(geoquery::within(negative_zero_square()?))
        .entity_type(&ring_point_type)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(1)));
    expect_that!(page.items(), nth(0, has_id(&ring_point_id)));
    let page_2 = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(temporal_query::after("2020-01-01T00:00:00Z".parse()?))
        .geo_q(geoquery::within(negative_zero_square()?))
        .entity_type(&ring_point_type)
        .send()
        .await?;
    expect_that!(page_2.items(), len(eq(1)));
    expect_that!(page_2.items(), nth(0, has_id(&ring_point_id)));
    let page_3 = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .registrations()
        .query()
        .geo_q(geoquery::within(negative_zero_square()?))
        .entity_type(&ring_source_type)
        .send()
        .await?;
    expect_that!(page_3.items(), len(eq(1)));
    expect_that!(page_3.items(), nth(0, has_id(&registration_id)));
    broker.registrations().delete(&registration_id).send().await?;
    Ok(())
}
