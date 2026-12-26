//! Every answer to a forwarded query says which information blocks its request was
//! narrowed to (clause 4.3.6.3).

use crate::{
    fixed_registration_store::offline_service,
    forwarded_query::client_query::ClientQuery,
    mock_source::{endpoint, received},
    request::{EntityMapInUse, ForwardQueryRequest, QueryDelivery, TriggeringRequest},
    result_budget::{ResultBudget, ResultLimits},
    split_entities::SplitEntities,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_model::registration::{ContextSourceRegistration, info::RegistrationInfo};
use andromeda_ngsi_ld_request::query::entity::parameters::EntityQueryParameters;
use pct::form;
use sonic_rs::json;
use std::num::NonZeroU32;
use wiremock::{Mock, MockServer, Request, ResponseTemplate, matchers::method};

const VEHICLE: &str = "https://uri.etsi.org/ngsi-ld/default-context/Vehicle";
const BUILDING: &str = "https://uri.etsi.org/ngsi-ld/default-context/Building";
const SPEED: &str = "https://uri.etsi.org/ngsi-ld/default-context/speed";
const FUEL: &str = "https://uri.etsi.org/ngsi-ld/default-context/fuel";

/// A page holding one entity named after the Attributes `request` asks for.
fn page_named_after_the_attributes(request: &Request) -> ResponseTemplate {
    let attributes = request
        .url
        .query_pairs()
        .find(|(name, _)| name == "attrs")
        .map_or_default(|(_, value)| value.into_owned());
    let entities = json!([{"id": format!("urn:ngsi-ld:Vehicle:{attributes}"), "type": "Vehicle"}]);
    ResponseTemplate::new(200).set_body_raw(sonic_rs::to_vec(&entities).expect("the page serializes"), "application/json")
}

/// The answer for the `speed` of Vehicles is of the first block and of the last,
/// which covers the same part of the query, and the one for the `fuel` of Buildings
/// of the block between them. The block of no type asked for is of none.
#[tokio::test]
async fn an_answer_names_the_blocks_its_request_was_narrowed_to() {
    let source = MockServer::builder().start().await;
    Mock::given(method("GET")).respond_with(page_named_after_the_attributes).mount(&source).await;
    let information = json!([
        {"entities": [{"type": VEHICLE}], "propertyNames": [SPEED]},
        {"entities": [{"type": BUILDING}], "propertyNames": [FUEL]},
        {"entities": [{"type": "https://uri.etsi.org/ngsi-ld/default-context/Boat"}], "propertyNames": [FUEL]},
        {"entities": [{"type": VEHICLE, "idPattern": "^urn:"}], "propertyNames": [SPEED]}
    ]);
    let registration: ContextSourceRegistration = sonic_rs::from_value(&json!({
        "id": "urn:ngsi-ld:ContextSourceRegistration:blocks",
        "type": "ContextSourceRegistration",
        "endpoint": endpoint(&source),
        "operations": ["queryEntity"],
        "information": information,
        "status": "ok",
        "createdAt": "2024-01-01T00:00:00Z",
        "modifiedAt": "2024-01-01T00:00:00Z"
    }))
    .expect("a valid registration");
    let service = offline_service(vec![registration]);
    let query: EntityQueryParameters = form::from_str("type=Vehicle,Building&id=urn:ngsi-ld:Vehicle:1").expect("a valid query");
    let context = ContextSpec::none();
    let limit = NonZeroU32::new(100).expect("a positive limit");
    let budget = ResultBudget::new(ResultLimits {
        distinct_entities: limit,
        source_rows: limit,
    });
    let request = ForwardQueryRequest {
        client_query: ClientQuery::EntityQuery(&query),
        delivery: QueryDelivery::Query,
        split: SplitEntities::Split,
        context: &context,
        triggering: TriggeringRequest::default(),
        csf: None,
        geo: None,
        entity_map: EntityMapInUse::None,
        budget: &budget,
    };
    let matched = service.match_query(&ContextTarget::Live, &request).await.expect("the registration matches");
    let outcome = service
        .forward_query(&ContextTarget::Live, request, matched.into_registrations())
        .await
        .expect("the query is forwarded");

    let blocks: Vec<RegistrationInfo> = sonic_rs::from_value(&information).expect("the blocks of the registration");
    let places =
        |information: &[RegistrationInfo]| -> Vec<Option<usize>> { information.iter().map(|block| blocks.iter().position(|known| known == block)).collect() };
    let mut answered: Vec<(&str, Vec<Option<usize>>)> = outcome
        .results
        .iter()
        .flat_map(|answer| answer.entities.iter().map(|entity| (entity.state.id().as_str(), places(&answer.information))))
        .collect();
    answered.sort_unstable();
    pretty_assertions::assert_eq!(
        answered,
        [
            ("urn:ngsi-ld:Vehicle:fuel", vec![Some(1)]),
            ("urn:ngsi-ld:Vehicle:speed", vec![Some(0), Some(3)])
        ]
    );
    pretty_assertions::assert_eq!(received(&source).await.len(), 2);
}
