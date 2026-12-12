//! Watched attributes held under a term that redefines `watchedAttributes`, one value over the entity value budget,
//! are 413 on Create Subscription and on Update Subscription.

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
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: Create Subscription and Update Subscription whose `watchedAttributes` are written under a term the body
/// `@context` defines for `watchedAttributes` with a `@list` container, holding one number more than the entity value
/// budget, answer 413 `RequestEntityTooLarge` naming the entity value budget; the create stores no Subscription and
/// the update leaves the Subscription without watched attributes
/// Clause: 6.3.2, 5.5.7
/// Recorded: ETSI GS CIM 009 sets no size for a request member; Andromeda reads a member written under a term that
/// redefines a core term through the JSON-LD processor before the body is decoded, and holds the values of such members
/// to the entity value budget (1,000,000), one per number, before the processor reads them, the stack running the
/// defaults
#[gtest]
#[tokio::test]
async fn a_lim_pay_9033_watched_attributes_held_over_the_entity_value_budget_are_413_on_create_and_update() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let budget = config.budget(Budget::EntityValue)?;
    let numbers = usize::try_from(budget + 1)?;
    let detail = format!("more than the {budget} JSON values this broker accepts in one entity");
    let probe_type = namespace.entity_type("Probe")?;
    let endpoint = config.unreachable_origin().join("notify")?;

    let created_id = namespace.subscription_id("held-create")?;
    let members =
        format!(r#""id":"{created_id}","type":"Subscription","entities":[{{"type":"{probe_type}"}}],"notification":{{"endpoint":{{"uri":"{endpoint}"}}}}"#);
    let body = held_list_body("watchedAttributes", &members, numbers);
    let refused = broker.send_unchecked(ld_json_request_to(&broker, Method::POST, "subscriptions", &body)?).await;
    expect_that!(
        &refused,
        problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large()).with_detail_containing(&detail),
        "create"
    );
    expect_that!(problem_status(&refused), some(eq(413)), "create");
    let absent = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .subscriptions()
        .retrieve(&created_id)
        .send()
        .await;
    expect_that!(&absent, problem(StatusCode::NOT_FOUND, ErrorType::ResourceNotFound));

    let subscription_id = namespace.subscription_id("held-update")?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([probe_type.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(endpoint).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let fragment = held_list_body("watchedAttributes", "", numbers);
    let refused = broker
        .send_unchecked(ld_json_request_to(
            &broker,
            Method::PATCH,
            &format!("subscriptions/{subscription_id}"),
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
        .subscriptions()
        .retrieve(&subscription_id)
        .send()
        .await?;
    expect_that!(stored.watched_attributes().len(), eq(0));
    broker.subscriptions().delete(&subscription_id).send().await?;
    Ok(())
}
