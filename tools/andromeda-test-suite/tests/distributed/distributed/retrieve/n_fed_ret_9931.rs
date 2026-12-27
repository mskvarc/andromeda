//! A source entity of more values than one entity may hold is left out with warning 111.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    entity_matcher::{has_attribute, lacks_attribute},
    many_entries::ManyEntries,
    namespace::Namespace,
    outcome::Done,
    source_answer,
};
use googletest::prelude::*;
use http::{HeaderValue, StatusCode};
use ngsi_ld::{
    http::headers::{Accept, NgsiLdWarning, WarningCode},
    model::Entity,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
};
use wiremock::{
    Mock,
    matchers::{method, path},
};

/// The numbers the source's Property holds: more than the 1 000 000 values one Entity may hold by default, and fewer
/// than the 4 000 000 one answer may.
const NUMBERS: usize = 3_900_000;

/// Pins: Retrieve Entity of a local Entity whose inclusive source answers it with a Property of 3 900 000 numbers
/// answers 200 with the local data only and NGSILD-Warning code 111, also where the source's Entity names an `@context`
/// only the JSON-LD processor reads
/// Clause: 5.7.1.4, 6.3.17
/// Recorded: clause 6.3.2 gives a client's Entity that large a 413, and a source's is held to the same limit
#[gtest]
#[tokio::test]
async fn n_fed_ret_9931_a_source_entity_past_the_value_limit_is_left_out_with_warning_111() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let registration_id = namespace.registration_id(1)?;
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("fuelLevel", 70)
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    let registration = CSourceRegistration::builder(source.endpoint("a")?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id(vehicle_id.clone())])
            .build()?])
        .operations([DistributedOperation::RetrieveEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let answers = [
        ManyEntries::Numbers.entity(vehicle_id.as_str(), vehicle_type.as_str(), "speed", NUMBERS),
        ManyEntries::Numbers.declined_entity(vehicle_id.as_str(), vehicle_type.as_str(), "speed", NUMBERS),
    ]
    .map(|entity| source_answer::text(StatusCode::OK, HeaderValue::from_static("application/ld+json"), &entity));
    let source_path = format!("/a/ngsi-ld/v1/entities/{vehicle_id}");
    source
        .answer_in_turn(|| Mock::given(method("GET")).and(path(source_path.as_str())), Vec::from(answers))
        .await?;
    for _ in 0..2 {
        let retrieved = broker.with_accept(Accept::any()).entities().retrieve(&vehicle_id).send().await?;
        let entity = retrieved.body();
        expect_that!(entity, has_attribute("fuelLevel", any_attribute().value(70)));
        expect_that!(entity, lacks_attribute("speed"));
        let warnings = retrieved.warnings().valid().or_fail()?;
        expect_that!(
            warnings.iter().map(NgsiLdWarning::code).collect::<Vec<_>>(),
            elements_are![eq(&WarningCode::RevalidationFailed)]
        );
    }
    Ok(())
}
