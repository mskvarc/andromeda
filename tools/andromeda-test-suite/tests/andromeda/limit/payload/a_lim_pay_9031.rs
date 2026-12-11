//! A value member held under a term that redefines its core term, one value over the entity value budget, is 413 on
//! Merge Entity.

use andromeda_test_suite::{
    broker,
    budget::Budget,
    config::SuiteConfig,
    many_entries::HeldEntries,
    namespace::Namespace,
    outcome::Done,
    problem::{problem, problem_status, request_entity_too_large},
    written_json::ld_json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::model::{Entity, Property};
use strum::IntoEnumIterator;

/// Pins: Merge Entity of a fragment whose `value`, `valueList`, `object`, `objectList`, `vocab` or `languageMap` is
/// written under a term its body `@context` defines for the member's core term with another type mapping, container
/// or direction, and expands to one value more than the entity value budget, answers 413 `RequestEntityTooLarge`
/// naming the entity value budget
/// Clause: 6.3.2, 5.6.17
/// Recorded: ETSI GS CIM 009 sets no size for an entity; Andromeda budgets the JSON values of an entity outside its
/// geometries and JSON literals (1,000,000), the stack running the defaults, and counts a member held as written for
/// the JSON-LD processor before the processor expands it, whichever operation writes it
#[gtest]
#[tokio::test]
async fn a_lim_pay_9031_a_held_value_member_over_the_entity_value_budget_is_413_on_merge() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let budget = SuiteConfig::get()?.budget(Budget::EntityValue)?;
    let probe_id = namespace.urn("Probe", "held-merge")?;
    let probe = Entity::builder()
        .id(probe_id.clone())
        .entity_type(namespace.entity_type("Probe")?)
        .property("m", Property::builder(1))
        .build()?;
    broker.entities().create(&probe).send().await?.done()?;
    for member in HeldEntries::iter() {
        let entries = usize::try_from(member.entries_for(budget + 1))?;
        let merged = broker
            .send_unchecked(ld_json_request_to(
                &broker,
                Method::PATCH,
                &format!("entities/{probe_id}"),
                &member.fragment("m", entries),
            )?)
            .await;
        expect_that!(
            &merged,
            problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large())
                .with_detail_containing(&format!("more than the {budget} JSON values this broker accepts in one entity")),
            "{member:?}"
        );
        expect_that!(problem_status(&merged), some(eq(413)), "{member:?}");
    }
    broker.entities().delete(&probe_id).send().await?.done()?;
    Ok(())
}
