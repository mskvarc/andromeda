//! An entity of concise attributes, an attribute of instances or an instance of sub-attributes past the entity value
//! budget and within the request value budget is 413 and creates nothing.

use andromeda_test_suite::{
    broker,
    budget::Budget,
    config::SuiteConfig,
    growing_structure::GrowingStructure,
    namespace::Namespace,
    problem::{answered, problem, problem_status, request_entity_too_large},
    written_json::json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{http::headers::Accept, model::NgsiLdMediaType};
use strum::IntoEnumIterator;

/// Pins: Create Entity of a body of twice the entity value budget in concise attributes, of the budget in instances of
/// one attribute, or of twice the budget in sub-attributes of one instance, each under the request value budget,
/// answers 413 `RequestEntityTooLarge` naming the entity budget and creates nothing
/// Clause: 6.3.2
/// Recorded: ETSI GS CIM 009 sets no size for an entity; Andromeda budgets the JSON values of a request (4,000,000) and
/// of an entity outside its geometries and JSON literals (1,000,000), the stack running the defaults, and stops
/// recording attributes, instances and sub-attributes once the entity is certain to be over its budget
#[gtest]
#[tokio::test]
async fn a_lim_pay_9051_a_structure_grown_past_the_entity_value_budget_is_413_and_creates_nothing() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let budget = config.budget(Budget::EntityValue)?;
    let request_budget = config.budget(Budget::RequestValue)?;
    for structure in GrowingStructure::iter() {
        let children = match structure {
            GrowingStructure::Instances => budget,
            GrowingStructure::ConciseAttributes | GrowingStructure::SubAttributes => 2 * budget,
        };
        let values = structure.values(children);
        expect_that!(values, all!(gt(budget), le(request_budget)), "{structure:?}");
        let probe_id = namespace.urn("Probe", format!("{structure:?}").to_lowercase())?;
        let body = structure.entity(&probe_id.to_string(), &format!("Probe_{namespace}"), usize::try_from(children)?)?;
        let refused = broker.send_unchecked(json_request_to(&broker, Method::POST, "entities", &body)?).await;
        expect_that!(
            &refused,
            problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large())
                .with_detail_containing(&format!("more than the {budget} JSON values this broker accepts in one entity")),
            "{structure:?}"
        );
        expect_that!(problem_status(&refused), some(eq(413)), "{structure:?}");
        let absent = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&probe_id)
            .send()
            .await;
        expect_that!(&absent, answered(StatusCode::NOT_FOUND), "{structure:?}");
    }
    Ok(())
}
