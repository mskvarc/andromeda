//! A `json` of numbers held under a `@list` term typed `@json` counts once against the entity value budget.

use andromeda_test_suite::{broker, namespace::Namespace, problem::problem, written_json::ld_json_request_to};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::model::ErrorType;

/// The numbers the literal holds: far more than the entity value budget leaves room for once each counts.
const NUMBERS: usize = 999_000;

/// Pins: Create Entity of an Entity whose `JsonProperty` holds its `json`, 999,000 numbers, under a term its body
/// `@context` defines for `hasJSON` typed `@json` with a `@list` container is not refused as too large: the JSON
/// literal counts once against the entity value budget; the list the container wraps the literal in is no JSON literal
/// of a `JsonProperty`, so the member is refused 400 `BadRequestData`
/// Clause: 6.3.2, 4.5.24, 5.6.1
/// Recorded: ETSI GS CIM 009 sets no size for an entity; Andromeda budgets the JSON values of an entity outside its
/// geometries and JSON literals (1,000,000), the stack running the defaults
#[gtest]
#[tokio::test]
async fn a_lim_pay_9042_a_held_json_literal_counts_once_against_the_entity_value_budget() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let probe_id = namespace.urn("Probe", "held-json-literal")?;
    let numbers = (0..NUMBERS).map(|number| number.to_string()).collect::<Vec<_>>().join(",");
    let body = format!(
        r#"{{"@context":[{{"hj":{{"@id":"https://uri.etsi.org/ngsi-ld/hasJSON","@type":"@json","@container":"@list"}}}}],"id":"{probe_id}","type":"Probe_{namespace}","doc":{{"type":"JsonProperty","hj":[{numbers}]}}}}"#
    );
    let answer = broker.send_unchecked(ld_json_request_to(&broker, Method::POST, "entities", &body)?).await;
    expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData));
    Ok(())
}
