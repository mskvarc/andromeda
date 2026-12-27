use crate::{
    FederationService,
    entity_result::contributions_of,
    fixed_registration_store::{FixedRegistrationStore, NoLocalEntities, settings},
    forwarded_query::client_query::ClientQuery,
    local_source::LocalSource,
    mock_source::{answer_in_turn, endpoint, received},
    request::{EntityMapInUse, ForwardQueryRequest, QueryDelivery, TriggeringRequest},
    result_budget::{ResultBudget, ResultLimits},
    split_entities::SplitEntities,
};
use andromeda_configuration::schema::federation::FederationConfig;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity_map::contribution::AnswerExtent;
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_lexicon::context_source_alias::ContextSourceAlias;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_ngsi_ld_request::query::entity::parameters::EntityQueryParameters;
use andromeda_registration::store::registration_directory::RegistrationDirectory;
use andromeda_tenancy::{context_source_alias::ContextSourceAliases, tenant_ref::TenantRef};
use http::StatusCode;
use pct::form;
use sonic_rs::json;
use std::{num::NonZeroU32, sync::Arc};
use wiremock::{MockServer, ResponseTemplate};

const QUERY_PATH: &str = "/ngsi-ld/v1/entities";

fn registration(source: &MockServer, id: &str, mode: &str) -> ContextSourceRegistration {
    sonic_rs::from_value(&json!({
        "id": id,
        "type": "ContextSourceRegistration",
        "endpoint": endpoint(source),
        "mode": mode,
        "operations": ["queryEntity"],
        "information": [{"entities": [{"type": "https://uri.etsi.org/ngsi-ld/default-context/Vehicle"}]}],
        "status": "ok",
        "createdAt": "2024-01-01T00:00:00Z",
        "modifiedAt": "2024-01-01T00:00:00Z"
    }))
    .expect("a valid registration")
}

/// The service forwarding by the registrations of `store`.
fn service_over(store: &Arc<FixedRegistrationStore>) -> FederationService {
    let shared: Arc<FixedRegistrationStore> = Arc::clone(store);
    FederationService::new(
        Arc::clone(&shared) as Arc<dyn RegistrationDirectory>,
        shared,
        store.census(),
        Arc::new(NoLocalEntities),
        JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds"),
        LocalSource::new(
            ContextSourceAliases::new(ContextSourceAlias::new("phased-broker").expect("a valid alias")),
            TenantRef::UnnamedDefault,
        ),
        &settings(FederationConfig::default()),
    )
    .expect("the service builds")
}

fn answer(number: usize) -> ResponseTemplate {
    let entities = json!([{"id": format!("urn:ngsi-ld:Vehicle:{number:04}"), "type": "Vehicle"}]);
    ResponseTemplate::new(StatusCode::OK).set_body_raw(sonic_rs::to_vec(&entities).expect("the answer serializes"), "application/json")
}

/// Clause 4.3.6.2: a query reaching an inclusive and an auxiliary registration
/// reads the registration store once, and each source is contacted in its own
/// phase.
#[tokio::test]
async fn a_query_reads_its_registrations_once_and_contacts_each_source_in_its_phase() {
    let inclusive = MockServer::start().await;
    answer_in_turn(&inclusive, "GET", QUERY_PATH, [answer(1)]).await;
    let auxiliary = MockServer::start().await;
    answer_in_turn(&auxiliary, "GET", QUERY_PATH, [answer(1)]).await;
    let store = Arc::new(FixedRegistrationStore::new(vec![
        registration(&inclusive, "urn:ngsi-ld:ContextSourceRegistration:inclusive", "inclusive"),
        registration(&auxiliary, "urn:ngsi-ld:ContextSourceRegistration:auxiliary", "auxiliary"),
    ]));
    let service = service_over(&store);
    let query: EntityQueryParameters = form::from_str("type=Vehicle").expect("a valid query");
    let context = ContextSpec::none();
    let budget = ResultBudget::new(ResultLimits {
        distinct_entities: NonZeroU32::new(100).expect("a positive limit"),
        source_rows: NonZeroU32::new(100).expect("a positive limit"),
    });
    let request = || ForwardQueryRequest {
        client_query: ClientQuery::EntityQuery(&query),
        delivery: QueryDelivery::Query,
        split: SplitEntities::Complete,
        context: &context,
        triggering: TriggeringRequest::default(),
        csf: None,
        geo: None,
        entity_map: EntityMapInUse::None,
        budget: &budget,
    };

    let phased = service
        .match_query(&ContextTarget::Live, &request())
        .await
        .expect("the registrations match")
        .into_phases();
    pretty_assertions::assert_eq!((phased.primary.len(), phased.auxiliary.len()), (1, 1));
    service
        .forward_query(&ContextTarget::Live, request(), phased.primary)
        .await
        .expect("the primary phase completes");
    pretty_assertions::assert_eq!((received(&inclusive).await.len(), received(&auxiliary).await.len()), (1, 0));
    service
        .forward_query(&ContextTarget::Live, request(), phased.auxiliary)
        .await
        .expect("the auxiliary phase completes");

    pretty_assertions::assert_eq!((received(&inclusive).await.len(), received(&auxiliary).await.len()), (1, 1));
    pretty_assertions::assert_eq!(store.asked_specifications().len(), 1);
}

/// Clause 4.3.6.7: what a source leaves out of an answer in full it does not
/// hold, and a failure or a warning says nothing of it. A 404 is a source's
/// word that it holds nothing (clause 6.3.17), which is an answer in full, unless it
/// names something else that was not found.
#[tokio::test]
async fn a_source_that_fails_or_warns_contributes_in_part() {
    let id = "urn:ngsi-ld:ContextSourceRegistration:1";
    let warned = answer(1).insert_header("NGSILD-Warning", "199 source \"a source behind it did not answer\"");
    let status = |status: u16| ResponseTemplate::new(status);
    let problem = |name: &str| status(404).set_body_json(json!({"type": format!("https://uri.etsi.org/ngsi-ld/errors/{name}"), "title": "none"}));
    for (answered, contributed) in [
        (answer(1), Some((1, AnswerExtent::InFull))),
        (warned, Some((1, AnswerExtent::InPart))),
        (status(500), Some((0, AnswerExtent::InPart))),
        (status(400), Some((0, AnswerExtent::InPart))),
        (status(404), Some((0, AnswerExtent::InFull))),
        (problem("ResourceNotFound"), Some((0, AnswerExtent::InFull))),
        (problem("NonexistentTenant"), None),
        (status(404).set_body_string("<html><body>404 Not Found</body></html>"), None),
    ] {
        let source = MockServer::start().await;
        answer_in_turn(&source, "GET", QUERY_PATH, [answered]).await;
        let service = service_over(&Arc::new(FixedRegistrationStore::new(vec![registration(&source, id, "inclusive")])));
        let query: EntityQueryParameters = form::from_str("type=Vehicle").expect("a valid query");
        let context = ContextSpec::none();
        let limit = NonZeroU32::new(100).expect("a positive limit");
        let budget = ResultBudget::new(ResultLimits {
            distinct_entities: limit,
            source_rows: limit,
        });
        let request = ForwardQueryRequest {
            client_query: ClientQuery::EntityQuery(&query),
            delivery: QueryDelivery::Query,
            split: SplitEntities::Complete,
            context: &context,
            triggering: TriggeringRequest::default(),
            csf: None,
            geo: None,
            entity_map: EntityMapInUse::None,
            budget: &budget,
        };
        let matched = service.match_query(&ContextTarget::Live, &request).await.expect("the registration matches");
        let outcome = service
            .forward_query(&ContextTarget::Live, request, matched.into_phases().primary)
            .await
            .expect("the phase completes");
        let contributions: Vec<_> = contributions_of(&outcome.results)
            .map(|contribution| (contribution.entity_ids.len(), contribution.extent))
            .collect();
        pretty_assertions::assert_eq!(contributions, Vec::from_iter(contributed));
    }
}
