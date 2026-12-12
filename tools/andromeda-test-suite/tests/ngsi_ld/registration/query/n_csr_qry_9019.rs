//! A registration query answers the geometries a retrieval answers, bbox and foreign members included.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    config::SuiteConfig,
    geometry_members::{bbox, foreign_member},
    identity_matcher::has_id,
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

/// Pins: Query Context Source Registrations by type answers a registration whose `location` and `observationSpace`
/// were written with a `bbox` and foreign members with the same `location` and `observationSpace` Retrieve Context
/// Source Registration answers, each holding the `bbox` and the foreign members it was written with
/// Clause: 4.6.4, 4.7.2, 5.2.9, 5.10.1, 5.10.2
#[gtest]
#[tokio::test]
async fn n_csr_qry_9019_a_registration_query_answers_the_geometries_a_retrieval_answers() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let registration_id = namespace.registration_id("queried")?;
    let depot_type = namespace.entity_type("Depot")?;
    let depot = Position::try_new(1.0, 2.0)?;
    let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
        .id(registration_id.clone())
        .information([RegistrationInfo::builder().entities([EntityInfo::new(depot_type.clone())]).build()?])
        .location(
            Geometry::from(Shape::Point(depot.clone()))
                .with_bbox(BoundingBox::try_new(depot.clone(), depot)?)?
                .with_foreign_member("title".parse()?, r#""depot""#.parse::<RawJson>()?),
        )
        .observation_space(
            Geometry::from(rectangle_polygon(0.0, 0.0, 4.0, 4.0)?)
                .with_bbox(BoundingBox::try_new(Position::try_new(0.0, 0.0)?, Position::try_new(4.0, 4.0)?)?)?
                .with_foreign_member("survey".parse()?, r#"{"year": 2024}"#.parse::<RawJson>()?),
        )
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .registrations()
        .retrieve(&registration_id)
        .send()
        .await?;
    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .registrations()
        .query()
        .entity_type(&depot_type)
        .send()
        .await?;
    expect_that!(page.items(), elements_are![has_id(&registration_id)]);
    let queried = page.items().first().or_fail()?;
    expect_that!(queried.location(), eq(retrieved.location()));
    expect_that!(queried.observation_space(), eq(retrieved.observation_space()));
    expect_that!(queried.location().and_then(bbox), some(elements_are![eq(&1.0), eq(&2.0), eq(&1.0), eq(&2.0)]));
    expect_that!(
        queried.location().and_then(|location| foreign_member(location, "title")),
        some(eq(&sonic_rs::json!("depot")))
    );
    expect_that!(
        queried.observation_space().and_then(bbox),
        some(elements_are![eq(&0.0), eq(&0.0), eq(&4.0), eq(&4.0)])
    );
    expect_that!(
        queried.observation_space().and_then(|space| foreign_member(space, "survey")),
        some(eq(&sonic_rs::json!({"year": 2024})))
    );
    broker.registrations().delete(&registration_id).send().await?;
    Ok(())
}
