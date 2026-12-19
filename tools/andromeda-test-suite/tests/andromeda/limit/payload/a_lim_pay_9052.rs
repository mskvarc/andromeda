//! A registration geometry written as a JSON string over the position budget is 413.

use andromeda_test_suite::{
    broker,
    budget::Budget,
    config::SuiteConfig,
    generated_payload::polygon,
    namespace::Namespace,
    problem::{problem, problem_status, request_entity_too_large},
    registration_geometry_strings::GEOMETRY_MEMBERS,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::RegisterContextSource},
    model::{ErrorType, NgsiLdMediaType, RawJson},
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
};
use sonic_rs::json;

/// Pins: Create Context Source Registration whose `location`, `observationSpace` or `operationSpace` is the clause
/// 4.7.2 string of a Polygon one position over the budget, and whose `location` is that string in a value object,
/// answers 413 `RequestEntityTooLarge` naming the budget and the member, as the Polygon written as an object does,
/// and creates no registration
/// Clause: 4.7.2, 6.3.2, 5.9.2
/// Recorded: ETSI GS CIM 009 sets no size for a geometry; Andromeda budgets the positions of one geometry (100,000),
/// the stack running the defaults, and counts a geometry written as a string by the positions it encodes
#[gtest]
#[tokio::test]
async fn a_lim_pay_9052_a_registration_geometry_string_over_the_position_budget_is_413() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let budget = config.budget(Budget::Position)?;
    let encoded = polygon(budget + 1)?;
    let written = GEOMETRY_MEMBERS
        .into_iter()
        .map(|member| (member, json!(encoded)))
        .chain([("location", json!({"@value": encoded}))]);
    for (index, (member, value)) in written.enumerate() {
        let registration_id = namespace.registration_id(format!("{member}-{index}").to_lowercase())?;
        let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
            .id(registration_id.clone())
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(namespace.entity_type("Probe")?)])
                .build()?])
            .build()?;
        let document = UncheckedDocument::try_from(registration.render())?.set_member(member, &value.to_string().parse::<RawJson>()?);
        let request = broker
            .unchecked(&RegisterContextSource::builder().registration(&registration).build())?
            .document(&document);
        let refused = broker.send_unchecked(request).await;
        expect_that!(
            &refused,
            problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large())
                .with_detail_containing(&budget.to_string())
                .with_detail_containing(member),
            "{member}, {index}"
        );
        expect_that!(problem_status(&refused), some(eq(413)), "{member}, {index}");
        let absent = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .registrations()
            .retrieve(&registration_id)
            .send()
            .await;
        expect_that!(&absent, problem(StatusCode::NOT_FOUND, ErrorType::ResourceNotFound), "{member}, {index}");
    }
    Ok(())
}
