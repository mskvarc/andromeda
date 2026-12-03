//! An update reads a registration geometry's type written at type.

use andromeda_test_suite::{broker, config::SuiteConfig, geometry_matcher::geometry, namespace::Namespace, problem::answered, written_json::json_request_to};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::headers::Accept,
    model::{
        NgsiLdMediaType,
        Value,
        geometry::{Position, Shape},
    },
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
};

/// Pins: Update Context Source Registration with the fragment `{"location": {"@type": "Point", ...}}` under the Core
/// @context answers 204, and Retrieve Context Source Registration answers `location` as the Point written with its
/// type under `type` and no `@type` in the answer
/// Clause: 4.4, 4.7.1, 5.2.9, 5.9.3
#[gtest]
#[tokio::test]
async fn n_csr_upd_9005_an_update_reads_a_registration_geometrys_type_written_at_type() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let registration_id = namespace.registration_id("moved")?;
    let probe_type = namespace.entity_type("GeometryProbe")?;
    let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
        .id(registration_id.clone())
        .information([RegistrationInfo::builder().entities([EntityInfo::new(probe_type)]).build()?])
        .location(Shape::Point(Position::try_new(0.0, 0.0)?))
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // The registration fragment model writes a geometry's type as `type` only, so the fragment is sent as written.
    let request = json_request_to(
        &broker,
        Method::PATCH,
        &format!("csourceRegistrations/{registration_id}"),
        r#"{"location": {"@type": "Point", "coordinates": [1.5, 2.5]}}"#,
    )?;
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::NO_CONTENT));
    let received = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .registrations()
        .retrieve(&registration_id)
        .send()
        .await?;
    expect_that!(
        received.outcome.location(),
        some(
            geometry()
                .of_type("Point")
                .ordinate([0], Value::Number("1.5".parse()?))
                .ordinate([1], Value::Number("2.5".parse()?))
        )
    );
    expect_that!(String::from_utf8_lossy(&received.body), not(contains_substring(r#""@type""#)));
    broker.registrations().delete(&registration_id).send().await?;
    Ok(())
}
