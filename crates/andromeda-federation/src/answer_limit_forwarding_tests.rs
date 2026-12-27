//! What a source answers past a limit is left out, and everything else is read
//! as before (clauses 6.3.2 and 6.3.17).

use crate::{
    FederationService,
    acted_on_answer::ActedOnAnswer,
    answer_body::AnswerBody,
    answer_limits::{AnswerContent, LARGEST_ACKNOWLEDGEMENT},
    answer_refusal::AnswerRefusal,
    entity_map::{EntityMapQuery, ForwardEntityMapRequest},
    expanded_registration_filters::ExpandedRegistrationFilters,
    federation_settings::FederationSettings,
    fixed_registration_store::{FixedRegistrationStore, NoLocalEntities},
    forward_deadline::ForwardDeadline,
    forwarded_query::client_query::{ClientQuery, TemporalTraversal},
    forwarded_write::{ForwardWrite, WritePayload},
    instance_budget::InstanceBudget,
    local_source::LocalSource,
    mock_source::{answer_in_turn, endpoint, received},
    multi_status_body::MultiStatusBody,
    operation::ForwardingOperation,
    operation_answers::holding_answers,
    outcome::{ForwardedWriteOutcome, TransportFailure},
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
    subscription::SubscriptionForward,
};
use andromeda_configuration::{
    human_byte_size::HumanByteSize,
    schema::{
        federation::{FederationConfig, forwarding::ForwardingConfig},
        request_limits::RequestLimitsConfig,
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_http_headers::ngsild_warning::{NgsiLdWarning, WarnCode};
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_lexicon::{context_source_alias::ContextSourceAlias, identifier::Identifier};
use andromeda_ngsi_ld_model::{
    registration::ContextSourceRegistration,
    temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory},
};
use andromeda_ngsi_ld_problem_details::batch_operation::BatchOperationResult;
use andromeda_ngsi_ld_query::temporal::scope_standing::ScopeStanding;
use andromeda_ngsi_ld_request::query::{entity::parameters::EntityQueryParameters, temporal::TemporalQueryParameters};
use andromeda_registration::store::registration_directory::RegistrationDirectory;
use andromeda_tenancy::{context_source_alias::ContextSourceAliases, tenant_ref::TenantRef};
use http::StatusCode;
use pct::form;
use pretty_assertions::assert_eq;
use sonic_rs::{Value, json};
use std::{num::NonZeroUsize, sync::Arc};
use wiremock::{MockServer, ResponseTemplate};

/// The resource a query lands on.
const ENTITIES: &str = "/ngsi-ld/v1/entities";
/// The vehicle the histories and the writes are of.
const VEHICLE: &str = "urn:ngsi-ld:Vehicle:1";

/// The most bytes of one answer under these tests.
const LARGEST: u64 = 2_000;
/// The most bytes of answers held at once.
const IN_FLIGHT: u64 = 3_000;
/// The most JSON values of one answer.
const VALUES: usize = 201;
/// The most JSON values of one entity.
const ENTITY_VALUES: usize = 20;

/// The registration `id` of `Vehicle`, whose source is `source` and is held back
/// after a failure.
fn registration(id: &str, source: &MockServer) -> ContextSourceRegistration {
    sonic_rs::from_value(&json!({
        "id": id,
        "type": "ContextSourceRegistration",
        "endpoint": endpoint(source),
        "mode": "inclusive",
        "operations": ["queryEntity", "retrieveTemporal", "queryTemporal", "deleteEntity", "deleteSubscription", "retrieveEntityTypes", "createEntityMapQueryEntity"],
        "information": [{"entities": [{"type": "https://uri.etsi.org/ngsi-ld/default-context/Vehicle"}]}],
        "management": {"cooldown": 60_000},
        "status": "ok",
        "createdAt": "2024-01-01T00:00:00Z",
        "modifiedAt": "2024-01-01T00:00:00Z"
    }))
    .expect("a valid registration")
}

/// The service under the limits of these tests.
fn service(registrations: Vec<ContextSourceRegistration>) -> FederationService {
    let config = FederationConfig {
        forwarding: ForwardingConfig {
            max_answer_body: HumanByteSize::b(LARGEST),
            max_answers_in_flight: HumanByteSize::b(IN_FLIGHT),
            ..ForwardingConfig::default()
        },
        ..FederationConfig::default()
    };
    let requests = RequestLimitsConfig {
        max_json_values: NonZeroUsize::new(VALUES).expect("a positive limit"),
        max_entity_json_values: NonZeroUsize::new(ENTITY_VALUES).expect("a positive limit"),
        ..RequestLimitsConfig::default()
    };
    service_under(config, &requests, registrations)
}

fn service_under(config: FederationConfig, requests: &RequestLimitsConfig, registrations: Vec<ContextSourceRegistration>) -> FederationService {
    let store = Arc::new(FixedRegistrationStore::new(registrations));
    let census = store.census();
    FederationService::new(
        Arc::clone(&store) as Arc<dyn RegistrationDirectory>,
        store,
        census,
        Arc::new(NoLocalEntities),
        JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds"),
        LocalSource::new(
            ContextSourceAliases::new(ContextSourceAlias::new("limiting-broker").expect("a valid alias")),
            TenantRef::UnnamedDefault,
        ),
        &FederationSettings::configured(config, requests).expect("the settings hold"),
    )
    .expect("the service builds")
}

/// An answer of `body` followed by as many spaces as make it `bytes` long.
fn padded(body: &Value, bytes: u64) -> ResponseTemplate {
    padded_with(StatusCode::OK, body, bytes)
}

/// The same, answered with `status`.
fn padded_with(status: StatusCode, body: &Value, bytes: u64) -> ResponseTemplate {
    let mut text = body.to_string();
    let bytes = usize::try_from(bytes).expect("a small answer");
    assert!(text.len() <= bytes, "{} bytes leave no room for padding", text.len());
    text.push_str(&" ".repeat(bytes - text.len()));
    ResponseTemplate::new(status).set_body_raw(text, "application/json")
}

/// An answer of `body` as it is.
fn answer(body: &Value) -> ResponseTemplate {
    ResponseTemplate::new(StatusCode::OK).set_body_raw(body.to_string(), "application/json")
}

/// The vehicle numbered `number`, its speed as many numbers as `count` says.
fn vehicle(number: usize, count: usize) -> Value {
    json!({
        "id": format!("urn:ngsi-ld:Vehicle:{number}"),
        "type": "Vehicle",
        "speed": {"type": "Property", "value": vec![7; count]}
    })
}

/// What a query for every vehicle is answered with: the identifiers, sorted, and
/// the warnings.
async fn queried(service: &FederationService) -> (Vec<String>, Vec<NgsiLdWarning>) {
    let query: EntityQueryParameters = form::from_str("type=Vehicle").expect("a valid query");
    let budget = ResultBudget::new(service.result_limits());
    let request = ForwardQueryRequest {
        client_query: ClientQuery::EntityQuery(&query),
        delivery: QueryDelivery::Query,
        split: SplitEntities::Complete,
        context: &ContextSpec::none(),
        triggering: TriggeringRequest::default(),
        csf: None,
        geo: None,
        entity_map: EntityMapInUse::None,
        budget: &budget,
    };
    let matched = service.match_query(&ContextTarget::Live, &request).await.expect("the registrations are read");
    let outcome = service
        .forward_query(&ContextTarget::Live, request, matched.into_registrations())
        .await
        .expect("the query is forwarded");
    let mut ids: Vec<String> = outcome
        .results
        .iter()
        .flat_map(|answer| answer.entities.iter().map(|entity| entity.state.id().to_string()))
        .collect();
    ids.sort_unstable();
    (ids, outcome.results.into_iter().flat_map(|answer| answer.warnings).collect())
}

/// The registration whose source goes past the limits.
const PAST: &str = "urn:ngsi-ld:ContextSourceRegistration:past";
/// The registration whose source stays within them.
const WITHIN: &str = "urn:ngsi-ld:ContextSourceRegistration:within";

/// A source answering every query with `past`, beside one that answers with the
/// vehicle 90, and the service that asks both.
async fn beside_another(past: ResponseTemplate) -> (MockServer, MockServer, FederationService) {
    let source = MockServer::builder().start().await;
    answer_in_turn(&source, "GET", ENTITIES, [past]).await;
    let other = MockServer::builder().start().await;
    answer_in_turn(&other, "GET", ENTITIES, [answer(&json!([vehicle(90, 1)]))]).await;
    let service = service(vec![registration(PAST, &source), registration(WITHIN, &other)]);
    (source, other, service)
}

/// Clause 6.3.17: an answer that cannot be used is reported with 111, and the
/// query is answered from what the other source holds. The source is no failing
/// one, so its cooldown holds no later request back.
#[tokio::test]
async fn an_answer_past_a_limit_is_left_out_with_a_warning_and_the_others_are_read() {
    let many = json!((1..=10).map(|number| vehicle(number, if number == 1 { 15 } else { 14 })).collect::<Vec<_>>());
    for (past, setting) in [
        (padded(&json!([vehicle(1, 1)]), LARGEST + 1), "federation.forwarding.max_answer_body"),
        (answer(&many), "request_limits.max_json_values"),
    ] {
        let (source, _other, service) = beside_another(past).await;
        for asked in 1..=2 {
            let (ids, warnings) = queried(&service).await;
            assert_eq!(ids, ["urn:ngsi-ld:Vehicle:90"], "{setting}");
            let [warning] = warnings.as_slice() else {
                panic!("one warning: {warnings:?}");
            };
            assert_eq!(warning.code(), WarnCode::RevalidationFailed);
            let text = warning.text().as_str();
            assert!(text.contains(PAST) && text.contains(setting), "{text}");
            assert_eq!(received(&source).await.len(), asked, "the source is asked again");
        }
    }
}

/// Each vehicle is 20 values: itself, its two names, the attribute, its type, the
/// array and 14 numbers. The array of all ten is the last one the limit admits.
#[tokio::test]
async fn an_answer_at_a_limit_is_read_whole() {
    let ten = json!((1..=10).map(|number| vehicle(number, 14)).collect::<Vec<_>>());
    for (within, held) in [(padded(&json!([vehicle(1, 1)]), LARGEST), 1), (answer(&ten), 10)] {
        let (_source, _other, service) = beside_another(within).await;
        let (ids, warnings) = queried(&service).await;
        assert_eq!(warnings, Vec::new());
        assert_eq!(ids.len(), held + 1, "{ids:?}");
    }
}

/// An entity holding more values than one may is left out alone, also where it
/// names a context only the JSON-LD processor reads.
#[tokio::test]
async fn an_entity_past_the_value_limit_is_left_out_alone() {
    let speed = "https://uri.etsi.org/ngsi-ld/default-context/speed";
    let own = json!({"speed": {"@id": speed, "@context": {"@propagate": false}}});
    for context in [None, Some(own)] {
        let mut large = vehicle(1, ENTITY_VALUES + 1);
        if let Some(context) = context {
            large["@context"] = context;
        }
        let (_source, _other, service) = beside_another(answer(&json!([large, vehicle(2, ENTITY_VALUES)]))).await;
        let (ids, warnings) = queried(&service).await;
        assert_eq!(ids, ["urn:ngsi-ld:Vehicle:2", "urn:ngsi-ld:Vehicle:90"]);
        let [warning] = warnings.as_slice() else {
            panic!("one warning: {warnings:?}");
        };
        assert_eq!(warning.code(), WarnCode::RevalidationFailed);
        assert!(warning.text().as_str().contains("1 of the entities"), "{warning}");
    }
}

/// The instances `counts` of a history, each of as many numbers.
fn history(counts: &[usize]) -> Value {
    let instances: Vec<Value> = counts
        .iter()
        .enumerate()
        .map(|(day, count)| {
            json!({
                "type": "Property",
                "value": vec![7; *count],
                "observedAt": format!("2024-01-{:02}T00:00:00Z", day + 1)
            })
        })
        .collect();
    json!({"id": VEHICLE, "type": "Vehicle", "speed": instances})
}

/// A history grows with every instance recorded, so it may hold more values than
/// an entity, and one instance of it may not.
#[tokio::test]
async fn a_history_is_held_to_the_value_limit_instance_by_instance() {
    for (counts, instances, dropped) in [(vec![ENTITY_VALUES, ENTITY_VALUES, ENTITY_VALUES], 3, 0), (vec![1, ENTITY_VALUES + 1], 0, 1)] {
        let source = MockServer::builder().start().await;
        answer_in_turn(&source, "GET", &format!("/ngsi-ld/v1/temporal/entities/{VEHICLE}"), [answer(&history(&counts))]).await;
        let service = service(vec![registration(PAST, &source)]);
        let id: Identifier = VEHICLE.parse().expect("a valid identifier");
        let params: TemporalQueryParameters = form::from_str("").expect("a valid temporal query");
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
        let [answered] = outcome.results.as_slice() else {
            panic!("one answer");
        };
        let held: usize = answered
            .entities
            .iter()
            .filter_map(|entity| entity.instances())
            .map(TemporalDocument::instance_count)
            .sum();
        assert_eq!((held, answered.warnings.len()), (instances, dropped), "{counts:?}: {:?}", answered.warnings);
    }
}

/// The status of a write is the source's verdict on it whatever its body holds,
/// so it stands without a body that was not read. A 207 alone says nothing: it
/// leaves it to the body what failed.
#[tokio::test]
async fn a_write_whose_answer_is_past_a_limit_stands_on_its_status() {
    let past = LARGEST + 1;
    for (status, expected) in [(204_u16, Some(204)), (200, Some(200)), (409, Some(409)), (207, None)] {
        let source = MockServer::builder().start().await;
        let body = if status == 204 {
            ResponseTemplate::new(204)
        } else {
            ResponseTemplate::new(status).set_body_raw(padded_text(past), "application/json")
        };
        answer_in_turn(&source, "DELETE", &format!("{ENTITIES}/{VEHICLE}"), [body]).await;
        let registration = registration(PAST, &source);
        let service = service(vec![registration.clone()]);
        let outcome = service
            .forward_write(ForwardWrite {
                registration: &registration,
                beside: &[],
                url: Ok(format!("{}{ENTITIES}/{VEHICLE}", source.uri()).parse().expect("a valid URL")),
                method: reqwest::Method::DELETE,
                payload: WritePayload::Empty(&ContextSpec::none()),
                triggering: TriggeringRequest::default(),
                linked_map: None,
                acted_on: ActedOnAnswer::NoErrorAnswer,
                multi_status: MultiStatusBody::of(ForwardingOperation::DeleteEntity),
            })
            .await;
        let is_expected = match expected {
            Some(expected) => matches!(
                &outcome,
                ForwardedWriteOutcome::Completed { status, body: AnswerBody::Absent }
                | ForwardedWriteOutcome::RemoteHttpFailure { status, body: AnswerBody::Absent } if *status == expected
            ),
            None => matches!(
                &outcome,
                ForwardedWriteOutcome::Transport(TransportFailure::AnswerRefused(AnswerRefusal::TooLarge { .. }))
            ),
        };
        assert!(is_expected, "{status}: {outcome:?}");
    }
}

/// A JSON object of `bytes` bytes.
fn padded_text(bytes: u64) -> String {
    let bytes = usize::try_from(bytes).expect("a small answer");
    format!("{{}}{}", " ".repeat(bytes - 2))
}

/// The answers of one query are held until the last source answered, so the
/// second of two that do not fit the budget together is left out. That is no
/// fault of its source, and the next query finds the budget free.
#[tokio::test]
async fn answers_past_the_budget_are_left_out_and_give_it_back() {
    let first = MockServer::builder().start().await;
    answer_in_turn(&first, "GET", ENTITIES, [padded(&json!([vehicle(1, 1)]), 1_900)]).await;
    let second = MockServer::builder().start().await;
    answer_in_turn(&second, "GET", ENTITIES, [padded(&json!([vehicle(2, 1)]), 1_900)]).await;
    let service = service(vec![registration(PAST, &first), registration(WITHIN, &second)]);
    for _ in 0..3 {
        let (ids, warnings) = queried(&service).await;
        assert_eq!(ids.len(), 1, "{ids:?}");
        let [warning] = warnings.as_slice() else {
            panic!("one warning: {warnings:?}");
        };
        assert_eq!(warning.code(), WarnCode::MiscellaneousWarning);
        assert!(warning.text().as_str().contains("federation.forwarding.max_answers_in_flight"), "{warning}");
    }
}

/// Two registrations of one source whose requests don't differ read one answer,
/// and each holds what it reads of it as its own.
#[tokio::test]
async fn each_registration_reading_one_answer_takes_its_room_in_the_budget() {
    for (bytes, unread) in [(800, 0), (1_100, 1)] {
        let source = MockServer::builder().start().await;
        answer_in_turn(&source, "GET", ENTITIES, [padded(&json!([vehicle(1, 1)]), bytes)]).await;
        let service = service(vec![registration(PAST, &source), registration(WITHIN, &source)]);
        for asked in 1..=3 {
            let (_ids, warnings) = queried(&service).await;
            assert_eq!(warnings.len(), unread, "{bytes} bytes: {warnings:?}");
            assert_eq!(received(&source).await.len(), asked);
        }
    }
}

/// Assert that the budget had no room for one answer, and `warnings` say so.
fn assert_no_room(warnings: &[NgsiLdWarning], label: &str) {
    let refused = warnings
        .iter()
        .filter(|warning| warning.text().as_str().contains("max_answers_in_flight"))
        .count();
    assert_eq!(refused, 1, "{label}: {warnings:?}");
}

/// What is made of an answer grows with its values, so two answers of many short
/// values don't fit where two of the same length and few values do.
#[tokio::test]
async fn an_answer_of_many_short_values_takes_more_room_than_its_bytes() {
    let vehicles = |count: usize| Value::from((0..9).map(|number| vehicle(number, count)).collect::<Vec<_>>());
    let bytes = u64::try_from(vehicles(14).to_string().len()).expect("a small answer");
    for (count, read) in [(1, 2), (14, 1)] {
        let mut sources = Vec::new();
        for _ in 0..2 {
            let source = MockServer::builder().start().await;
            answer_in_turn(&source, "GET", ENTITIES, [padded(&vehicles(count), bytes)]).await;
            sources.push(source);
        }
        let service = service(vec![registration(PAST, &sources[0]), registration(WITHIN, &sources[1])]);
        let (ids, warnings) = queried(&service).await;
        assert_eq!((ids.len(), warnings.len()), (9 * read, 2 - read), "{count} numbers each: {warnings:?}");
    }
}

/// The cache keeps an answer outside of the budget, and each request reading it
/// again copies what it reads.
#[tokio::test]
async fn an_answer_read_from_the_cache_takes_its_room_for_each_request() {
    let source = MockServer::builder().start().await;
    answer_in_turn(&source, "GET", ENTITIES, [padded(&json!([vehicle(1, 1)]), 850)]).await;
    let mut cached = registration(PAST, &source);
    cached.access.management = Some(sonic_rs::from_value(&json!({"cacheDuration": "PT1M"})).expect("a valid duration"));
    let service = service(vec![cached]);
    let held = async {
        for reading in 1..=3 {
            assert_eq!(queried(&service).await.0.len(), 1, "reading {reading}");
        }
        let (ids, warnings) = queried(&service).await;
        assert!(ids.is_empty(), "{ids:?}");
        assert_no_room(&warnings, "the fourth reading");
    };
    holding_answers(held).await;
    assert_eq!(queried(&service).await.0.len(), 1);
    assert_eq!(received(&source).await.len(), 1);
}

/// A source that cuts every answer short is asked on for as long as it brings
/// something new, and what it has answered stays in memory meanwhile.
#[tokio::test]
async fn a_resumed_history_holds_the_room_of_every_answer_until_its_end() {
    let source = MockServer::builder().start().await;
    let cut = |day: u32| {
        let observed = format!("2024-01-0{day}T00:00:00Z");
        let page = json!([{"id": VEHICLE, "type": "Vehicle", "speed": [{"type": "Property", "value": day, "observedAt": observed.as_str()}]}]);
        let range = format!("DateTime 2019-01-01T00:00:00Z-{observed}/*");
        padded_with(StatusCode::PARTIAL_CONTENT, &page, 850).insert_header("Content-Range", range)
    };
    answer_in_turn(&source, "GET", "/ngsi-ld/v1/temporal/entities", (1..=9).map(cut)).await;
    let service = service(vec![registration(PAST, &source)]);
    let query: TemporalQueryParameters =
        form::from_str("type=Vehicle&timerel=after&timeAt=2019-01-01T00:00:00Z&format=aggregatedValues&aggrMethods=max").expect("a valid temporal query");
    let (entities, instances) = (ResultBudget::new(service.result_limits()), InstanceBudget::new(service.max_query_instances()));
    let request = ForwardTemporalQueryRequest {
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
                entities: &entities,
                instances: &instances,
            },
            scope: ScopeStanding::LeftOut,
        },
        refused: RefusedAggregate::Reported,
    };
    let outcome = service
        .forward_temporal_query(&ContextTarget::Live, request)
        .await
        .expect("the query is forwarded");
    let [answered] = outcome.results.as_slice() else {
        panic!("one answer");
    };
    assert_no_room(&answered.warnings, "the fourth answer");
    assert_eq!(answered.entities.iter().map(TemporalHistory::instance_count).collect::<Vec<_>>(), [3]);
    assert_eq!(received(&source).await.len(), 4);
}

/// The answer to a forwarded Subscription says that it was placed, or why not. A
/// copy may wait for it longer than any request runs, so little of it is read.
#[tokio::test]
async fn an_answer_to_a_forwarded_subscription_is_read_no_further_than_an_acknowledgement() {
    let largest = u64::try_from(LARGEST_ACKNOWLEDGEMENT).expect("a small answer");
    let remote: Identifier = "urn:ngsi-ld:Subscription:1".parse().expect("a valid identifier");
    for (bytes, is_read) in [(largest, true), (largest + 1, false)] {
        let source = MockServer::builder().start().await;
        let answer = padded(&json!({"title": "gone"}), bytes);
        answer_in_turn(&source, "DELETE", "/ngsi-ld/v1/subscriptions/urn:ngsi-ld:Subscription:1", [answer]).await;
        let registration = registration(PAST, &source);
        let service = service_under(FederationConfig::default(), &RequestLimitsConfig::default(), Vec::new());
        let forward = SubscriptionForward::Delete { remote_id: &remote };
        let outcome = service
            .forward_subscription(&registration, forward, ForwardDeadline::OfRegistration)
            .await
            .outcome;
        let Some(ForwardedWriteOutcome::Completed { status: 200, body }) = outcome else {
            panic!("{bytes} bytes: {outcome:?}");
        };
        assert_eq!(matches!(body, AnswerBody::Text(_)), is_read, "{bytes} bytes");
    }
}

/// Clause 6.3.17: what is discovered at a source past a limit is left out, with a
/// warning that names it.
#[tokio::test]
async fn a_discovery_answer_past_the_limit_is_left_out_with_a_warning() {
    let source = MockServer::builder().start().await;
    answer_in_turn(&source, "GET", "/ngsi-ld/v1/types", [padded(&json!({}), LARGEST + 1)]).await;
    let service = service(vec![registration(PAST, &source)]);
    let request = ForwardDiscoveryRequest {
        target: DiscoveryTarget::Types,
        query_string: "",
        context: &ContextSpec::none(),
        operation: ForwardingOperation::RetrieveEntityTypes,
        triggering: TriggeringRequest::default(),
    };
    let answers = service.forward_discovery_query(&ContextTarget::Live, request).await;
    let [answered] = answers.as_slice() else {
        panic!("one answer");
    };
    assert!(answered.body.is_none());
    let codes: Vec<WarnCode> = answered.warnings.iter().map(NgsiLdWarning::code).collect();
    assert_eq!(codes, [WarnCode::RevalidationFailed], "{:?}", answered.warnings);
}

/// The identifiers of a map and the errors of a write are read out of the text and
/// kept until the request is answered, so they hold on to its room as entities do.
#[tokio::test]
async fn what_is_kept_of_a_map_or_of_the_result_of_a_write_holds_its_room() {
    let source = MockServer::builder().start().await;
    let map = json!({"id": "urn:ngsi-ld:EntityMap:1", "type": "EntityMap", "expiresAt": "2099-01-01T00:00:00Z", "entityMap": {VEHICLE: ["@none"]}});
    answer_in_turn(&source, "GET", "/ngsi-ld/v1/entityMaps", [padded_with(StatusCode::CREATED, &map, 1_900)]).await;
    let updated = json!({"updated": ["speed"], "notUpdated": []});
    answer_in_turn(&source, "PATCH", ENTITIES, [padded_with(StatusCode::MULTI_STATUS, &updated, 1_900)]).await;
    let purged = json!({"success": [VEHICLE], "errors": []});
    answer_in_turn(&source, "DELETE", ENTITIES, [padded_with(StatusCode::MULTI_STATUS, &purged, 1_900)]).await;
    let registration = registration(PAST, &source);
    let service = service(vec![registration.clone()]);

    let query: EntityQueryParameters = form::from_str("type=Vehicle").expect("a valid query");
    let creation = || async {
        let request = ForwardEntityMapRequest {
            query: EntityMapQuery::Entities(&query),
            filters: &ExpandedRegistrationFilters::default(),
            context: &ContextSpec::none(),
            triggering: TriggeringRequest::default(),
        };
        let outcome = service.forward_entity_map_query(request).await.expect("the creation is forwarded");
        outcome.results.iter().map(|map| map.entity_ids.len()).sum::<usize>()
    };
    assert_eq!(holding_answers(async { [creation().await, creation().await] }).await, [1, 0]);
    assert_eq!([creation().await, creation().await], [1, 1]);

    for (method, multi_status) in [
        (reqwest::Method::PATCH, MultiStatusBody::UpdateResult),
        (reqwest::Method::DELETE, MultiStatusBody::BatchResult),
    ] {
        let write = || async {
            let outcome = service
                .forward_write(ForwardWrite {
                    registration: &registration,
                    beside: &[],
                    url: Ok(format!("{}{ENTITIES}", source.uri()).parse().expect("a valid URL")),
                    method: method.clone(),
                    payload: WritePayload::Empty(&ContextSpec::none()),
                    triggering: TriggeringRequest::default(),
                    linked_map: None,
                    acted_on: ActedOnAnswer::NoErrorAnswer,
                    multi_status,
                })
                .await;
            let is_read = matches!(
                &outcome,
                ForwardedWriteOutcome::Completed {
                    status: 207,
                    body: AnswerBody::UpdateResult(_) | AnswerBody::BatchResult(_),
                }
            );
            let has_no_room = matches!(
                &outcome,
                ForwardedWriteOutcome::Transport(TransportFailure::AnswerRefused(AnswerRefusal::NoRoom { .. }))
            );
            assert!(is_read || has_no_room, "{method}: {outcome:?}");
            is_read
        };
        assert_eq!(holding_answers(async { [write().await, write().await] }).await, [true, false], "{method}");
        assert_eq!([write().await, write().await], [true, true], "{method}");
    }
}

/// A forwarded batch and a refused write leave a problem behind that is read out of
/// the text, and it holds on to the text's room.
#[tokio::test]
async fn a_problem_read_out_of_an_answer_holds_its_room() {
    let source = MockServer::builder().start().await;
    let problem = json!({"type": "https://uri.etsi.org/ngsi-ld/errors/InternalError", "title": "failed", "status": 500});
    let batch = json!({"success": [], "errors": [{"entityId": VEHICLE, "error": problem}]});
    answer_in_turn(&source, "GET", "/batch", [padded_with(StatusCode::MULTI_STATUS, &batch, 1_900)]).await;
    answer_in_turn(&source, "GET", "/single", [padded_with(StatusCode::INTERNAL_SERVER_ERROR, &problem, 1_900)]).await;
    let service = service(Vec::new());
    for path in ["batch", "single"] {
        let read = || async {
            let response = reqwest::get(format!("{}/{path}", source.uri())).await.expect("the source answers");
            let Ok(text) = service.client.answers.read(response, AnswerContent::Data).await.expect("the body arrives") else {
                return false;
            };
            let body = AnswerBody::Text(text);
            body.decoded::<BatchOperationResult>().is_some() || body.problem().is_some()
        };
        assert_eq!(holding_answers(async { [read().await, read().await] }).await, [true, false], "{path}");
        assert_eq!([read().await, read().await], [true, true], "{path}");
    }
}
