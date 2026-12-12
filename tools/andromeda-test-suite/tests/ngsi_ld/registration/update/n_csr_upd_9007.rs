//! An update replacing a registration geometry answers the new geometry's bbox and foreign members.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    config::SuiteConfig,
    geometry_matcher::geometry,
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
        Value,
        geometry::{BoundingBox, Geometry, Position, Shape},
    },
    registration::{CSourceRegistration, EntityInfo, RegistrationFragment, RegistrationInfo},
};

/// A Point at `[longitude, latitude]` whose `bbox` is the point itself and whose foreign member `name` holds `value`.
fn boxed_point(longitude: f64, latitude: f64, name: &str, value: &str) -> Result<Geometry> {
    let corner = Position::try_new(longitude, latitude)?;
    Ok(Geometry::from(Shape::Point(corner.clone()))
        .with_bbox(BoundingBox::try_new(corner.clone(), corner)?)?
        .with_foreign_member(name.parse()?, value.parse::<RawJson>()?))
}

/// Pins: Update Context Source Registration replacing a `location` written with a `bbox` and the foreign member
/// `depotCode` by a Point at `[1.5, 2.5]` with its own `bbox` and the foreign member `title` answers 204, and Retrieve
/// Context Source Registration answers the new Point with its `bbox`, its `title` and no `depotCode`
/// Clause: 4.6.4, 4.7.2, 5.2.9, 5.9.3
/// Recorded: clause 5.9.3 replaces a member the fragment holds, so the new geometry carries only the members IETF RFC
/// 7946 sections 5 and 6.1 gave it
#[gtest]
#[tokio::test]
async fn n_csr_upd_9007_an_update_replacing_a_registration_geometry_answers_its_bbox_and_foreign_members() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let registration_id = namespace.registration_id("moved")?;
    let depot_type = namespace.entity_type("Depot")?;
    let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
        .id(registration_id.clone())
        .information([RegistrationInfo::builder().entities([EntityInfo::new(depot_type)]).build()?])
        .location(boxed_point(0.0, 0.0, "depotCode", r#""D-7""#)?)
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let fragment = RegistrationFragment::builder().location(boxed_point(1.5, 2.5, "title", r#""yard""#)?).build()?;
    let answer = broker.with_responses().registrations().update(&registration_id, &fragment).send().await;
    expect_that!(&answer, answered(StatusCode::NO_CONTENT));
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .registrations()
        .retrieve(&registration_id)
        .send()
        .await?;
    let location = retrieved.location();
    expect_that!(
        location,
        some(
            geometry()
                .of_type("Point")
                .ordinate([0], Value::Number("1.5".parse()?))
                .ordinate([1], Value::Number("2.5".parse()?))
        )
    );
    expect_that!(location.and_then(bbox), some(elements_are![eq(&1.5), eq(&2.5), eq(&1.5), eq(&2.5)]));
    expect_that!(
        location.and_then(|location| foreign_member(location, "title")),
        some(eq(&sonic_rs::json!("yard")))
    );
    expect_that!(location.and_then(|location| foreign_member(location, "depotCode")), none());
    broker.registrations().delete(&registration_id).send().await?;
    Ok(())
}
