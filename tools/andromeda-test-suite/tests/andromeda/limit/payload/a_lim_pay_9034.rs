//! An `expiresAt` held under a term that redefines it, one value over the entity value budget, is 413 on Create
//! Context Source Registration and on Update Context Source Registration.

use andromeda_test_suite::{
    broker,
    budget::Budget,
    config::SuiteConfig,
    many_entries::held_list_body,
    namespace::Namespace,
    problem::{problem, problem_status, request_entity_too_large},
    written_json::ld_json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::headers::Accept,
    model::{ErrorType, NgsiLdMediaType},
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
};

/// Pins: Create Context Source Registration and Update Context Source Registration whose `expiresAt` is written under
/// a term the body `@context` defines for `expiresAt` with a `@list` container, holding one number more than the
/// entity value budget, answer 413 `RequestEntityTooLarge` naming the entity value budget; the create stores no
/// registration and the update leaves the registration without an `expiresAt`
/// Clause: 6.3.2, 5.5.7
/// Recorded: ETSI GS CIM 009 sets no size for a request member; Andromeda reads a member written under a term that
/// redefines a core term through the JSON-LD processor before the body is decoded, and holds the values of such members
/// to the entity value budget (1,000,000), one per number, before the processor reads them, the stack running the
/// defaults
#[gtest]
#[tokio::test]
async fn a_lim_pay_9034_an_expires_at_held_over_the_entity_value_budget_is_413_on_registration_create_and_update() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let budget = config.budget(Budget::EntityValue)?;
    let numbers = usize::try_from(budget + 1)?;
    let detail = format!("more than the {budget} JSON values this broker accepts in one entity");
    let probe_type = namespace.entity_type("Probe")?;
    let origin = config.unreachable_origin();

    let created_id = namespace.registration_id("held-create")?;
    let members =
        format!(r#""id":"{created_id}","type":"ContextSourceRegistration","endpoint":"{origin}","information":[{{"entities":[{{"type":"{probe_type}"}}]}}]"#);
    let body = held_list_body("expiresAt", &members, numbers);
    let refused = broker
        .send_unchecked(ld_json_request_to(&broker, Method::POST, "csourceRegistrations", &body)?)
        .await;
    expect_that!(
        &refused,
        problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large()).with_detail_containing(&detail),
        "create"
    );
    expect_that!(problem_status(&refused), some(eq(413)), "create");
    let absent = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .registrations()
        .retrieve(&created_id)
        .send()
        .await;
    expect_that!(&absent, problem(StatusCode::NOT_FOUND, ErrorType::ResourceNotFound));

    let registration_id = namespace.registration_id("held-update")?;
    let registration = CSourceRegistration::builder(origin.as_str())
        .id(registration_id.clone())
        .information([RegistrationInfo::builder().entities([EntityInfo::new(probe_type)]).build()?])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let fragment = held_list_body("expiresAt", "", numbers);
    let refused = broker
        .send_unchecked(ld_json_request_to(
            &broker,
            Method::PATCH,
            &format!("csourceRegistrations/{registration_id}"),
            &fragment,
        )?)
        .await;
    expect_that!(
        &refused,
        problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large()).with_detail_containing(&detail),
        "update"
    );
    expect_that!(problem_status(&refused), some(eq(413)), "update");
    let stored = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .registrations()
        .retrieve(&registration_id)
        .send()
        .await?;
    expect_that!(stored.expires_at(), none());
    broker.registrations().delete(&registration_id).send().await?;
    Ok(())
}
