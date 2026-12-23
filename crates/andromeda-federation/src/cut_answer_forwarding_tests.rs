//! What a source names in an answer that stops short of the window (clause
//! 6.3.10): an entity by its `id` and `type`, and an attribute by an empty array,
//! hold data past the stop, and in an answer that is whole they hold none.

use crate::{
    FederationService,
    fixed_registration_store::{FixedRegistrationStore, NoLocalEntities},
    forwarded_query::client_query::{ClientQuery, TemporalTraversal},
    local_source::LocalSource,
    mock_source::{answer_in_turn, endpoint, received},
    operation::ForwardingOperation,
    outcome::ForwardedTemporalEntities,
    received_fixture::narrowed,
    refused_aggregate::RefusedAggregate,
    request::{CsrModeFilter, EntityMapInUse, ForwardRetrieveRequest, ForwardTemporalQueryRequest, TriggeringRequest},
    result_budget::ResultBudget,
    source_paging::SourcePaging,
    source_reach::SourceReach,
    split_entities::SplitEntities,
    temporal_result::{merge_temporal_query_results, merge_temporal_retrieve_results},
};
use andromeda_configuration::schema::federation::FederationConfig;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, context_source_alias::ContextSourceAlias, identifier::Identifier};
use andromeda_ngsi_ld_model::{registration::ContextSourceRegistration, temporal::temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::temporal::emptied_entity::EmptiedEntity;
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use andromeda_registration::store::registration_directory::RegistrationDirectory;
use andromeda_tenancy::{context_source_alias::ContextSourceAliases, tenant_ref::TenantRef};
use http::StatusCode;
use pretty_assertions::assert_eq;
use sonic_rs::{Value, json};
use std::sync::Arc;
use wiremock::{MockServer, ResponseTemplate};

const QUERY_PATH: &str = "/ngsi-ld/v1/temporal/entities";

const VEHICLE: &str = "urn:ngsi-ld:Vehicle:1";

/// The query of every case, whose window the partial answers stop short of.
const QUERY: &str = "type=Vehicle&timerel=after&timeAt=2019-01-01T00:00:00Z";

/// How the source answers.
#[derive(Debug, Clone, Copy)]
enum Answer {
    /// With part of the window, up to the first instant of 2020.
    Partial,
    /// With the whole of it.
    Whole,
}

impl Answer {
    /// `body` as the source answers it.
    fn of(self, body: &Value) -> ResponseTemplate {
        let (status, range) = match self {
            Answer::Partial => (StatusCode::PARTIAL_CONTENT, Some("DateTime 2019-01-01T00:00:00Z-2020-01-01T00:00:00Z/*")),
            Answer::Whole => (StatusCode::OK, None),
        };
        let answer = ResponseTemplate::new(status).set_body_raw(sonic_rs::to_vec(body).expect("the answer serializes"), "application/json");
        match range {
            Some(range) => answer.insert_header("Content-Range", range),
            None => answer,
        }
    }
}

/// An inclusive registration of `Vehicle` serving both temporal reads, whose
/// source is `source`.
fn registration(source: &MockServer) -> ContextSourceRegistration {
    sonic_rs::from_value(&json!({
        "id": "urn:ngsi-ld:ContextSourceRegistration:partial",
        "type": "ContextSourceRegistration",
        "endpoint": endpoint(source),
        "mode": "inclusive",
        "operations": ["queryTemporal", "retrieveTemporal"],
        "information": [{"entities": [{"type": "https://uri.etsi.org/ngsi-ld/default-context/Vehicle"}]}],
        "status": "ok",
        "createdAt": "2024-01-01T00:00:00Z",
        "modifiedAt": "2024-01-01T00:00:00Z"
    }))
    .expect("a valid registration")
}

fn service(source: &MockServer) -> FederationService {
    let store = Arc::new(FixedRegistrationStore::new(vec![registration(source)]));
    let census = store.census();
    FederationService::new(
        Arc::clone(&store) as Arc<dyn RegistrationDirectory>,
        store,
        census,
        Arc::new(NoLocalEntities),
        JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds"),
        LocalSource::new(
            ContextSourceAliases::new(ContextSourceAlias::new("reading-broker").expect("a valid alias")),
            TenantRef::UnnamedDefault,
        ),
        &FederationConfig::default(),
    )
    .expect("the service builds")
}

/// What the query is answered with by a source holding `entities` that answers
/// as `answer` says, asked once.
async fn queried(entities: Value, answer: Answer) -> Vec<ForwardedTemporalEntities> {
    let source = MockServer::builder().start().await;
    answer_in_turn(&source, "GET", QUERY_PATH, [answer.of(&entities)]).await;
    let service = service(&source);
    let query: TemporalQueryParameters = serde_urlencoded::from_str(QUERY).expect("a valid temporal query");
    let budget = ResultBudget::new(service.result_limits());
    let outcome = service
        .forward_temporal_query(
            &ContextTarget::Live,
            ForwardTemporalQueryRequest {
                client_query: &query,
                split: SplitEntities::Complete,
                context: &ContextSpec::none(),
                operation: ForwardingOperation::QueryTemporalEntity,
                triggering: TriggeringRequest::default(),
                csf: None,
                geo: None,
                mode_filter: CsrModeFilter::All,
                reach: SourceReach::Every,
                entity_map: EntityMapInUse::None,
                paging: SourcePaging::Walk(&budget),
                refused: RefusedAggregate::Reported,
            },
        )
        .await
        .expect("the query is forwarded");
    assert_eq!(received(&source).await.len(), 1);
    outcome.results
}

/// What the retrieval of the vehicle is answered with by a source that has
/// `entity` of it and answers as `answer` says, asked once.
async fn retrieved(entity: Value, answer: Answer) -> Vec<ForwardedTemporalEntities> {
    let source = MockServer::builder().start().await;
    answer_in_turn(&source, "GET", &format!("{QUERY_PATH}/{VEHICLE}"), [answer.of(&entity)]).await;
    let service = service(&source);
    let id: Identifier = VEHICLE.parse().expect("a valid identifier");
    let params: TemporalQueryParameters = serde_urlencoded::from_str("timerel=after&timeAt=2019-01-01T00:00:00Z").expect("a valid temporal query");
    let request = ForwardRetrieveRequest {
        entity_id: &id,
        reach: SourceReach::Every,
        client_query: ClientQuery::TemporalRetrieve {
            id: &id,
            params: &params,
            traversal: TemporalTraversal::WalkedHere,
        },
        context: &ContextSpec::none(),
        triggering: TriggeringRequest::default(),
        mode_filter: CsrModeFilter::All,
        entity_map: EntityMapInUse::None,
    };
    let outcome = service
        .forward_temporal_retrieve(&ContextTarget::Live, request, RefusedAggregate::Reported)
        .await
        .expect("the retrieval is forwarded");
    assert_eq!(received(&source).await.len(), 1);
    outcome.results
}

/// The names of the attributes `history` holds without an instance.
fn emptied(history: &TemporalHistory) -> Vec<&str> {
    let document = history.instances().expect("a history of instances");
    document.emptied().keys().map(AttributeName::as_str).collect()
}

/// The vehicle, observed on the first day the partial answers reach, and what
/// the source names without an instance beside it.
fn observed_vehicle() -> Value {
    json!({
        "id": VEHICLE,
        "type": "Vehicle",
        "speed": [{"type": "Property", "value": 12, "observedAt": "2020-01-01T00:00:00Z"}],
        "fuel": []
    })
}

const FUEL: &str = "https://uri.etsi.org/ngsi-ld/default-context/fuel";

/// Clause 5.7.4.4 keeps every entity with data in the interval, and clause
/// 6.3.10 limits the time range of a partial answer alone, so the entity whose
/// data lie past the stop is in the result set, and none of the source's is
/// asked for.
#[tokio::test]
async fn an_entity_and_an_attribute_named_in_a_partial_answer_are_answered() {
    let window = serde_urlencoded::from_str::<TemporalQueryParameters>(QUERY)
        .expect("a valid temporal query")
        .window()
        .expect("a window");
    let entities = || json!([observed_vehicle(), {"id": "urn:ngsi-ld:Vehicle:2", "type": "Vehicle"}]);
    for (answer, held, without_an_instance) in [
        (Answer::Partial, vec![VEHICLE, "urn:ngsi-ld:Vehicle:2"], vec![FUEL]),
        (Answer::Whole, vec![VEHICLE], Vec::new()),
    ] {
        let answers = queried(entities(), answer).await;
        let merged = merge_temporal_query_results(Vec::new(), answers, narrowed(window, EmptiedEntity::LeftOut));
        assert_eq!(
            merged.iter().filter_map(TemporalHistory::id).map(Identifier::as_str).collect::<Vec<_>>(),
            held,
            "{answer:?}"
        );
        assert_eq!(emptied(&merged[0]), without_an_instance, "{answer:?}");

        let answers = retrieved(observed_vehicle(), answer).await;
        let merged = merge_temporal_retrieve_results(None, answers, narrowed(window, EmptiedEntity::LeftOut)).expect("the vehicle");
        assert_eq!(emptied(&merged), without_an_instance, "{answer:?}");

        let answers = retrieved(json!({"id": VEHICLE, "type": "Vehicle", "fuel": []}), answer).await;
        assert_eq!(
            merge_temporal_retrieve_results(None, answers, narrowed(window, EmptiedEntity::LeftOut)).is_some(),
            matches!(answer, Answer::Partial),
            "{answer:?}"
        );
    }
}
