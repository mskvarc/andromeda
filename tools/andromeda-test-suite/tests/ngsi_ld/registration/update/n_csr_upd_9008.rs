//! An update leaving a registration's geometries alone keeps their bbox and foreign members.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    config::SuiteConfig,
    geometry_members::{bbox, foreign_member},
    namespace::Namespace,
    problem::answered,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        NgsiLdMediaType,
        RawJson,
        geometry::{BoundingBox, Geometry, Position, Shape},
    },
    registration::{CSourceRegistration, EntityInfo, RegistrationFragment, RegistrationInfo},
};

/// Pins: Update Context Source Registration with a fragment holding only `description`, of a registration whose
/// `location` and `operationSpace` were written with a `bbox` and a foreign member each, answers 204, and Retrieve
/// Context Source Registration answers both geometries with the `bbox` and the foreign member they were written with
/// Clause: 4.6.4, 4.7.2, 5.2.9, 5.9.3
/// Recorded: clause 5.9.3 leaves every member the fragment does not hold as it was
#[gtest]
#[tokio::test]
async fn n_csr_upd_9008_an_update_leaving_the_geometries_alone_keeps_their_bbox_and_foreign_members() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let registration_id = namespace.registration_id("described")?;
    let depot_type = namespace.entity_type("Depot")?;
    let depot = Position::try_new(1.0, 2.0)?;
    let yard = Position::try_new(3.0, 4.0)?;
    let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
        .id(registration_id.clone())
        .information([RegistrationInfo::builder().entities([EntityInfo::new(depot_type)]).build()?])
        .location(
            Geometry::from(Shape::Point(depot.clone()))
                .with_bbox(BoundingBox::try_new(depot.clone(), depot)?)?
                .with_foreign_member("title".parse()?, r#""depot""#.parse::<RawJson>()?),
        )
        .operation_space(
            Geometry::from(Shape::Point(yard.clone()))
                .with_bbox(BoundingBox::try_new(yard.clone(), yard)?)?
                .with_foreign_member("rank".parse()?, "7".parse::<RawJson>()?),
        )
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let fragment = RegistrationFragment::builder().description("the depot and its yard").build()?;
    let answer = broker.with_responses().registrations().update(&registration_id, &fragment).send().await;
    expect_that!(&answer, answered(StatusCode::NO_CONTENT));
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .registrations()
        .retrieve(&registration_id)
        .send()
        .await?;
    expect_that!(retrieved.description(), some(eq("the depot and its yard")));
    let location = retrieved.location();
    expect_that!(location.and_then(bbox), some(elements_are![eq(&1.0), eq(&2.0), eq(&1.0), eq(&2.0)]));
    expect_that!(
        location.and_then(|location| foreign_member(location, "title")),
        some(eq(&sonic_rs::json!("depot")))
    );
    let operation_space = retrieved.operation_space();
    expect_that!(operation_space.and_then(bbox), some(elements_are![eq(&3.0), eq(&4.0), eq(&3.0), eq(&4.0)]));
    expect_that!(operation_space.and_then(|space| foreign_member(space, "rank")), some(eq(&sonic_rs::json!(7))));
    broker.registrations().delete(&registration_id).send().await?;
    Ok(())
}
