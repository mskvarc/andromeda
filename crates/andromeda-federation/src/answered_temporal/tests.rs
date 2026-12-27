use crate::{
    fixed_registration_store::offline_service,
    forwarded_query::client_query::ClientQuery,
    matched_sources::MatchedSources,
    outcome::{ForwardGetOutcome, ForwardReadOutcome, ForwardedResponse, ForwardedTemporalEntities},
    received_temporal_answer::ReceivedTemporalAnswer,
    source_continuation::SourceContinuation,
    temporal_answer_reading::ReadTemporalEntity,
};
use andromeda_http_headers::ngsild_warning::{NgsiLdWarning, WarnCode};
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, attribute_name::AttributeName, time_prop::TimeProp};
use andromeda_ngsi_ld_model::{
    entity_type::EntityTypeValue,
    registration::ContextSourceRegistration,
    temporal::{temporal_body::EvolutionShape, temporal_history::TemporalHistory},
};
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use bytes::Bytes;
use chrono::Timelike;
use pretty_assertions::assert_eq;
use sonic_rs::{Value, json};

fn registration() -> ContextSourceRegistration {
    sonic_rs::from_value(&json!({
        "id": "urn:ngsi-ld:ContextSourceRegistration:1",
        "type": "ContextSourceRegistration",
        "endpoint": "https://peer.example.org",
        "information": [{"entities": [{"type": "Vehicle"}]}],
        "createdAt": "2024-01-01T00:00:00Z",
        "modifiedAt": "2024-01-01T00:00:00Z"
    }))
    .expect("valid registration")
}

fn context(terms: &Value) -> ContextSpec {
    ContextSpec::from_body(JsonLiteral::admit(&terms.to_string()).expect("an admissible literal"))
}

/// What one source answering `body` under `naming` contributes to a client
/// whose context is `client`, read into the model.
async fn answered(body: &str, naming: ContextSpec, client: &ContextSpec) -> ForwardedTemporalEntities {
    answered_to(EvolutionShape::Instances, body, naming, client).await
}

/// What [`answered`] reads, of a source asked for `asked`.
async fn answered_to(asked: EvolutionShape, body: &str, naming: ContextSpec, client: &ContextSpec) -> ForwardedTemporalEntities {
    answered_over(TimeProp::Observed, asked, body, (naming, client)).await
}

/// What [`answered_to`] reads, of a read on `timeproperty` that asks for averages.
async fn answered_over(timeproperty: TimeProp, asked: EvolutionShape, body: &str, (naming, client): (ContextSpec, &ContextSpec)) -> ForwardedTemporalEntities {
    let registration = registration();
    let outcome = ForwardGetOutcome::Success(ForwardedResponse {
        body: Bytes::copy_from_slice(body.as_bytes()).into(),
        naming: Box::new(naming),
        warnings: Vec::new(),
        entity_map: None,
        continuation: SourceContinuation::Complete,
        partial_page: None,
    });
    let page = crate::FederationService::received_temporal_answer(&registration, outcome);
    let service = offline_service(Vec::new());
    let results = match page.answer {
        Some(answer) => vec![service.read_temporal_answer(answer, asked).await],
        None => Vec::new(),
    };
    let received: ForwardReadOutcome<ReceivedTemporalAnswer<ReadTemporalEntity>> = ForwardReadOutcome {
        results,
        sources: MatchedSources::default(),
    };
    let asked = TemporalQueryParameters {
        timeproperty: Some(timeproperty),
        aggr_methods: Some(vec![AggrMethod::Avg]),
        ..TemporalQueryParameters::default()
    };
    service
        .answered_temporal(received, client, ClientQuery::TemporalQuery(&asked))
        .await
        .results
        .pop()
        .expect("one answer")
}

fn ids(answer: &ForwardedTemporalEntities) -> Vec<String> {
    answer.entities.iter().filter_map(|history| history.id().map(ToString::to_string)).collect()
}

fn speed_instances(history: &TemporalHistory) -> usize {
    let TemporalHistory::Instances(document) = history else {
        panic!("a history of instances");
    };
    document.instances().filter(|(name, _)| name.as_str().ends_with("speed")).count()
}

/// An answer spelled under the core context reads every name expanded.
#[tokio::test]
async fn a_received_temporal_entity_is_expanded_under_its_source_context() {
    let answer = answered(
        r#"[{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","speed":[{"type":"Property","value":50,"observedAt":"2020-01-01T00:00:00Z"}]}]"#,
        ContextSpec::core_only(),
        &ContextSpec::core_only(),
    )
    .await;
    assert_eq!(ids(&answer), vec!["urn:ngsi-ld:Vehicle:1"]);
    assert_eq!(speed_instances(&answer.entities[0]), 1);
    assert_eq!(answer.warnings, Vec::<NgsiLdWarning>::new());
}

/// An entity carrying its own `@context` is read under it, not under the
/// context the answer is spelled in.
#[tokio::test]
async fn the_entity_context_wins_over_the_forwarding_context() {
    let answer = answered(
        r#"[{"@context":{"spd":"https://x.example/speed"},"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","spd":[{"type":"Property","value":50,"observedAt":"2020-01-01T00:00:00Z"}]}]"#,
        ContextSpec::core_only(),
        &ContextSpec::core_only(),
    )
    .await;
    let TemporalHistory::Instances(document) = &answer.entities[0] else {
        panic!("a history of instances");
    };
    assert!(document.instances().any(|(name, _)| name.as_str() == "https://x.example/speed"), "{document:?}");
}

/// The pages a source answered one entity in are put together, an instance
/// both pages carry counting once.
#[tokio::test]
async fn the_pages_of_one_entity_are_put_together() {
    let page = |instances: &str| format!(r#"{{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","speed":[{instances}]}}"#);
    let first = r#"{"type":"Property","value":1,"observedAt":"2020-01-01T00:00:00Z","instanceId":"urn:ngsi-ld:i:1"}"#;
    let second = r#"{"type":"Property","value":2,"observedAt":"2020-01-02T00:00:00Z","instanceId":"urn:ngsi-ld:i:2"}"#;
    let body = format!("[{},{}]", page(first), page(&format!("{first},{second}")));
    let answer = answered(&body, ContextSpec::core_only(), &ContextSpec::core_only()).await;
    assert_eq!(ids(&answer), vec!["urn:ngsi-ld:Vehicle:1"]);
    assert_eq!(speed_instances(&answer.entities[0]), 2);
}

/// Clause 6.3.10 has a page go on from the one before it, so two instances of the
/// same value and the same `observedAt`, recorded at two times, are two where the
/// pages are cut on `createdAt`. The one at the instant they meet at is one.
#[tokio::test]
async fn two_alike_instances_on_two_pages_of_one_source_are_two() {
    let page = |created: &[u32]| {
        let speed: Vec<Value> = created
            .iter()
            .map(|day| {
                let created = format!("2020-02-{day:02}T00:00:00Z");
                json!({"type": "Property", "value": 1, "observedAt": "2020-01-01T00:00:00Z", "createdAt": created, "modifiedAt": created})
            })
            .collect();
        json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "speed": speed})
    };
    let body = json!([page(&[1, 2]), page(&[2, 3])]).to_string();
    let core = ContextSpec::core_only();
    for (timeproperty, held) in [(TimeProp::Created, 3), (TimeProp::Modified, 3), (TimeProp::Observed, 2)] {
        let answer = answered_over(timeproperty, EvolutionShape::Instances, &body, (ContextSpec::core_only(), &core)).await;
        assert_eq!(speed_instances(&answer.entities[0]), held, "{timeproperty}");
    }
}

/// Every page of a history carries its Scopes, and a resumed one the instances
/// at the instant it opens at (clause 6.3.10). A source that names neither by an
/// `instanceId` answers them again all the same, and two readings of one instant
/// stay two.
#[tokio::test]
async fn what_a_resumed_page_repeats_without_an_instance_id_counts_once() {
    let page = |instances: &[(u32, u32)]| {
        let speed: Vec<Value> = instances
            .iter()
            .map(|(value, day)| json!({"type": "Property", "value": value, "observedAt": format!("2020-01-{day:02}T00:00:00Z")}))
            .collect();
        let scope = json!([
            {"type": "Property", "value": "/a", "observedAt": "2020-01-01T00:00:00Z"},
            {"type": "Property", "value": "/b", "observedAt": "2020-01-03T00:00:00Z"}
        ]);
        json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "scope": scope, "speed": speed})
    };
    let body = json!([page(&[(1, 1), (2, 2), (2, 2)]), page(&[(2, 2), (2, 2), (3, 3)])]).to_string();
    let answer = answered(&body, ContextSpec::core_only(), &ContextSpec::core_only()).await;
    assert_eq!(speed_instances(&answer.entities[0]), 4);
    let TemporalHistory::Instances(document) = &answer.entities[0] else {
        panic!("a history of instances");
    };
    assert_eq!(document.instance_count(), 4 + 2);
}

/// Clause 4.5.7: an `instanceId` names one instance, so of two versions one
/// source answers under it the later observed is the instance (clause
/// 4.5.5.3), and two alike without one are two.
#[tokio::test]
async fn two_versions_of_one_instance_in_an_answer_are_the_later_one() {
    let speed = |value: u32, hour: u32, id: Option<&str>| {
        let mut instance = json!({"type": "Property", "value": value, "observedAt": format!("2020-01-01T{hour:02}:00:00Z")});
        if let Some(id) = id {
            instance["instanceId"] = json!(id);
        }
        instance
    };
    let speeds = [
        speed(1, 20, Some("urn:i:1")),
        speed(2, 8, Some("urn:i:1")),
        speed(3, 9, None),
        speed(3, 9, None),
    ];
    let body = json!([{"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "speed": speeds}]).to_string();
    let answer = answered(&body, ContextSpec::core_only(), &ContextSpec::core_only()).await;
    let TemporalHistory::Instances(document) = &answer.entities[0] else {
        panic!("a history of instances");
    };
    let hours: Vec<u32> = document
        .instances()
        .filter_map(|(_, instance)| instance.instant_on(TimeProp::Observed))
        .map(|instant| instant.hour())
        .collect();
    assert_eq!(hours, [9, 9, 20]);
}

/// An aggregate names no IRI, so it is respelled: each name is expanded under
/// the context the source spelled it in and compacted under the client's.
#[tokio::test]
async fn an_aggregate_is_respelled_in_the_clients_terms() {
    let answer = answered(
        r#"[{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","spd":{"type":"Property","avg":[[2.5,"2020-01-01T00:00:00Z","2020-01-01T01:00:00Z"]]}}]"#,
        context(&json!({"spd": "https://x.example/speed"})),
        &context(&json!({"speed": "https://x.example/speed"})),
    )
    .await;
    let TemporalHistory::Aggregates(entity) = &answer.entities[0] else {
        panic!("a history of aggregates");
    };
    assert_eq!(entity.attrs.keys().map(AttributeName::as_str).collect::<Vec<_>>(), vec!["speed"]);
}

/// Clause 4.5.19.0: `aggrMethods` expresses "the aggregation methods to apply", so
/// what a source answers of another is nobody's question. The periods stay, which
/// say that a method asked for obtained no value.
#[tokio::test]
async fn an_aggregate_keeps_the_methods_it_was_asked_for_alone() {
    let period = json!(["2020-01-01T00:00:00Z", "2020-01-01T01:00:00Z"]);
    let triple = |value: f64| json!([[value, period[0], period[1]]]);
    for (aggregates, kept) in [
        (
            json!({"avg": triple(2.5), "max": triple(3.0), "totalCount": triple(2.0)}),
            vec![AggrMethod::Avg],
        ),
        (json!({"max": triple(3.0), "totalCount": triple(2.0)}), Vec::new()),
    ] {
        let mut speed = aggregates.clone();
        speed["type"] = json!("Property");
        let body = json!([{"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "speed": speed}]).to_string();
        let answer = answered_to(EvolutionShape::Aggregates, &body, ContextSpec::core_only(), &ContextSpec::core_only()).await;
        let [TemporalHistory::Aggregates(entity)] = answer.entities.as_slice() else {
            panic!("a history of aggregates");
        };
        let speed = &entity.attrs["speed"][0];
        let methods: Vec<AggrMethod> = speed.aggregates.iter().map(|aggregate| aggregate.method).collect();
        assert_eq!((methods, speed.periods.len()), (kept, 1), "{aggregates}");
    }
}

/// An entity answered without an attribute among aggregates is one none of
/// whose attributes is aggregated, typed in the client's terms, and one
/// answered so among instances is a history without one.
#[tokio::test]
async fn an_entity_without_an_attribute_is_aggregated_where_aggregates_were_asked_for() {
    let source = context(&json!({"Auto": "https://x.example/Vehicle"}));
    let client = context(&json!({"Car": "https://x.example/Vehicle"}));
    let bare = r#"[{"id":"urn:ngsi-ld:Vehicle:1","type":"Auto"}]"#;
    let aggregated = answered_to(EvolutionShape::Aggregates, bare, source.clone(), &client).await;
    let [TemporalHistory::Aggregates(entity)] = aggregated.entities.as_slice() else {
        panic!("a history of aggregates");
    };
    assert!(entity.is_empty());
    assert_eq!(entity.type_, EntityTypeValue::Single("Car".parse().expect("a type name")));
    let evolution = answered_to(EvolutionShape::Instances, bare, source, &client).await;
    assert_eq!(speed_instances(&evolution.entities[0]), 0);
}

/// One page may hold nothing of an entity another page aggregates, in either
/// order.
#[tokio::test]
async fn the_aggregates_of_one_page_stand_beside_a_page_without_any() {
    let bare = r#"{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle"}"#;
    let aggregates =
        r#"{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","speed":{"type":"Property","avg":[[2.5,"2020-01-01T00:00:00Z","2020-01-01T01:00:00Z"]]}}"#;
    for pages in [[bare, aggregates], [aggregates, bare]] {
        let body = format!("[{}]", pages.join(","));
        let answer = answered_to(EvolutionShape::Aggregates, &body, ContextSpec::core_only(), &ContextSpec::core_only()).await;
        let [TemporalHistory::Aggregates(entity)] = answer.entities.as_slice() else {
            panic!("a history of aggregates");
        };
        assert_eq!(entity.attrs.keys().map(AttributeName::as_str).collect::<Vec<_>>(), vec!["speed"]);
    }
}

/// Clause 4.5.1: an aggregate whose source repeats its one type is of an Entity
/// of one type, which is written as its name.
#[tokio::test]
async fn a_type_a_source_repeats_in_its_aggregate_is_named_once() {
    let answer = answered(
        r#"[{"id":"urn:ngsi-ld:Vehicle:1","type":["Vehicle","Vehicle"],"speed":{"type":"Property","avg":[[2.5,"2020-01-01T00:00:00Z","2020-01-01T01:00:00Z"]]}}]"#,
        ContextSpec::core_only(),
        &ContextSpec::core_only(),
    )
    .await;
    let TemporalHistory::Aggregates(entity) = &answer.entities[0] else {
        panic!("a history of aggregates");
    };
    assert_eq!(entity.type_, EntityTypeValue::Single("Vehicle".parse().expect("a type name")));
}

/// Decision F2: an entity the model cannot hold is refused with a clause 6.3.17
/// warning, the others kept.
#[tokio::test]
async fn an_invalid_temporal_entity_is_refused_with_a_warning() {
    let answer = answered(
        r#"[{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","speed":[{"type":"Property"}]},{"id":"urn:ngsi-ld:Vehicle:2","type":"Vehicle"}]"#,
        ContextSpec::core_only(),
        &ContextSpec::core_only(),
    )
    .await;
    assert_eq!(ids(&answer), vec!["urn:ngsi-ld:Vehicle:2"]);
    assert!(
        matches!(answer.warnings.as_slice(), [warning] if warning.code() == WarnCode::RevalidationFailed),
        "{:?}",
        answer.warnings
    );
}

/// Clause 6.3.17: a `unitCode` a write would refuse is not relayed either.
#[tokio::test]
async fn a_temporal_entity_with_an_unusable_unit_code_is_refused() {
    let answer = answered(
        r#"[{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","speed":[{"type":"Property","value":50,"unitCode":"km/h","observedAt":"2020-01-01T00:00:00Z"}]}]"#,
        ContextSpec::core_only(),
        &ContextSpec::core_only(),
    )
    .await;
    assert_eq!(ids(&answer), Vec::<String>::new());
    assert_eq!(answer.warnings.len(), 1, "{:?}", answer.warnings);
}

/// Clause 6.3.17: the evolutions a source answered that cannot be used are
/// reported with one warning for the source, counting every one of them
/// whichever stage of the reading left it out, and naming none.
#[tokio::test]
async fn three_unusable_temporal_entities_of_one_source_are_reported_with_one_warning_counting_them() {
    let answer = answered(
        r#"[
            {"id":"urn:ngsi-ld:Vehicle:valueless","type":"Vehicle","speed":[{"type":"Property"}]},
            {"id":"urn:ngsi-ld:Vehicle:kmh","type":"Vehicle","speed":[{"type":"Property","value":50,"unitCode":"km/h","observedAt":"2020-01-01T00:00:00Z"}]},
            {"@context":{"bad":{"@id":5}},"id":"urn:ngsi-ld:Vehicle:own-context","type":"Vehicle"},
            {"id":"urn:ngsi-ld:Vehicle:valid","type":"Vehicle"}
        ]"#,
        ContextSpec::core_only(),
        &ContextSpec::core_only(),
    )
    .await;
    assert_eq!(ids(&answer), vec!["urn:ngsi-ld:Vehicle:valid"]);
    assert_eq!(
        answer
            .warnings
            .iter()
            .map(|warning| (warning.code(), warning.text().as_str()))
            .collect::<Vec<_>>(),
        vec![(
            WarnCode::RevalidationFailed,
            "3 of the entities context source urn:ngsi-ld:ContextSourceRegistration:1 answered cannot be used"
        )]
    );
}

/// A body that is no temporal entity document is a warning, not a failure.
#[tokio::test]
async fn a_payload_that_is_not_json_is_a_warning() {
    let answer = answered("<html>", ContextSpec::core_only(), &ContextSpec::core_only()).await;
    assert_eq!(answer.entities.len(), 0);
    assert!(
        matches!(answer.warnings.as_slice(), [warning] if warning.code() == WarnCode::RevalidationFailed),
        "{:?}",
        answer.warnings
    );
}

/// The source context of the evolutions below: `kind` for `@type`, `vals`
/// for `ngsi-ld:hasValues` with the list container the Core `values` has.
fn aliasing_terms() -> Value {
    json!({"kind": "@type", "vals": {"@id": "https://uri.etsi.org/ngsi-ld/hasValues", "@container": "@list"}})
}

/// Clauses 4.4 and 5.5.4: an evolution carrying its own aliasing `@context`
/// and written in the simplified temporal representation reads as the Property
/// it is, with no warning.
#[tokio::test]
async fn an_evolution_under_its_own_aliasing_context_reads_its_instances() {
    let body = json!([{
        "@context": aliasing_terms(),
        "id": "urn:ngsi-ld:Vehicle:1",
        "kind": "Vehicle",
        "speed": {"kind": "Property", "vals": [[20, "2026-01-01T00:00:00Z"], [21, "2026-01-01T01:00:00Z"]]}
    }]);
    let answer = answered(&body.to_string(), ContextSpec::core_only(), &ContextSpec::core_only()).await;
    assert_eq!(ids(&answer), vec!["urn:ngsi-ld:Vehicle:1"]);
    assert_eq!(speed_instances(&answer.entities[0]), 2);
    assert_eq!(answer.warnings, Vec::<NgsiLdWarning>::new());
}

/// An evolution naming no `@context` is read under the aliases of the
/// forwarding context the answer is spelled in.
#[tokio::test]
async fn an_evolution_without_a_context_reads_under_the_forwarding_aliases() {
    let body = json!([{
        "id": "urn:ngsi-ld:Vehicle:1",
        "kind": "Vehicle",
        "speed": {"kind": "Property", "vals": [[20, "2026-01-01T00:00:00Z"]]}
    }]);
    let answer = answered(&body.to_string(), context(&aliasing_terms()), &ContextSpec::core_only()).await;
    assert_eq!(ids(&answer), vec!["urn:ngsi-ld:Vehicle:1"]);
    assert_eq!(speed_instances(&answer.entities[0]), 1);
    assert_eq!(answer.warnings, Vec::<NgsiLdWarning>::new());
}

/// JSON-LD 1.1 section 4.6: a `@set` alias of `@type` writes each type as an
/// array of one, which reads as the type it holds.
#[tokio::test]
async fn an_evolution_under_a_set_container_reads_its_instances() {
    let body = json!([{
        "id": "urn:ngsi-ld:Vehicle:1",
        "kind": ["Vehicle"],
        "speed": [{"kind": ["Property"], "value": 20, "observedAt": "2026-01-01T00:00:00Z"}]
    }]);
    let naming = context(&json!({"kind": {"@id": "@type", "@container": "@set"}}));
    let answer = answered(&body.to_string(), naming, &ContextSpec::core_only()).await;
    assert_eq!(ids(&answer), vec!["urn:ngsi-ld:Vehicle:1"]);
    assert_eq!(speed_instances(&answer.entities[0]), 1);
    assert_eq!(answer.warnings, Vec::<NgsiLdWarning>::new());
}

/// A term for `ngsi-ld:hasValues` without a list container redefines the
/// Core `values`: JSON-LD 1.1 expansion flattens the pairs under it into one
/// set of values, which is no temporal evolution. The evolution is left out
/// with a clause 6.3.17 warning.
#[tokio::test]
async fn an_evolution_under_a_term_for_has_values_without_a_list_container_is_refused_with_a_warning() {
    let body = json!([{
        "id": "urn:ngsi-ld:Vehicle:1",
        "kind": "Vehicle",
        "speed": {"kind": "Property", "vals": [[20, "2026-01-01T00:00:00Z"], [21, "2026-01-01T01:00:00Z"]]}
    }]);
    let naming = context(&json!({"kind": "@type", "vals": "https://uri.etsi.org/ngsi-ld/hasValues"}));
    let answer = answered(&body.to_string(), naming, &ContextSpec::core_only()).await;
    assert_eq!(ids(&answer), Vec::<String>::new());
    assert!(
        matches!(answer.warnings.as_slice(), [warning] if warning.code() == WarnCode::RevalidationFailed),
        "{:?}",
        answer.warnings
    );
}

/// An evolution invalid under the context it was written in is still left out
/// with a clause 6.3.17 warning, its sibling kept.
#[tokio::test]
async fn an_evolution_invalid_under_its_aliasing_context_is_refused_with_a_warning() {
    let body = json!([
        {"id": "urn:ngsi-ld:Vehicle:1", "kind": "Vehicle", "speed": [{"kind": "Property", "observedAt": "2026-01-01T00:00:00Z"}]},
        {"id": "urn:ngsi-ld:Vehicle:2", "kind": "Vehicle", "speed": [{"kind": "Property", "value": 1, "observedAt": "2026-01-01T00:00:00Z"}]}
    ]);
    let answer = answered(&body.to_string(), context(&aliasing_terms()), &ContextSpec::core_only()).await;
    assert_eq!(ids(&answer), vec!["urn:ngsi-ld:Vehicle:2"]);
    assert!(
        matches!(answer.warnings.as_slice(), [warning] if warning.code() == WarnCode::RevalidationFailed),
        "{:?}",
        answer.warnings
    );
}

/// What a peer's answer to a temporal query makes of every attribute member
/// shape written as the one instance of a history (clause 6.3.17): an entity
/// read typed keeps its sibling company, one refused is dropped with one
/// `111 Revalidation Failed` warning while its sibling is kept.
mod shapes {
    use crate::answered_temporal::tests::{answered, ids};
    use andromeda_http_headers::ngsild_warning::{NgsiLdWarning, WarnCode};
    use andromeda_jsonld::context_spec::ContextSpec;
    use sonic_rs::{JsonValueMutTrait, Value, json};

    /// What a route makes of a member written in one shape.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Verdict {
        /// The entity carrying the member is read and kept.
        Typed,
        /// The entity carrying the member is dropped with one `111 Revalidation
        /// Failed` warning (clause 6.3.17).
        Refused,
    }

    /// The history `member` is the one instance of, observed once.
    fn history(member: &str) -> Value {
        let mut instance: Value = sonic_rs::from_str(member).expect("the member is JSON");
        if let Some(members) = instance.as_object_mut() {
            members.insert("observedAt", json!("2020-01-01T00:00:00Z"));
        }
        json!([instance])
    }

    /// Assert what an answer carrying the history of `member` beside a valid
    /// sibling makes of it.
    async fn assert_verdict(member: &str, verdict: Verdict) {
        let body = json!([
            {"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "attr": history(member)},
            {"id": "urn:ngsi-ld:Vehicle:2", "type": "Vehicle", "speed": [{"type": "Property", "value": 1, "observedAt": "2020-01-01T00:00:00Z"}]}
        ]);
        let answer = answered(&body.to_string(), ContextSpec::core_only(), &ContextSpec::core_only()).await;
        match verdict {
            Verdict::Typed => {
                pretty_assertions::assert_eq!(ids(&answer), vec!["urn:ngsi-ld:Vehicle:1", "urn:ngsi-ld:Vehicle:2"]);
                pretty_assertions::assert_eq!(answer.warnings, Vec::<NgsiLdWarning>::new());
            }
            Verdict::Refused => {
                pretty_assertions::assert_eq!(ids(&answer), vec!["urn:ngsi-ld:Vehicle:2"]);
                assert!(
                    matches!(answer.warnings.as_slice(), [warning] if warning.code() == WarnCode::RevalidationFailed),
                    "{:?}",
                    answer.warnings
                );
            }
        }
    }

    /// One test per shape, named after it: `member` written under the Core
    /// `@context`, with what this route makes of it.
    macro_rules! shape_tests {
        ($($(#[$doc:meta])* $test:ident: $member:literal => $verdict:ident),+ $(,)?) => {
            $(
                $(#[$doc])*
                #[tokio::test]
                async fn $test() {
                    assert_verdict($member, Verdict::$verdict).await;
                }
            )+
        };
    }

    shape_tests! {
        /// Clause 4.5.0 uses the NGSI-LD Null as the value of a deleted `GeoProperty`
        /// in a notification and a temporal representation; clause 5.5.4 refuses it
        /// elsewhere outside a merge.
        a_geoproperty_whose_value_is_the_null: r#"{"type": "GeoProperty", "value": "urn:ngsi-ld:null"}"# => Typed,
        /// Clause 4.5.2.2 requires the value member; clause 5.5.12 lets a merge keep
        /// the value held.
        an_instance_without_its_value: r#"{"type": "Property"}"# => Refused,
        /// Clause 4.4: `@type` stands for `type`.
        an_instance_spelled_with_keywords: r#"{"@type": "Property", "value": 1}"# => Typed,
    }
}
