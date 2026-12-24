//! A Context Source several registrations lead to is sent each different read
//! once, and every registration reads the answer as its own.

use crate::{
    FederationService,
    cooldown::FailureScope,
    fixed_registration_store::{FixedRegistrationStore, offline_service_over},
    forwarded_query::client_query::{ClientQuery, TemporalTraversal},
    incomplete_answer::{FRUITLESS_PARTS, history_without_end, page_repeated},
    instance_budget::InstanceBudget,
    mock_source::{answer_in_turn, endpoint, received},
    operation::ForwardingOperation,
    outcome::{ForwardReadOutcome, ForwardedEntities, ForwardedTemporalEntities},
    refused_aggregate::RefusedAggregate,
    request::{
        CsrModeFilter,
        DiscoveryTarget,
        EntityMapInUse,
        ForwardDiscoveryRequest,
        ForwardQueryRequest,
        ForwardRetrieveRequest,
        ForwardTemporalQueryRequest,
        QueryDelivery,
        TriggeringRequest,
    },
    result_budget::ResultBudget,
    source_paging::{HistoryBudget, SourcePaging},
    source_reach::SourceReach,
    split_entities::SplitEntities,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    registration::{ContextSourceRegistration, forwarding_mode::ForwardingMode},
    temporal::temporal_history::TemporalHistory,
};
use andromeda_ngsi_ld_query::temporal::scope_standing::ScopeStanding;
use andromeda_ngsi_ld_request::query::{entity::parameters::EntityQueryParameters, temporal::TemporalQueryParameters};
use http::StatusCode;
use pretty_assertions::assert_eq;
use sonic_rs::{JsonContainerTrait, Value, json};
use std::{sync::Arc, time::Duration};
use wiremock::{MockServer, ResponseTemplate};

const VEHICLE: &str = "urn:ngsi-ld:Vehicle:1";

const HISTORY_PATH: &str = "/ngsi-ld/v1/temporal/entities/urn:ngsi-ld:Vehicle:1";

/// The registration `name` of `source` for the Entity Type `kind`, with `more`
/// members.
fn registration(source: &MockServer, name: &str, kind: &str, more: &Value) -> ContextSourceRegistration {
    let mut document = json!({
        "id": format!("urn:ngsi-ld:ContextSourceRegistration:{name}"),
        "type": "ContextSourceRegistration",
        "endpoint": endpoint(source),
        "operations": ["queryEntity", "retrieveTemporal", "queryTemporal", "retrieveEntityTypes"],
        "information": [{"entities": [{"type": format!("https://uri.etsi.org/ngsi-ld/default-context/{kind}")}]}],
        "status": "ok",
        "createdAt": "2024-01-01T00:00:00Z",
        "modifiedAt": "2024-01-01T00:00:00Z"
    });
    for (member, value) in more.as_object().expect("an object of members") {
        document[member] = value.clone();
    }
    sonic_rs::from_value(&document).expect("a valid registration")
}

/// A forwarding service over `registrations`, and the store that counts what
/// is recorded on them.
fn service_over(registrations: Vec<ContextSourceRegistration>) -> (FederationService, Arc<FixedRegistrationStore>) {
    let store = Arc::new(FixedRegistrationStore::new(registrations));
    (offline_service_over(Arc::clone(&store)), store)
}

fn answer(body: &Value) -> ResponseTemplate {
    ResponseTemplate::new(StatusCode::OK).set_body_raw(sonic_rs::to_vec(body).expect("the answer serializes"), "application/json")
}

fn vehicle() -> Value {
    json!({"id": VEHICLE, "type": "Vehicle", "speed": [{"type": "Property", "value": 12, "observedAt": "2020-01-01T00:00:00Z"}]})
}

/// What the temporal retrieval of the vehicle is answered with.
async fn retrieved(service: &FederationService) -> Vec<ForwardedTemporalEntities> {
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
    let mut answers = outcome.results;
    answers.sort_by_key(|answer| answer.registration_id.as_ref().map(Identifier::to_string));
    answers
}

/// What the query of every vehicle is answered with.
async fn queried(service: &FederationService, delivery: QueryDelivery) -> ForwardReadOutcome<ForwardedEntities> {
    let params: EntityQueryParameters = serde_urlencoded::from_str("type=Vehicle").expect("a valid query");
    let budget = ResultBudget::new(service.result_limits());
    let context = ContextSpec::none();
    let request = || ForwardQueryRequest {
        client_query: ClientQuery::EntityQuery(&params),
        delivery,
        split: SplitEntities::Complete,
        context: &context,
        triggering: TriggeringRequest::default(),
        csf: None,
        geo: None,
        entity_map: EntityMapInUse::None,
        budget: &budget,
    };
    let registrations = service
        .match_query(&ContextTarget::Live, &request())
        .await
        .expect("the registrations match")
        .into_registrations();
    service
        .forward_query(&ContextTarget::Live, request(), registrations)
        .await
        .expect("the query is forwarded")
}

fn warnings(answers: &[ForwardedTemporalEntities]) -> Vec<String> {
    answers.iter().flat_map(|answer| &answer.warnings).map(NgsiLdWarning::to_string).collect()
}

/// Clause 5.7.3.4 forwards to "matching endpoints", and one endpoint stands
/// behind the twelve registrations.
#[tokio::test]
async fn twelve_registrations_of_one_source_ask_it_for_a_history_once() {
    let source = MockServer::start().await;
    answer_in_turn(
        &source,
        "GET",
        HISTORY_PATH,
        [answer(&vehicle()).insert_header("NGSILD-EntityMap", "urn:ngsi-ld:EntityMap:theirs")],
    )
    .await;
    let registrations = (0..12)
        .map(|number| registration(&source, &format!("{number:02}"), &format!("Kind{number}"), &json!({})))
        .collect();
    let (service, store) = service_over(registrations);

    let answers = retrieved(&service).await;

    assert_eq!(received(&source).await.len(), 1);
    assert_eq!(answers.len(), 12);
    for (number, answer) in answers.iter().enumerate() {
        let named = answer.registration_id.as_ref().map(Identifier::to_string);
        assert_eq!(named, Some(format!("urn:ngsi-ld:ContextSourceRegistration:{number:02}")));
        assert_eq!(answer.entities.len(), 1, "{named:?}");
        assert_eq!(
            answer.linked_map.as_ref().map(Identifier::as_str),
            Some("urn:ngsi-ld:EntityMap:theirs"),
            "{named:?}"
        );
    }
    assert_eq!(store.recorded_outcomes(), 12, "each registration counts the request it triggered");
}

/// Whatever the source sees tells two requests apart, so each is sent.
#[tokio::test]
async fn requests_that_differ_in_what_the_source_sees_are_all_sent() {
    for (difference, requests) in [
        (json!({}), 1),
        (json!({"tenant": "fleet"}), 2),
        (json!({"contextSourceInfo": [{"key": "x-api-key", "value": "secret"}]}), 2),
        (json!({"contextSourceInfo": [{"key": "ngsildConformance", "value": "1.5"}]}), 2),
        (json!({"management": {"localOnly": true}}), 2),
        (json!({"management": {"timeout": 9000}}), 1),
        (json!({"mode": "auxiliary"}), 1),
        (
            json!({"information": [{"entities": [{"type": "https://uri.etsi.org/ngsi-ld/default-context/Kind1"}], "propertyNames": ["https://uri.etsi.org/ngsi-ld/default-context/speed"]}]}),
            2,
        ),
    ] {
        let source = MockServer::start().await;
        answer_in_turn(&source, "GET", HISTORY_PATH, [answer(&vehicle())]).await;
        let (service, _) = service_over(vec![
            registration(&source, "one", "Kind0", &json!({})),
            registration(&source, "other", "Kind1", &difference),
        ]);
        let answers = retrieved(&service).await;
        assert_eq!(answers.len(), 2, "{difference}");
        assert_eq!(received(&source).await.len(), requests, "{difference}");
    }
}

/// Clause 4.3.6.2 gives an auxiliary registration's data the last word, which
/// is decided from the mode of the registration and not from the request.
#[tokio::test]
async fn an_answer_is_read_under_the_mode_of_each_registration() {
    let source = MockServer::start().await;
    answer_in_turn(&source, "GET", HISTORY_PATH, [answer(&vehicle())]).await;
    let (service, _) = service_over(vec![
        registration(&source, "auxiliary", "Kind0", &json!({"mode": "auxiliary"})),
        registration(&source, "inclusive", "Kind1", &json!({})),
    ]);
    let answers = retrieved(&service).await;
    assert_eq!(received(&source).await.len(), 1);
    assert_eq!(
        answers.iter().map(|answer| answer.mode).collect::<Vec<_>>(),
        [ForwardingMode::Auxiliary, ForwardingMode::Inclusive]
    );
}

/// Clause 6.3.17: a source that fails is reported for each registration that
/// leads to it, and each is held back for its own failure.
#[tokio::test]
async fn a_failure_counts_for_each_registration() {
    let source = MockServer::start().await;
    answer_in_turn(&source, "GET", HISTORY_PATH, [ResponseTemplate::new(StatusCode::INTERNAL_SERVER_ERROR)]).await;
    let cooling = json!({"management": {"cooldown": 60_000}});
    let (service, store) = service_over(vec![
        registration(&source, "one", "Kind0", &cooling),
        registration(&source, "other", "Kind1", &cooling),
    ]);

    let failed = warnings(&retrieved(&service).await);
    assert_eq!(failed.len(), 2, "{failed:?}");
    assert!(failed.iter().all(|warning| warning.contains("500")), "{failed:?}");
    assert!(failed[0].contains("Registration:one") && failed[1].contains("Registration:other"), "{failed:?}");
    assert_eq!(store.recorded_outcomes(), 2);

    let held_back = warnings(&retrieved(&service).await);
    assert_eq!(held_back.len(), 2, "{held_back:?}");
    assert!(held_back.iter().all(|warning| warning.contains("cooling down")), "{held_back:?}");
    assert_eq!(received(&source).await.len(), 1);
}

/// Clause 5.2.34: a registration that is cooling down answers with a timeout,
/// whoever else asks its source.
#[tokio::test]
async fn a_registration_that_is_cooling_down_reads_no_answer_of_another() {
    let source = MockServer::start().await;
    answer_in_turn(&source, "GET", HISTORY_PATH, [answer(&vehicle())]).await;
    let cooling = registration(&source, "cooling", "Kind0", &json!({"management": {"cooldown": 60_000}}));
    let (service, store) = service_over(vec![cooling.clone(), registration(&source, "sound", "Kind1", &json!({}))]);
    service.cooldowns.record_failure(&cooling, FailureScope::Registration);

    let answers = retrieved(&service).await;

    assert_eq!(answers.iter().map(|answer| answer.entities.len()).collect::<Vec<_>>(), [0, 1]);
    assert_eq!(warnings(&answers).len(), 1);
    assert_eq!(received(&source).await.len(), 1);
    assert_eq!(store.recorded_outcomes(), 1);
}

/// Table 5.2.34-1: the timeout is the registration's own, so the one that waits
/// longer still reads the answer the other gave up on.
#[tokio::test]
async fn each_registration_waits_for_the_answer_as_long_as_its_own_timeout() {
    let source = MockServer::start().await;
    answer_in_turn(&source, "GET", HISTORY_PATH, [answer(&vehicle()).set_delay(Duration::from_millis(600))]).await;
    let (service, _) = service_over(vec![
        registration(&source, "impatient", "Kind0", &json!({"management": {"timeout": 50}})),
        registration(&source, "patient", "Kind1", &json!({"management": {"timeout": 20_000}})),
    ]);
    let answers = retrieved(&service).await;
    assert_eq!(answers.iter().map(|answer| answer.entities.len()).collect::<Vec<_>>(), [0, 1]);
    let given_up = warnings(&answers);
    assert!(given_up.len() == 1 && given_up[0].contains("no response within 50ms"), "{given_up:?}");
    assert_eq!(received(&source).await.len(), 1);
}

/// Clause 5.5.9.1: every page is a request of its own, and each is sent once.
#[tokio::test]
async fn the_pages_of_an_answer_are_each_asked_for_once() {
    let source = MockServer::start().await;
    let named = |number: u32| json!([{"id": format!("urn:ngsi-ld:Vehicle:{number}"), "type": "Vehicle"}]);
    let next = |offset: u32| format!("<{}ngsi-ld/v1/entities?type=Vehicle&offset={offset}>; rel=\"next\"", endpoint(&source));
    answer_in_turn(
        &source,
        "GET",
        "/ngsi-ld/v1/entities",
        [
            answer(&named(1)).insert_header("link", next(1)),
            answer(&named(2)).insert_header("link", next(2)),
            answer(&named(3)),
        ],
    )
    .await;
    let (service, store) = service_over((0..3).map(|number| registration(&source, &number.to_string(), "Vehicle", &json!({}))).collect());

    let outcome = queried(&service, QueryDelivery::Query).await;

    assert_eq!(received(&source).await.len(), 3);
    assert_eq!(outcome.results.iter().map(|answer| answer.entities.len()).collect::<Vec<_>>(), [3, 3, 3]);
    assert_eq!(store.recorded_outcomes(), 9);
}

/// What the walk of every vehicle's history over an open window is answered with.
async fn walked(service: &FederationService) -> ForwardReadOutcome<ForwardedTemporalEntities> {
    let query: TemporalQueryParameters =
        serde_urlencoded::from_str("type=Vehicle&timerel=after&timeAt=2019-01-01T00:00:00Z&format=aggregatedValues&aggrMethods=max")
            .expect("a valid temporal query");
    let budget = ResultBudget::new(service.result_limits());
    let instances = InstanceBudget::new(service.max_query_instances());
    service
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
                paging: SourcePaging::WalkHistory {
                    budget: HistoryBudget {
                        entities: &budget,
                        instances: &instances,
                    },
                    scope: ScopeStanding::LeftOut,
                },
                refused: RefusedAggregate::Reported,
            },
        )
        .await
        .expect("the query is forwarded")
}

/// Clause 6.3.10: the rest of a history a source cut short is asked for from
/// where it stopped, once for the registrations that read it.
#[tokio::test]
async fn a_history_is_walked_to_its_end_once() {
    let source = MockServer::start().await;
    let page = |day: u32| json!([{"id": VEHICLE, "type": "Vehicle", "speed": [{"type": "Property", "value": day, "observedAt": format!("2020-01-0{day}T00:00:00Z")}]}]);
    let cut = ResponseTemplate::new(StatusCode::PARTIAL_CONTENT)
        .set_body_raw(sonic_rs::to_vec(&page(1)).expect("the answer serializes"), "application/json")
        .insert_header("Content-Range", "DateTime 2019-01-01T00:00:00Z-2020-01-01T00:00:00Z/*");
    answer_in_turn(&source, "GET", "/ngsi-ld/v1/temporal/entities", [cut, answer(&page(2))]).await;
    let (service, _) = service_over((0..3).map(|number| registration(&source, &number.to_string(), "Vehicle", &json!({}))).collect());
    let outcome = walked(&service).await;
    assert_eq!(received(&source).await.len(), 2);
    let held: Vec<usize> = outcome
        .results
        .iter()
        .flat_map(|answer| &answer.entities)
        .map(TemporalHistory::instance_count)
        .collect();
    assert_eq!(held, [2, 2, 2]);
}

/// Clause 6.3.10: a source that reads a stretch of time for each answer stops short of
/// an open window for ever. It is asked on past a gap, and no further than a number of
/// empty answers in a row.
#[tokio::test]
async fn a_history_without_an_end_is_asked_for_a_bounded_number_of_times() {
    let stretch = |hour: u32, body: &Value| {
        let until = format!("2020-01-{:02}T{:02}:00:00Z", 1 + hour / 24, hour % 24);
        ResponseTemplate::new(StatusCode::PARTIAL_CONTENT)
            .set_body_raw(sonic_rs::to_vec(body).expect("the answer serializes"), "application/json")
            .insert_header("Content-Range", format!("DateTime 2019-01-01T00:00:00Z-{until}/*"))
    };
    let source = MockServer::start().await;
    let gap = 90;
    let answers = (1..400).map(|hour| {
        let read = |at: &str| json!([{"id": VEHICLE, "type": "Vehicle", "speed": [{"type": "Property", "value": 12, "observedAt": at}]}]);
        let body = match hour {
            1 => read("2020-01-01T00:30:00Z"),
            hour if hour == gap => read("2020-01-04T17:30:00Z"),
            _ => json!([]),
        };
        stretch(hour, &body)
    });
    answer_in_turn(&source, "GET", "/ngsi-ld/v1/temporal/entities", answers).await;
    let (service, _) = service_over(vec![registration(&source, "a", "Vehicle", &json!({}))]);
    let outcome = walked(&service).await;
    let asked = u32::try_from(received(&source).await.len()).expect("a small number");
    assert_eq!(asked, gap + FRUITLESS_PARTS);
    let warnings: Vec<&NgsiLdWarning> = outcome.results.iter().flat_map(|answer| &answer.warnings).collect();
    let registration: Identifier = "urn:ngsi-ld:ContextSourceRegistration:a".parse().expect("a valid identifier");
    assert_eq!(warnings, [&history_without_end(&registration)]);
}

/// A source that disregards the window answers the same instance whatever is left of it,
/// and says each time that it stopped later. Nothing it is asked again brings more.
#[tokio::test]
async fn a_source_that_answers_the_same_instance_again_is_asked_no_further() {
    let source = MockServer::start().await;
    let answers = (2..60).map(|minute| {
        ResponseTemplate::new(StatusCode::PARTIAL_CONTENT)
            .set_body_raw(sonic_rs::to_vec(&json!([vehicle()])).expect("the answer serializes"), "application/json")
            .insert_header("Content-Range", format!("DateTime 2019-01-01T00:00:00Z-2020-01-01T00:{minute:02}:00Z/*"))
    });
    answer_in_turn(&source, "GET", "/ngsi-ld/v1/temporal/entities", answers).await;
    let (service, _) = service_over(vec![registration(&source, "a", "Vehicle", &json!({}))]);
    let outcome = walked(&service).await;
    assert_eq!(received(&source).await.len(), 2);
    let warnings: Vec<&NgsiLdWarning> = outcome.results.iter().flat_map(|answer| &answer.warnings).collect();
    let registration: Identifier = "urn:ngsi-ld:ContextSourceRegistration:a".parse().expect("a valid identifier");
    assert_eq!(warnings, [&page_repeated(&registration)]);
    let held = outcome.results.iter().flat_map(|answer| &answer.entities).map(TemporalHistory::instance_count);
    assert_eq!(held.collect::<Vec<_>>(), [1]);
}

/// Clause 6.23: the body of a batch query is part of what the source sees.
#[tokio::test]
async fn a_batch_query_is_sent_once_for_each_different_body() {
    let source = MockServer::start().await;
    let page = json!([{"id": VEHICLE, "type": "Vehicle"}]);
    answer_in_turn(
        &source,
        "POST",
        "/ngsi-ld/v1/entityOperations/query",
        [answer(&page), answer(&page), answer(&json!([]))],
    )
    .await;
    let batch = |mut more: Value| {
        more["operations"] = json!(["queryBatch"]);
        more
    };
    let narrowed = json!({"information": [{
        "entities": [{"type": "https://uri.etsi.org/ngsi-ld/default-context/Vehicle"}],
        "propertyNames": ["https://uri.etsi.org/ngsi-ld/default-context/speed"]
    }]});
    let (service, _) = service_over(vec![
        registration(&source, "one", "Vehicle", &batch(json!({}))),
        registration(&source, "other", "Vehicle", &batch(json!({}))),
        registration(&source, "narrowed", "Vehicle", &batch(narrowed)),
    ]);
    let outcome = queried(&service, QueryDelivery::Batch).await;
    assert_eq!(outcome.results.iter().map(|answer| answer.entities.len()).collect::<Vec<_>>(), [1, 1, 1]);
    let bodies: Vec<Vec<u8>> = received(&source).await.into_iter().map(|request| request.body).collect();
    assert_eq!(bodies.len(), 4, "two pages of each of two bodies");
}

/// Clause 5.7.5.4: a source is asked for its types once, whichever types its
/// registrations name.
#[tokio::test]
async fn a_discovery_query_is_sent_a_source_once() {
    let source = MockServer::start().await;
    let types = json!({"id": "urn:ngsi-ld:EntityTypeList:1", "type": "EntityTypeList", "typeList": ["Vehicle"]});
    answer_in_turn(&source, "GET", "/ngsi-ld/v1/types", [answer(&types)]).await;
    let (service, _) = service_over(
        (0..3)
            .map(|number| registration(&source, &number.to_string(), &format!("Kind{number}"), &json!({})))
            .collect(),
    );
    let answers = service
        .forward_discovery_query(
            &ContextTarget::Live,
            ForwardDiscoveryRequest {
                target: DiscoveryTarget::Types,
                query_string: "",
                context: &ContextSpec::none(),
                operation: ForwardingOperation::RetrieveEntityTypes,
                triggering: TriggeringRequest::default(),
            },
        )
        .await;
    assert_eq!(received(&source).await.len(), 1);
    assert_eq!(answers.len(), 3);
    assert!(answers.iter().all(|answer| answer.body.is_some()));
}
