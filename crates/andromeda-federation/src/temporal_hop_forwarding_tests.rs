//! Which sources a temporal query whose `q` follows a Relationship is sent to,
//! and what it asks them (clause 5.7.4.4, under `temporal_linked_retrieval`).

use crate::{
    FederationService,
    fixed_registration_store::{FixedRegistrationStore, NoLocalEntities, settings},
    incomplete_answer::history_cut_short,
    instance_budget::InstanceBudget,
    local_source::LocalSource,
    mock_source::{answer_in_turn, endpoint, received},
    operation::ForwardingOperation,
    outcome::{ForwardReadOutcome, ForwardedTemporalEntities},
    refused_aggregate::RefusedAggregate,
    request::{CsrModeFilter, EntityMapInUse, ForwardTemporalQueryRequest, TriggeringRequest},
    result_budget::ResultBudget,
    source_paging::{HistoryBudget, SourcePaging},
    source_reach::SourceReach,
    split_entities::SplitEntities,
};
use andromeda_configuration::schema::federation::FederationConfig;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_extensions::advertisement::TEMPORAL_LINKED_RETRIEVAL_TOKEN;
use andromeda_http_headers::ngsild_warning::WarnCode;
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_lexicon::{context_source_alias::ContextSourceAlias, identifier::Identifier};
use andromeda_ngsi_ld_model::{registration::ContextSourceRegistration, temporal::temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::temporal::scope_standing::ScopeStanding;
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use andromeda_registration::store::registration_directory::RegistrationDirectory;
use andromeda_tenancy::{context_source_alias::ContextSourceAliases, tenant_ref::TenantRef};
use http::StatusCode;
use pct::form;
use pretty_assertions::assert_eq;
use sonic_rs::{Value, json};
use std::sync::Arc;
use wiremock::{MockServer, ResponseTemplate};

const QUERY_PATH: &str = "/ngsi-ld/v1/temporal/entities";
const IDENTITY_PATH: &str = "/ngsi-ld/v1/info/sourceIdentity";

/// A query of two hops, by a client that joins three levels.
const HOPS: &str = "type=Sensor&timerel=after&timeAt=2020-01-01T00:00:00Z&q=room%7Bbuilding%7Blevel%7D%7D%3E5&join=flat&joinLevel=3";

fn answer(body: &Value) -> ResponseTemplate {
    ResponseTemplate::new(StatusCode::OK).set_body_raw(sonic_rs::to_vec(body).expect("the answer serializes"), "application/json")
}

/// A source advertising `extensions`, which answers the query with its Sensor,
/// the Room it names nested in the instance.
async fn source(name: &str, extensions: &[&str]) -> MockServer {
    let source = MockServer::builder().start().await;
    let identity = json!({
        "id": format!("urn:ngsi-ld:ContextSourceIdentity:{name}"),
        "type": "ContextSourceIdentity",
        "contextSourceAlias": name,
        "contextSourceUptime": "PT1H",
        "contextSourceTimeAt": "2024-01-01T00:00:00Z",
        "contextSourceExtras": {"extensions": extensions}
    });
    answer_in_turn(&source, "GET", IDENTITY_PATH, [answer(&identity)]).await;
    let room = json!({
        "id": "urn:ngsi-ld:Room:1",
        "type": "Room",
        "scope": [{"type": "Property", "value": "/Madrid", "observedAt": "2020-01-02T00:00:00Z"}],
        "level": [{"type": "Property", "value": 9, "observedAt": "2020-01-02T00:00:00Z"}]
    });
    let sensor = json!([{
        "id": format!("urn:ngsi-ld:Sensor:{name}"),
        "type": "Sensor",
        "room": [{"type": "Relationship", "object": "urn:ngsi-ld:Room:1", "observedAt": "2020-01-02T00:00:00Z", "entity": room}]
    }]);
    answer_in_turn(&source, "GET", QUERY_PATH, [answer(&sensor)]).await;
    source
}

fn registration(name: &str, source: &MockServer) -> ContextSourceRegistration {
    sonic_rs::from_value(&json!({
        "id": registered(name).to_string(),
        "type": "ContextSourceRegistration",
        "endpoint": endpoint(source),
        "mode": "inclusive",
        "operations": ["queryTemporal"],
        "information": [{"entities": [{"type": "https://uri.etsi.org/ngsi-ld/default-context/Sensor"}]}],
        "status": "ok",
        "createdAt": "2024-01-01T00:00:00Z",
        "modifiedAt": "2024-01-01T00:00:00Z"
    }))
    .expect("a valid registration")
}

/// The identifier of the registration `name`.
fn registered(name: &str) -> Identifier {
    format!("urn:ngsi-ld:ContextSourceRegistration:{name}").parse().expect("a valid identifier")
}

fn service(registrations: Vec<ContextSourceRegistration>) -> FederationService {
    let store = Arc::new(FixedRegistrationStore::new(registrations));
    let census = store.census();
    FederationService::new(
        Arc::clone(&store) as Arc<dyn RegistrationDirectory>,
        store,
        census,
        Arc::new(NoLocalEntities),
        JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds"),
        LocalSource::new(
            ContextSourceAliases::new(ContextSourceAlias::new("following-broker").expect("a valid alias")),
            TenantRef::UnnamedDefault,
        ),
        &settings(FederationConfig::default()),
    )
    .expect("the service builds")
}

/// `query` forwarded under `split`.
async fn forwarded(service: &FederationService, query: &str, split: SplitEntities) -> ForwardReadOutcome<ForwardedTemporalEntities> {
    let budget = ResultBudget::new(service.result_limits());
    forwarded_as(service, query, split, SourcePaging::Walk(&budget)).await
}

/// `query` forwarded under `split`, the answers read as `paging` says.
async fn forwarded_as(
    service: &FederationService,
    query: &str,
    split: SplitEntities,
    paging: SourcePaging<'_>,
) -> ForwardReadOutcome<ForwardedTemporalEntities> {
    let query: TemporalQueryParameters = form::from_str(query).expect("a valid temporal query");
    service
        .forward_temporal_query(
            &ContextTarget::Live,
            ForwardTemporalQueryRequest {
                client_query: &query,
                split,
                context: &ContextSpec::none(),
                operation: ForwardingOperation::QueryTemporalEntity,
                triggering: TriggeringRequest::default(),
                csf: None,
                geo: None,
                mode_filter: CsrModeFilter::All,
                reach: SourceReach::Every,
                entity_map: EntityMapInUse::None,
                paging,
                refused: RefusedAggregate::Reported,
            },
        )
        .await
        .expect("the query is forwarded")
}

/// The query string of every request `source` received at `path`.
async fn asked(source: &MockServer, path: &str) -> Vec<String> {
    let requests = received(source).await;
    let at_path = requests.iter().filter(|request| request.url.path() == path);
    at_path.map(|request| request.url.query().unwrap_or_default().to_owned()).collect()
}

fn entities(answer: &ForwardedTemporalEntities) -> Vec<String> {
    answer.entities.iter().filter_map(TemporalHistory::id).map(ToString::to_string).collect()
}

/// Clause 5.7.4.4: a source that serves the extension is sent the `q` with the
/// join it is read under, as deep as the `q` and no deeper, and its Sensor is
/// read without the Room the join nests. One that does not would refuse it, so
/// it is not sent the query, and is named in a warning (clause 6.3.17).
#[tokio::test]
async fn a_q_that_follows_a_relationship_goes_to_the_sources_that_serve_it() {
    let (serving, standard) = (
        source("serving", &[TEMPORAL_LINKED_RETRIEVAL_TOKEN]).await,
        source("standard", &["cursorPagination/0.1"]).await,
    );
    let service = service(vec![registration("serving", &serving), registration("standard", &standard)]);

    let outcome = forwarded(&service, HOPS, SplitEntities::Complete).await;

    let sent = asked(&serving, QUERY_PATH).await;
    let [sent] = sent.as_slice() else {
        panic!("one query: {sent:?}");
    };
    assert!(
        sent.contains("q=room%7Bbuilding%7Blevel%7D%7D%3E5&join=inline&joinLevel=2") && !sent.contains("flat"),
        "{sent}"
    );
    assert_eq!(asked(&standard, QUERY_PATH).await, Vec::<String>::new());

    let of = |name: &str| {
        outcome
            .results
            .iter()
            .find(|answer| answer.registration_id == Some(registered(name)))
            .expect("an entry")
    };
    assert_eq!(
        (entities(of("serving")), of("serving").warnings.len()),
        (vec!["urn:ngsi-ld:Sensor:serving".to_owned()], 0)
    );
    let [warning] = of("standard").warnings.as_slice() else {
        panic!("one warning");
    };
    assert_eq!(warning.code(), WarnCode::MiscellaneousPersistentWarning);
    assert!(
        warning.to_string().contains("urn:ngsi-ld:ContextSourceRegistration:standard was not asked"),
        "{warning}"
    );
    assert_eq!((outcome.sources.registrations, outcome.sources.failing), (2, vec![registered("standard")]));
}

/// A source that is alone and is not asked leaves the warning, not an answer
/// that looks complete.
#[tokio::test]
async fn a_source_left_out_alone_is_named_too() {
    let standard = source("standard", &[]).await;
    let service = service(vec![registration("standard", &standard)]);
    let outcome = forwarded(&service, HOPS, SplitEntities::Complete).await;
    assert_eq!(outcome.results.iter().map(|answer| answer.warnings.len()).collect::<Vec<_>>(), [1]);
    assert_eq!(asked(&standard, QUERY_PATH).await, Vec::<String>::new());
}

/// A `q` without a hop asks no source for its identity and is sent without a
/// join, and under split entities the `q` stays here, so every source is asked.
#[tokio::test]
async fn a_query_without_a_hop_to_forward_is_sent_as_it_is() {
    for (query, split) in [
        (
            "type=Sensor&timerel=after&timeAt=2020-01-01T00:00:00Z&q=level%3E5&join=flat&joinLevel=1",
            SplitEntities::Complete,
        ),
        (HOPS, SplitEntities::Split),
    ] {
        let standard = source("standard", &[]).await;
        let service = service(vec![registration("standard", &standard)]);
        let outcome = forwarded(&service, query, split).await;
        assert_eq!(outcome.results.iter().map(entities).collect::<Vec<_>>(), [["urn:ngsi-ld:Sensor:standard"]]);
        assert_eq!(asked(&standard, IDENTITY_PATH).await, Vec::<String>::new());
        let sent = asked(&standard, QUERY_PATH).await;
        assert!(sent.iter().all(|sent| !sent.contains("join")), "{sent:?}");
        assert_eq!(sent.len(), 1);
    }
}

/// The Rooms a `q` over a Relationship reads are the ones its source holds, so what it
/// leaves out of the rest of a history can't be judged here. The answer the source
/// judged stays, as far as it reaches, and a warning says that it stops there.
#[tokio::test]
async fn a_history_cut_short_under_a_followed_relationship_stays_as_its_source_judged_it() {
    let serving = MockServer::builder().start().await;
    let identity = json!({
        "id": "urn:ngsi-ld:ContextSourceIdentity:serving",
        "type": "ContextSourceIdentity",
        "contextSourceAlias": "serving",
        "contextSourceUptime": "PT1H",
        "contextSourceTimeAt": "2024-01-01T00:00:00Z",
        "contextSourceExtras": {"extensions": [TEMPORAL_LINKED_RETRIEVAL_TOKEN]}
    });
    answer_in_turn(&serving, "GET", IDENTITY_PATH, [answer(&identity)]).await;
    let sensor = json!([{
        "id": "urn:ngsi-ld:Sensor:serving",
        "type": "Sensor",
        "room": [{"type": "Relationship", "object": "urn:ngsi-ld:Room:1", "observedAt": "2020-01-02T00:00:00Z"}]
    }]);
    let cut = ResponseTemplate::new(StatusCode::PARTIAL_CONTENT)
        .set_body_raw(sonic_rs::to_vec(&sensor).expect("the answer serializes"), "application/json")
        .insert_header("Content-Range", "DateTime 2020-01-01T00:00:00Z-2020-01-02T00:00:00Z/*");
    answer_in_turn(&serving, "GET", QUERY_PATH, [cut]).await;
    let service = service(vec![registration("serving", &serving)]);
    let (entities, instances) = (ResultBudget::new(service.result_limits()), InstanceBudget::new(service.max_query_instances()));
    let paging = SourcePaging::WalkHistory {
        budget: HistoryBudget {
            entities: &entities,
            instances: &instances,
        },
        scope: ScopeStanding::LeftOut,
    };

    let outcome = forwarded_as(&service, HOPS, SplitEntities::Complete, paging).await;

    let [answer] = outcome.results.as_slice() else {
        panic!("one source answers");
    };
    assert_eq!(answer.entities.iter().map(TemporalHistory::instance_count).collect::<Vec<_>>(), [1]);
    assert_eq!(
        (answer.warnings.as_slice(), answer.partial_pages.len()),
        ([history_cut_short(&registered("serving"))].as_slice(), 1)
    );
    assert_eq!(outcome.sources.unfiltered, Vec::<usize>::new());
    assert_eq!(asked(&serving, QUERY_PATH).await.len(), 1);
}
