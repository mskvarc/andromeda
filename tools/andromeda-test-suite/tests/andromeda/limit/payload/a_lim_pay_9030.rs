//! A value member held under a term that redefines its core term, one value over the entity value budget, is 413 on
//! Create Entity and creates nothing.

use andromeda_test_suite::{
    broker,
    budget::Budget,
    config::SuiteConfig,
    many_entries::HeldEntries,
    namespace::Namespace,
    problem::{answered, problem, problem_status, request_entity_too_large},
    written_json::ld_json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{http::headers::Accept, model::NgsiLdMediaType};
use strum::IntoEnumIterator;

/// Pins: Create Entity of an Entity whose `value`, `valueList`, `object`, `objectList`, `vocab` or `languageMap` is
/// written under a term its body `@context` defines for the member's core term with another type mapping, container
/// or direction, and expands to one value more than the entity value budget, answers 413 `RequestEntityTooLarge`
/// naming the entity value budget and creates nothing
/// Clause: 6.3.2
/// Recorded: ETSI GS CIM 009 sets no size for an entity; Andromeda budgets the JSON values of an entity outside its
/// geometries and JSON literals (1,000,000), the stack running the defaults, and counts a member held as written for
/// the JSON-LD processor before the processor expands it: one value per entry, and one more for the list of a `value`
/// under a `@list` term, a `valueList` and an `objectList`, and for the map of a `languageMap`
#[gtest]
#[tokio::test]
async fn a_lim_pay_9030_a_held_value_member_over_the_entity_value_budget_is_413_on_create_and_creates_nothing() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let budget = SuiteConfig::get()?.budget(Budget::EntityValue)?;
    for member in HeldEntries::iter() {
        let probe_id = namespace.urn("Probe", format!("held-{member:?}").to_lowercase())?;
        let entries = usize::try_from(member.entries_for(budget + 1))?;
        let body = member.entity(&probe_id.to_string(), &format!("Probe_{namespace}"), "m", entries);
        let refused = broker.send_unchecked(ld_json_request_to(&broker, Method::POST, "entities", &body)?).await;
        expect_that!(
            &refused,
            problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large())
                .with_detail_containing(&format!("more than the {budget} JSON values this broker accepts in one entity")),
            "{member:?}"
        );
        expect_that!(problem_status(&refused), some(eq(413)), "{member:?}");
        let absent = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&probe_id)
            .send()
            .await;
        expect_that!(&absent, answered(StatusCode::NOT_FOUND), "{member:?}");
    }
    Ok(())
}
