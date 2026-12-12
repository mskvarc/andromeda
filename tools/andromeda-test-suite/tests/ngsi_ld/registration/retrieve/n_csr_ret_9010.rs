//! A registration's geometries read back with their bbox and foreign members.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    config::SuiteConfig,
    geometry_matcher::geometry,
    geometry_members::{bbox, foreign_member},
    namespace::Namespace,
    rectangle_polygon::rectangle_polygon,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        NgsiLdMediaType,
        RawJson,
        geometry::{BoundingBox, Geometry, Position, Shape},
    },
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
};

/// Pins: Create Context Source Registration with a `location` Point carrying a `bbox` and the foreign member
/// `title`, an `observationSpace` Polygon carrying a `bbox` and the foreign member `survey` holding an object, and an
/// `operationSpace` Point carrying the foreign member `rank` alone, and Retrieve Context Source Registration answers
/// each geometry with the `bbox` and the foreign members it was written with
/// Clause: 4.6.4, 4.7.2, 5.2.9, 5.10.1
/// Recorded: Table 5.2.9-1 types the three members as a `GeoJSON` Geometry as mandated by clause 4.7, which accepts a
/// geometry meeting IETF RFC 7946, and RFC 7946 gives a geometry a `bbox` (section 5) and allows foreign members
/// (section 6.1)
#[gtest]
#[tokio::test]
async fn n_csr_ret_9010_a_registrations_geometries_read_back_with_their_bbox_and_foreign_members() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let registration_id = namespace.registration_id("depot")?;
    let depot_type = namespace.entity_type("Depot")?;
    let depot = Position::try_new(1.0, 2.0)?;
    let location = Geometry::from(Shape::Point(depot.clone()))
        .with_bbox(BoundingBox::try_new(depot.clone(), depot)?)?
        .with_foreign_member("title".parse()?, r#""depot""#.parse::<RawJson>()?);
    let observation_space = Geometry::from(rectangle_polygon(0.0, 0.0, 4.0, 4.0)?)
        .with_bbox(BoundingBox::try_new(Position::try_new(0.0, 0.0)?, Position::try_new(4.0, 4.0)?)?)?
        .with_foreign_member("survey".parse()?, r#"{"year": 2024, "marks": [1, 2]}"#.parse::<RawJson>()?);
    let operation_space = Geometry::from(Shape::Point(Position::try_new(3.0, 3.0)?)).with_foreign_member("rank".parse()?, "7".parse::<RawJson>()?);
    let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
        .id(registration_id.clone())
        .information([RegistrationInfo::builder().entities([EntityInfo::new(depot_type)]).build()?])
        .location(location)
        .observation_space(observation_space)
        .operation_space(operation_space)
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .registrations()
        .retrieve(&registration_id)
        .send()
        .await?;
    let location = retrieved.location();
    expect_that!(location, some(geometry().of_type("Point")));
    expect_that!(location.and_then(bbox), some(elements_are![eq(&1.0), eq(&2.0), eq(&1.0), eq(&2.0)]));
    expect_that!(
        location.and_then(|location| foreign_member(location, "title")),
        some(eq(&sonic_rs::json!("depot")))
    );
    let observation_space = retrieved.observation_space();
    expect_that!(observation_space, some(geometry().of_type("Polygon").length([0], 5)));
    expect_that!(observation_space.and_then(bbox), some(elements_are![eq(&0.0), eq(&0.0), eq(&4.0), eq(&4.0)]));
    expect_that!(
        observation_space.and_then(|space| foreign_member(space, "survey")),
        some(eq(&sonic_rs::json!({"year": 2024, "marks": [1, 2]})))
    );
    let operation_space = retrieved.operation_space();
    expect_that!(operation_space, some(geometry().of_type("Point")));
    expect_that!(operation_space.and_then(bbox), none());
    expect_that!(operation_space.and_then(|space| foreign_member(space, "rank")), some(eq(&sonic_rs::json!(7))));
    broker.registrations().delete(&registration_id).send().await?;
    Ok(())
}
