//! A registration observation or operation space over the budget is 413.

use andromeda_test_suite::{
    broker,
    budget::Budget,
    config::SuiteConfig,
    generated_payload::polygon,
    namespace::Namespace,
    problem::{problem, problem_status, request_entity_too_large},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::RegisterContextSource},
    model::{ErrorType, NgsiLdMediaType, RawJson},
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
};

/// Pins: Create Context Source Registration whose observationSpace, or whose operationSpace, is a Polygon one position
/// over the budget answers 413 `RequestEntityTooLarge` naming the budget and the member, and creates no registration
/// Clause: 6.3.2, 5.9.2
/// Recorded: ETSI GS CIM 009 sets no size for an entity or a geometry; Andromeda budgets the JSON values of a
/// request (4,000,000), of an entity outside its geometries and JSON literals (1,000,000) and the positions of one
/// geometry (100,000), the stack running the defaults
#[gtest]
#[tokio::test]
async fn a_lim_pay_9022_a_registration_observation_or_operation_space_over_the_budget_is_413() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let budget = config.budget(Budget::Position)?;
    // The model has no place for a registration's spaces, so each is written as text.
    let space: RawJson = polygon(budget + 1)?.parse()?;
    for member in ["observationSpace", "operationSpace"] {
        let registration_id = namespace.registration_id(member)?;
        let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
            .id(registration_id.clone())
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(namespace.entity_type("Probe")?).with_id_pattern(namespace.id_pattern_ending(".+", ".*")?)])
                .build()?])
            .build()?;
        let document = UncheckedDocument::try_from(registration.render())?.set_member(member, &space);
        let request = broker
            .unchecked(&RegisterContextSource::builder().registration(&registration).build())?
            .document(&document);
        let refused = broker.send_unchecked(request).await;
        expect_that!(
            &refused,
            problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large())
                .with_detail_containing(&budget.to_string())
                .with_detail_containing(member),
            "{member}"
        );
        expect_that!(problem_status(&refused), some(eq(413)), "{member}");
        let absent = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .registrations()
            .retrieve(&registration_id)
            .send()
            .await;
        expect_that!(&absent, problem(StatusCode::NOT_FOUND, ErrorType::ResourceNotFound), "{member}");
    }
    Ok(())
}
