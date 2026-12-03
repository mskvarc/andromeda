//! A registration's geometries are read in the three spellings of their type.

use andromeda_test_suite::{
    broker,
    config::SuiteConfig,
    core_context::core_entry,
    geometry_matcher::{GeometryMatcher, geometry},
    namespace::Namespace,
    problem::answered,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{ContextDelivery, UncheckedDocument, headers::Accept, operation::RegisterContextSource},
    model::{Context, ContextEntry, InlineContext, NgsiLdMediaType, RawJson, Value},
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
};

/// A Point at `[longitude, latitude]`.
fn point(longitude: &str, latitude: &str) -> Result<GeometryMatcher> {
    Ok(geometry()
        .of_type("Point")
        .ordinate([0], Value::Number(longitude.parse()?))
        .ordinate([1], Value::Number(latitude.parse()?)))
}

/// Pins: Create Context Source Registration as application/ld+json under a body @context aliasing `@type` as `tps`,
/// with `location` writing its type as `@type`, `observationSpace` as `type` and `operationSpace` as `tps`, answers 201,
/// and Retrieve Context Source Registration answers the three geometries as written, each with its type under `type`
/// and with neither `@type` nor `tps` in the answer
/// Clause: 4.4, 4.7.1, 5.2.9, 5.5.7, 5.9.2
#[gtest]
#[tokio::test]
async fn n_csr_cre_9009_a_registrations_geometries_are_read_in_the_three_spellings_of_their_type() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let aliasing = broker
        .with_context(Context::Multiple(vec![
            ContextEntry::Inline(r#"{"tps": "@type"}"#.parse::<InlineContext>()?),
            core_entry()?,
        ]))?
        .with_context_delivery(ContextDelivery::LdJsonBody);
    let registration_id = namespace.registration_id("geometries")?;
    let probe_type = namespace.entity_type("GeometryProbe")?;
    let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
        .id(registration_id.clone())
        .information([RegistrationInfo::builder().entities([EntityInfo::new(probe_type)]).build()?])
        .build()?;
    // The registration model writes a geometry's type as `type` only, so the three members are written as text.
    let location: RawJson = r#"{"@type": "Point", "coordinates": [1.5, 2.5]}"#.parse()?;
    let observation_space: RawJson = r#"{"type": "Polygon", "coordinates": [[[0, 0], [4, 0], [4, 4], [0, 4], [0, 0]]]}"#.parse()?;
    let operation_space: RawJson = r#"{"tps": "Point", "coordinates": [3.5, 4.5]}"#.parse()?;
    let document = UncheckedDocument::try_from(registration.render())?
        .set_member("location", &location)
        .set_member("observationSpace", &observation_space)
        .set_member("operationSpace", &operation_space);
    let request = aliasing.unchecked(&RegisterContextSource { registration: &registration })?.document(&document);
    expect_that!(&aliasing.send_unchecked(request).await, answered(StatusCode::CREATED));
    let received = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .registrations()
        .retrieve(&registration_id)
        .send()
        .await?;
    let retrieved = &received.outcome;
    expect_that!(retrieved.location(), some(point("1.5", "2.5")?));
    expect_that!(retrieved.observation_space(), some(geometry().of_type("Polygon").length([0], 5)));
    expect_that!(retrieved.operation_space(), some(point("3.5", "4.5")?));
    let text = String::from_utf8_lossy(&received.body);
    expect_that!(text, not(contains_substring(r#""@type""#)));
    expect_that!(text, not(contains_substring(r#""tps""#)));
    broker.registrations().delete(&registration_id).send().await?;
    Ok(())
}
