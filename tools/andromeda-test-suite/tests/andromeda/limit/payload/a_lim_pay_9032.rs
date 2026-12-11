//! A value member held under a term that redefines its core term, one value over the entity value budget, is reported
//! 413 by a batch create.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    broker,
    budget::Budget,
    config::SuiteConfig,
    many_entries::HeldEntries,
    namespace::Namespace,
    partial_outcome::reported,
    written_json::ld_json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::http::BatchOperationResult;
use strum::IntoEnumIterator;

/// Pins: Batch Entity Creation of an Entity whose `value`, `valueList`, `object`, `objectList`, `vocab` or
/// `languageMap` is written under a term its body `@context` defines for the member's core term with another type
/// mapping, container or direction, and expands to one value more than the entity value budget, reports the entity
/// with a 413 and creates nothing
/// Clause: 6.3.2, 5.6.7
/// Recorded: ETSI GS CIM 009 sets no size for an entity; Andromeda budgets the JSON values of an entity outside its
/// geometries and JSON literals (1,000,000), the stack running the defaults, and counts a member held as written for
/// the JSON-LD processor before the processor expands it, whichever operation writes it
#[gtest]
#[tokio::test]
async fn a_lim_pay_9032_a_held_value_member_over_the_entity_value_budget_is_reported_413_by_a_batch_create() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let budget = SuiteConfig::get()?.budget(Budget::EntityValue)?;
    let probe_type = namespace.entity_type("Probe")?;
    for member in HeldEntries::iter() {
        let batch_id = namespace.urn("Probe", format!("held-batch-{member:?}").to_lowercase())?;
        let entries = usize::try_from(member.entries_for(budget + 1))?;
        let batch = format!("[{}]", member.entity(&batch_id.to_string(), probe_type.as_ref(), "m", entries));
        let answer = broker
            .send_unchecked(ld_json_request_to(&broker, Method::POST, "entityOperations/create", &batch)?)
            .await;
        expect_that!(answer.answered_status(), some(eq(StatusCode::MULTI_STATUS)), "{member:?}");
        let report: BatchOperationResult = reported(answer)?;
        expect_that!(report.success, is_empty(), "{member:?}");
        expect_that!(
            report.errors.iter().map(|failure| failure.error.status).collect::<Vec<_>>(),
            elements_are![some(eq(&413))],
            "{member:?}"
        );
    }
    Ok(())
}
