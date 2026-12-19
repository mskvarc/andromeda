//! A registration geometry holding another JSON-LD keyword is refused.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    config::SuiteConfig,
    namespace::Namespace,
    problem::{answered, problem},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::RegisterContextSource},
    model::{ErrorType, NgsiLdMediaType, RawJson},
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
};

/// The detail of the refusal of a registration `location` holding the keyword `@index`.
const INDEX_KEYWORD: &str = "the request body member 'location' does not decode: the geometry holds the JSON-LD keyword '@index'; a geometry holds GeoJSON members alone, of which 'type' and 'id' may also be written '@type' and '@id'";

/// Pins: Create Context Source Registration under the Core @context whose `location` holds `@index` beside a valid
/// Point answers 400 `BadRequestData` naming `location` and the keyword, and creates nothing, as a `GeoProperty` value
/// holding the keyword is refused
/// Clause: 4.4, 4.7.1, 5.2.9, 5.5.4, 5.9.2
/// Recorded: an object holding `@value` is a value object (JSON-LD 1.1 section 9.5), read as the string a geometry may
/// be written as, so `@index` is the keyword that shows a geometry holding one
#[gtest]
#[tokio::test]
async fn n_csr_cre_9011_a_registration_geometry_holding_another_json_ld_keyword_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let registration_id = namespace.registration_id("keyword")?;
    let probe_type = namespace.entity_type("GeometryProbe")?;
    let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
        .id(registration_id.clone())
        .information([RegistrationInfo::builder().entities([EntityInfo::new(probe_type)]).build()?])
        .build()?;
    // The registration model holds a geometry as a geometry, so a geometry holding a keyword is written as text.
    let location: RawJson = r#"{"type": "Point", "coordinates": [1.5, 2.5], "@index": "a"}"#.parse()?;
    let document = UncheckedDocument::try_from(registration.render())?.set_member("location", &location);
    let request = broker
        .unchecked(&RegisterContextSource::builder().registration(&registration).build())?
        .document(&document);
    let answer = broker.send_unchecked(request).await;
    // A registration the broker wrongly creates is deleted when the test ends: a forward to one left behind fails at
    // its endpoint, and the cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail(INDEX_KEYWORD));
    let missing = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .registrations()
        .retrieve(&registration_id)
        .send()
        .await;
    expect_that!(&missing, answered(StatusCode::NOT_FOUND));
    Ok(())
}
