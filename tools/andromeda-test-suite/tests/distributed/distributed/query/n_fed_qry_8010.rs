//! A within query skips the source whose area misses it inside the box of the area.

use andromeda_test_suite::{broker, cleanup::Cleanup, context_source::ContextSource, namespace::Namespace, source_answer, source_request::SourceRequest};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Entity,
        geometry::{LinearRing, Polygon, Position, Shape},
    },
    query::geoquery,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: Query Entities on broker A by type within a square of half 0.001 degrees around (13.43, 52.53) over an
/// inclusive registration located over an L-shaped polygon whose box holds the square and whose area does not, the
/// source holding an Entity at (13.43, 52.53), answers no Entity and asks the source never
/// Clause: 5.7.2.4, 5.10.2.4, 4.3.6.1, 4.10
/// Recorded: clause 5.10.2.4 matches the geoquery against the registration location "if the location directly
/// matches or if the location possibly contains locations that would match the geoquery"; no location of the
/// L-shaped area lies within the square, though the box of the area covers it
#[gtest]
#[tokio::test]
async fn n_fed_qry_8010_a_within_query_skips_the_source_whose_area_misses_it_inside_the_box_of_the_area() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let registration_id = namespace.registration_id(1)?;
    let l_shape = Shape::Polygon(Polygon::try_new(vec![LinearRing::try_new(vec![
        Position::try_new(13.40, 52.50)?,
        Position::try_new(13.44, 52.50)?,
        Position::try_new(13.44, 52.51)?,
        Position::try_new(13.41, 52.51)?,
        Position::try_new(13.41, 52.54)?,
        Position::try_new(13.40, 52.54)?,
        Position::try_new(13.40, 52.50)?,
    ])?])?);
    let registration = CSourceRegistration::builder(source.endpoint("a")?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::QueryEntity])
        .location(l_shape)
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let vehicle = Entity::output_builder()
        .id(vehicle_id)
        .entity_type(vehicle_type.clone())
        .geo_property("location", Shape::Point(Position::try_new(13.43, 52.53)?))
        .build()?;
    source
        .answer(Method::GET, "/a/ngsi-ld/v1/entities", source_answer::entities(&[vehicle]))
        .await?;
    let page = broker
        .with_accept(Accept::any())
        .entities()
        .query()
        .geo_q(geoquery::within(Shape::Polygon(Polygon::try_new(vec![LinearRing::try_new(vec![
            Position::try_new(13.429, 52.529)?,
            Position::try_new(13.431, 52.529)?,
            Position::try_new(13.431, 52.531)?,
            Position::try_new(13.429, 52.531)?,
            Position::try_new(13.429, 52.529)?,
        ])?])?)))
        .entity_type(&vehicle_type)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(0)));
    let asked = source.received_matching(&SourceRequest::any_matching("/a/.*")).await?;
    expect_that!(asked, len(eq(0)));
    Ok(())
}
