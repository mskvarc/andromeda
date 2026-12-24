use crate::{
    outcome::ForwardedTemporalEntities,
    partial_page::PartialPage,
    received_fixture::narrowed,
    split_entities::SplitEntities,
    temporal_result::{
        SourceNarrowing,
        emptied_at_a_source,
        join_scope_in_force,
        listed_by_an_answer,
        listed_without_data,
        merge_temporal_query_results,
        merge_temporal_retrieve_results,
    },
};
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_expansion::entity_expansion::EntityExpansion;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time::date_time::NgsiLdDateTime, time_prop::TimeProp};
use andromeda_ngsi_ld_model::{
    received::{ReceivedElement, ReceivedEntities},
    registration::forwarding_mode::ForwardingMode,
    temporal::{
        temporal_body::{EvolutionShape, TemporalBody},
        temporal_document::held_versions::HeldVersions,
        temporal_history::TemporalHistory,
    },
};
use andromeda_ngsi_ld_query::temporal::{
    aggregation_period::AggregationPeriod,
    emptied_entity::EmptiedEntity,
    window::{TemporalWindow, TimeInterval},
};
use andromeda_ngsi_ld_representation::compact_node::context_reading::ContextReading;
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use chrono::{DateTime, Datelike, TimeDelta, Utc};
use pretty_assertions::assert_eq;
use sonic_rs::{Value, json};

/// The holder's history of the entity `document` names, in the expanded form
/// the context-independent merge works on.
async fn history(document: Value) -> TemporalHistory {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("build engine");
    let context = ContextSpec::from_body(
        JsonLiteral::admit(&json!({"speed": "https://example.com/speed", "fuel": "https://example.com/fuel"}).to_string()).expect("an admissible literal"),
    );
    let ReceivedEntities(mut elements) = ReceivedEntities::from_slice(document.to_string().as_bytes()).expect("an answer");
    let Some(ReceivedElement::Read(contextual)) = elements.pop() else {
        panic!("the answer is a temporal entity: {document}");
    };
    let TemporalBody::Evolution(entity) = contextual
        .temporal(ContextReading::keyword_spellings(), EvolutionShape::Instances)
        .expect("the answer reads")
    else {
        panic!("the answer is a Temporal Evolution");
    };
    let expansion = EntityExpansion::prepare(&engine, &context).await.expect("the context resolves");
    TemporalHistory::Instances(expansion.temporal(entity).await.expect("the answer expands"))
}

/// The aggregated history the entity `document` names is answered as.
fn aggregate(document: &Value) -> TemporalHistory {
    let ReceivedEntities(mut elements) = ReceivedEntities::from_slice(document.to_string().as_bytes()).expect("an answer");
    let Some(ReceivedElement::Read(contextual)) = elements.pop() else {
        panic!("the answer is a temporal entity: {document}");
    };
    let TemporalBody::Aggregated(entity) = contextual
        .temporal(ContextReading::keyword_spellings(), EvolutionShape::Aggregates)
        .expect("the answer reads")
    else {
        panic!("the answer is an aggregate: {document}");
    };
    TemporalHistory::Aggregates(entity)
}

fn forwarded(mode: ForwardingMode, entities: Vec<TemporalHistory>) -> ForwardedTemporalEntities {
    ForwardedTemporalEntities {
        registration_id: Some("urn:ngsi-ld:ContextSourceRegistration:test".parse().expect("an identifier")),
        mode,
        entities,
        warnings: Vec::new(),
        linked_map: None,
        partial_pages: Vec::new(),
    }
}

fn id_of(history: &TemporalHistory) -> &str {
    history.id().map(Identifier::as_str).expect("the history names its entity")
}

fn instances(history: &TemporalHistory, attribute: &str) -> usize {
    let TemporalHistory::Instances(document) = history else {
        panic!("a history of instances");
    };
    document.instances().filter(|(name, _)| name.as_str() == attribute).count()
}

/// A read on `observedAt` with no temporal query.
fn observed_unbounded() -> TemporalWindow {
    TemporalWindow::builder().timeproperty(TimeProp::Observed).build()
}

/// A read on `observedAt` over `interval`.
fn observed_within(interval: TimeInterval) -> TemporalWindow {
    TemporalWindow::builder().interval(interval).timeproperty(TimeProp::Observed).build()
}

/// Midnight of `day` of January 2024.
fn january(day: u32) -> DateTime<Utc> {
    format!("2024-01-{day:02}T00:00:00Z").parse::<NgsiLdDateTime>().expect("a valid instant").get()
}

/// The instants of `history`'s speed instances, in the order the merge lists
/// them.
fn speed_instants(history: &TemporalHistory) -> Vec<DateTime<Utc>> {
    let TemporalHistory::Instances(document) = history else {
        panic!("a history of instances");
    };
    document
        .instances()
        .filter(|(name, _)| name.as_str() == SPEED)
        .filter_map(|(_, instance)| instance.instant_on(TimeProp::Observed))
        .collect()
}

const SPEED: &str = "https://example.com/speed";

const FUEL: &str = "https://example.com/fuel";

/// An observation of `member` at `day` of January 2024.
fn observed(value: u32, day: u32, instance: Option<&str>) -> Value {
    let mut instance_member = json!({"type": "Property", "value": value, "observedAt": format!("2024-01-{day:02}T00:00:00Z")});
    if let Some(id) = instance {
        instance_member["instanceId"] = json!(id);
    }
    instance_member
}

/// Clause 4.3.6.2: inclusive sources are deduplicated by `instanceId`, so an
/// instance both holders answered counts once and the one only the remote
/// holds is added.
#[tokio::test]
async fn inclusive_sources_are_deduplicated_by_instance_id() {
    let local = history(json!({"id": "urn:a", "type": "T", "speed": [observed(10, 1, Some("urn:i1"))]})).await;
    let remote = history(json!({"id": "urn:a", "type": "T", "speed": [observed(10, 1, Some("urn:i1")), observed(20, 2, Some("urn:i2"))]})).await;
    let result = merge_temporal_query_results(
        vec![local],
        vec![forwarded(ForwardingMode::Inclusive, vec![remote])],
        narrowed(observed_unbounded(), EmptiedEntity::LeftOut),
    );
    assert_eq!(result.len(), 1);
    assert_eq!(instances(&result[0], SPEED), 2);
}

/// Clauses 5.7.3.4 and 5.7.4.4: an auxiliary source adds an instance only when
/// no instance of its attribute is observed at the same instant, so an entity
/// only an auxiliary source holds joins with every instance it sent.
#[tokio::test]
async fn auxiliary_instances_fill_only_missing_instants() {
    let local = history(json!({"id": "urn:a", "type": "T", "speed": [observed(10, 1, None)]})).await;
    let supplement =
        history(json!({"id": "urn:a", "type": "T", "speed": [observed(99, 1, None), observed(20, 2, None)], "fuel": [observed(50, 1, None)]})).await;
    let unknown = history(json!({"id": "urn:b", "type": "T", "speed": [observed(20, 1, None)]})).await;
    let result = merge_temporal_query_results(
        vec![local],
        vec![forwarded(ForwardingMode::Auxiliary, vec![supplement, unknown])],
        narrowed(observed_unbounded(), EmptiedEntity::LeftOut),
    );
    assert_eq!(result.len(), 2);
    assert_eq!(id_of(&result[0]), "urn:a");
    assert_eq!(instances(&result[0], SPEED), 2);
    assert_eq!(instances(&result[0], FUEL), 1);
    assert_eq!(id_of(&result[1]), "urn:b");
    assert_eq!(instances(&result[1], SPEED), 1);
}

/// Clause 4.3.6.2: an auxiliary answer that arrives before an inclusive one
/// still yields to it, so the inclusive instance at a shared instant is the
/// only one kept, in a query and in a retrieval.
#[tokio::test]
async fn an_auxiliary_answer_yields_to_an_inclusive_one_whatever_their_order() {
    let auxiliary = history(json!({"id": "urn:a", "type": "T", "speed": [observed(99, 1, None)], "fuel": [observed(50, 1, None)]})).await;
    let inclusive = history(json!({"id": "urn:a", "type": "T", "speed": [observed(10, 1, Some("urn:i1"))]})).await;
    let answers = || {
        vec![
            forwarded(ForwardingMode::Auxiliary, vec![auxiliary.clone()]),
            forwarded(ForwardingMode::Inclusive, vec![inclusive.clone()]),
        ]
    };
    let queried = merge_temporal_query_results(Vec::new(), answers(), narrowed(observed_unbounded(), EmptiedEntity::LeftOut));
    assert_eq!(queried.len(), 1);
    assert_eq!(instances(&queried[0], SPEED), 1);
    assert_eq!(instances(&queried[0], FUEL), 1);
    let retrieved = merge_temporal_retrieve_results(None, answers(), narrowed(observed_unbounded(), EmptiedEntity::LeftOut)).expect("an entity");
    assert_eq!(instances(&retrieved, SPEED), 1);
    assert_eq!(instances(&retrieved, FUEL), 1);
}

/// Instances of one attribute a remote holder adds are listed oldest first.
#[tokio::test]
async fn merged_instances_are_listed_oldest_first() {
    let local = history(json!({"id": "urn:a", "type": "T", "speed": [observed(3, 3, Some("urn:i3"))]})).await;
    let remote = history(json!({"id": "urn:a", "type": "T", "speed": [observed(1, 1, Some("urn:i1"))]})).await;
    let result = merge_temporal_query_results(
        vec![local],
        vec![forwarded(ForwardingMode::Inclusive, vec![remote])],
        narrowed(observed_unbounded(), EmptiedEntity::LeftOut),
    );
    let TemporalHistory::Instances(document) = &result[0] else {
        panic!("a history of instances");
    };
    let instants: Vec<_> = document
        .instances()
        .filter_map(|(_, instance)| instance.instant_on(TimeProp::Observed))
        .collect();
    assert!(instants.windows(2).all(|pair| pair[0] <= pair[1]), "{instants:?}");
}

/// An entity only an inclusive source holds is added to the result.
#[tokio::test]
async fn a_remote_entity_the_broker_does_not_hold_is_added() {
    let remote = history(json!({"id": "urn:b", "type": "T", "speed": [observed(20, 1, None)]})).await;
    let result = merge_temporal_query_results(
        Vec::new(),
        vec![forwarded(ForwardingMode::Inclusive, vec![remote])],
        narrowed(observed_unbounded(), EmptiedEntity::LeftOut),
    );
    assert_eq!(result.iter().map(id_of).collect::<Vec<_>>(), vec!["urn:b"]);
}

/// Clause 5.7.3.4: a retrieval combines the attributes every holder answered.
#[tokio::test]
async fn merge_temporal_retrieve_combines_remote_attributes() {
    let local = history(json!({"id": "urn:a", "type": "T", "speed": [observed(10, 1, Some("urn:i1"))]})).await;
    let remote = history(json!({"id": "urn:a", "type": "T", "fuel": [observed(50, 1, None)]})).await;
    let merged = merge_temporal_retrieve_results(
        Some(local),
        vec![forwarded(ForwardingMode::Inclusive, vec![remote])],
        narrowed(observed_unbounded(), EmptiedEntity::LeftOut),
    )
    .expect("an entity");
    assert_eq!(instances(&merged, SPEED), 1);
    assert_eq!(instances(&merged, FUEL), 1);
}

/// A retrieval answered by a remote holder alone is that holder's history,
/// whatever the holder's mode (clause 5.7.3.4).
#[tokio::test]
async fn a_retrieval_answered_by_one_remote_holder_is_its_history() {
    let entity = history(json!({"id": "urn:a", "type": "T", "speed": [observed(10, 1, None)]})).await;
    assert!(
        merge_temporal_retrieve_results(
            None,
            vec![forwarded(ForwardingMode::Inclusive, vec![entity.clone()])],
            narrowed(observed_unbounded(), EmptiedEntity::LeftOut)
        )
        .is_some()
    );
    let auxiliary = merge_temporal_retrieve_results(
        None,
        vec![forwarded(ForwardingMode::Auxiliary, vec![entity])],
        narrowed(observed_unbounded(), EmptiedEntity::LeftOut),
    )
    .expect("an entity");
    assert_eq!(instances(&auxiliary, SPEED), 1);
}

/// Clause 4.5.7: a source's instance with no `observedAt` has no place in a
/// read on `observedAt`, whether the source's history joins a held one or is
/// the only one, in a query and in a retrieval.
#[tokio::test]
async fn a_source_instance_without_the_requested_temporal_property_is_left_out() {
    let unobserved = json!({"type": "Property", "value": 999});
    let local = history(json!({"id": "urn:a", "type": "T", "speed": [observed(10, 1, None)]})).await;
    let joining = history(json!({"id": "urn:a", "type": "T", "speed": [observed(20, 2, None), unobserved.clone()]})).await;
    let alone = history(json!({"id": "urn:b", "type": "T", "speed": [unobserved.clone(), observed(30, 3, None)]})).await;

    let result = merge_temporal_query_results(
        vec![local.clone()],
        vec![forwarded(ForwardingMode::Inclusive, vec![joining.clone(), alone.clone()])],
        narrowed(observed_unbounded(), EmptiedEntity::LeftOut),
    );
    assert_eq!(result.iter().map(id_of).collect::<Vec<_>>(), vec!["urn:a", "urn:b"]);
    assert_eq!(instances(&result[0], SPEED), 2);
    assert_eq!(instances(&result[1], SPEED), 1);

    let merged = merge_temporal_retrieve_results(
        Some(local),
        vec![forwarded(ForwardingMode::Inclusive, vec![joining])],
        narrowed(observed_unbounded(), EmptiedEntity::LeftOut),
    )
    .expect("an entity");
    assert_eq!(instances(&merged, SPEED), 2);
    let only_remote = merge_temporal_retrieve_results(
        None,
        vec![forwarded(ForwardingMode::Inclusive, vec![alone])],
        narrowed(observed_unbounded(), EmptiedEntity::LeftOut),
    )
    .expect("an entity");
    assert_eq!(instances(&only_remote, SPEED), 1);
}

/// Clauses 4.11, 5.7.3.4 and 5.7.4.4: a source's history joins the set the
/// temporal query has already narrowed, so only its instances inside the
/// window join: `after` keeps its inclusive bound, `before` leaves out its
/// exclusive one, `between` keeps its opening and leaves out its closing
/// instant, and an instance with no `observedAt` joins none of them. Without
/// a temporal query every observed instance joins. The local history is the
/// held one, in a retrieval and in a query alike.
#[tokio::test]
async fn a_source_history_joins_narrowed_to_the_window() {
    let remote = || async {
        history(json!({"id": "urn:a", "type": "T", "speed": [
            observed(1, 1, None),
            observed(5, 5, None),
            json!({"type": "Property", "value": 999}),
            observed(10, 10, None),
            observed(15, 15, None),
        ]}))
        .await
    };
    let cases = [
        (TimeInterval::Unbounded, vec![january(1), january(5), january(10), january(15)]),
        (TimeInterval::After(january(5)), vec![january(5), january(10), january(15)]),
        (TimeInterval::Before(january(10)), vec![january(1), january(5)]),
        (
            TimeInterval::Between {
                from: january(5),
                to: january(15),
            },
            vec![january(5), january(10)],
        ),
    ];
    for (interval, expected) in cases {
        let alone = merge_temporal_retrieve_results(
            None,
            vec![forwarded(ForwardingMode::Inclusive, vec![remote().await])],
            narrowed(observed_within(interval), EmptiedEntity::LeftOut),
        )
        .expect("an entity");
        assert_eq!(speed_instants(&alone), expected, "{interval:?}");

        let local = history(json!({"id": "urn:a", "type": "T", "fuel": [observed(50, 5, None)]})).await;
        let joined = merge_temporal_query_results(
            vec![local],
            vec![forwarded(ForwardingMode::Inclusive, vec![remote().await])],
            narrowed(observed_within(interval), EmptiedEntity::LeftOut),
        );
        assert_eq!(joined.len(), 1, "{interval:?}");
        assert_eq!(speed_instants(&joined[0]), expected, "{interval:?}");
        assert_eq!(instances(&joined[0], FUEL), 1, "the held history is not narrowed again: {interval:?}");
    }
}

/// Clauses 5.7.3.4 and 5.7.4.4: under a temporal query an Entity whose time
/// series hold no data in the interval "shall not appear in the final result
/// set", so a source's entity with nothing in the window joins neither a
/// query nor a retrieval, and a source's attribute with nothing in it is
/// removed from a held entity rather than kept empty. Without a temporal
/// query the same entity joins.
#[tokio::test]
async fn a_source_entity_or_attribute_with_nothing_in_the_window_does_not_join() {
    let before_the_window = || async { history(json!({"id": "urn:b", "type": "T", "speed": [observed(1, 1, None)]})).await };
    let after_the_fifth = observed_within(TimeInterval::After(january(5)));

    let queried = merge_temporal_query_results(
        Vec::new(),
        vec![forwarded(ForwardingMode::Inclusive, vec![before_the_window().await])],
        narrowed(after_the_fifth, EmptiedEntity::LeftOut),
    );
    assert!(queried.is_empty(), "{queried:?}");
    assert!(
        merge_temporal_retrieve_results(
            None,
            vec![forwarded(ForwardingMode::Inclusive, vec![before_the_window().await])],
            narrowed(after_the_fifth, EmptiedEntity::LeftOut)
        )
        .is_none()
    );
    let unbounded = merge_temporal_query_results(
        Vec::new(),
        vec![forwarded(ForwardingMode::Inclusive, vec![before_the_window().await])],
        narrowed(observed_unbounded(), EmptiedEntity::LeftOut),
    );
    assert_eq!(unbounded.iter().map(id_of).collect::<Vec<_>>(), vec!["urn:b"]);

    let local = history(json!({"id": "urn:a", "type": "T", "speed": [observed(10, 10, None)]})).await;
    let remote = history(json!({"id": "urn:a", "type": "T", "fuel": [observed(50, 1, None)]})).await;
    let merged = merge_temporal_retrieve_results(
        Some(local),
        vec![forwarded(ForwardingMode::Inclusive, vec![remote])],
        narrowed(after_the_fifth, EmptiedEntity::LeftOut),
    )
    .expect("the held entity");
    let TemporalHistory::Instances(document) = &merged else {
        panic!("a history of instances");
    };
    assert_eq!(instances(&merged, SPEED), 1);
    assert!(!document.entity().attributes().keys().any(|name| name.as_str() == FUEL), "{document:?}");
    assert!(document.emptied().is_empty(), "{document:?}");
}

/// The last step of clause 5.7.4.4 and step S8 leave out instances and never
/// the entity, so one a source that applied them answers bare is in the result
/// set, and one holding data outside the window alone still is not. A source of
/// a split query is told no filter, nor the `datasetId`s beside one. A Scope is no
/// data (clause 4.5.6), so one beside the `id` and `type` changes nothing. Clause
/// 5.7.3.4 removes "the complete Attribute" of other datasets from a retrieved
/// entity, and not the entity.
#[tokio::test]
async fn a_bare_entity_joins_the_read_its_source_may_have_emptied_it_under() {
    let after_the_fifth = observed_within(TimeInterval::After(january(5)));
    let bare = || vec!["urn:bare", "urn:scoped"];
    for (raw, split, joining) in [
        ("type=T", SplitEntities::Complete, Vec::new()),
        ("type=T&scopeQ=/Madrid", SplitEntities::Complete, Vec::new()),
        ("type=T&pick=id", SplitEntities::Complete, Vec::new()),
        ("type=T&q=speed%3E2;speed%3C2", SplitEntities::Complete, bare()),
        ("type=T&q=speed%3E2;speed%3C2", SplitEntities::Split, Vec::new()),
        ("type=T&datasetId=urn:ngsi-ld:Dataset:a", SplitEntities::Complete, bare()),
        ("type=T&datasetId=urn:ngsi-ld:Dataset:a", SplitEntities::Split, bare()),
        ("type=T&datasetId=urn:ngsi-ld:Dataset:a&q=speed%3E2", SplitEntities::Split, Vec::new()),
    ] {
        let params: TemporalQueryParameters = serde_urlencoded::from_str(raw).expect("a valid temporal query");
        let answered = vec![
            history(json!({"id": "urn:bare", "type": "T"})).await,
            history(json!({"id": "urn:scoped", "type": "T", "scope": [scoped("/a", 1)]})).await,
            history(json!({"id": "urn:before", "type": "T", "speed": [observed(1, 1, None)]})).await,
        ];
        let merged = merge_temporal_query_results(
            Vec::new(),
            vec![forwarded(ForwardingMode::Inclusive, answered)],
            narrowed(after_the_fifth, emptied_at_a_source(&params, split)),
        );
        assert_eq!(merged.iter().map(id_of).collect::<Vec<_>>(), joining, "{raw} under {split:?}");
        for (id, scope) in [("urn:bare", Vec::new()), ("urn:scoped", vec![scoped("/a", 1)])] {
            let answered = history(json!({"id": id, "type": "T", "scope": scope})).await;
            let retrieved = merge_temporal_retrieve_results(
                None,
                vec![forwarded(ForwardingMode::Inclusive, vec![answered])],
                narrowed(after_the_fifth, emptied_at_a_source(&params, split)),
            );
            assert_eq!(retrieved.is_some(), joining.contains(&id), "{raw} under {split:?}");
        }
    }
}

/// Clause 5.7.4.4 selects by the `attrs` list at step S1, so a source told the
/// list and a step that leaves out instances answers bare an entity the list
/// selected. A source of a split query is not told the list.
#[tokio::test]
async fn a_bare_entity_is_listed_by_the_source_that_applied_the_list() {
    let speeding = || async {
        [
            history(json!({"id": "urn:bare", "type": "T"})).await,
            history(json!({"id": "urn:scoped", "type": "T", "scope": [scoped("/a", 10)]})).await,
            history(json!({"id": "urn:held", "type": "T", "speed": [observed(1, 10, None)]})).await,
            aggregate(&json!({"id": "urn:unaggregated", "type": "T"})),
        ]
    };
    let listed = || vec!["urn:bare", "urn:scoped", "urn:unaggregated"];
    for (raw, split, expected) in [
        ("attrs=speed", SplitEntities::Complete, Vec::new()),
        ("attrs=speed&q=speed%3E2;speed%3C2", SplitEntities::Complete, listed()),
        ("attrs=speed&q=speed%3E2;speed%3C2", SplitEntities::Split, Vec::new()),
        ("attrs=speed&datasetId=urn:ngsi-ld:Dataset:a", SplitEntities::Complete, listed()),
        ("attrs=speed&datasetId=urn:ngsi-ld:Dataset:a", SplitEntities::Split, Vec::new()),
    ] {
        let params: TemporalQueryParameters = serde_urlencoded::from_str(raw).expect("a valid temporal query");
        let answered = speeding().await;
        let found: Vec<&str> = listed_without_data(&answered, &params, split).map(Identifier::as_str).collect();
        assert_eq!(found, expected, "{raw} under {split:?}");
    }
}

/// Clause 6.3.10 limits the time range of a partial answer and not the entities
/// it is of, so a source told the list names in one an entity whose listed
/// instances lie past the stop. A source of a split query is not told the list,
/// and what it names bare may hold other attributes alone. An answer that doesn't
/// say where it stops leaves the response none to go on from, so what it names bare
/// is nothing the client could read on for.
#[tokio::test]
async fn a_bare_entity_of_a_partial_answer_is_listed_by_the_source_told_the_list() {
    let answered = || async {
        vec![
            history(json!({"id": "urn:bare", "type": "T"})).await,
            history(json!({"id": "urn:held", "type": "T", "speed": [observed(1, 10, None)]})).await,
        ]
    };
    let params: TemporalQueryParameters = serde_urlencoded::from_str("attrs=speed").expect("a valid temporal query");
    let whole = forwarded(ForwardingMode::Inclusive, answered().await);
    let range = "DateTime 2024-01-01T00:00:00Z-2024-01-10T00:00:00Z/*".parse().expect("a content range");
    let partial = ForwardedTemporalEntities {
        partial_pages: vec![PartialPage::Ranged(range)],
        ..forwarded(ForwardingMode::Inclusive, answered().await)
    };
    let endless = ForwardedTemporalEntities {
        partial_pages: vec![PartialPage::Unranged],
        ..forwarded(ForwardingMode::Inclusive, answered().await)
    };
    for (answer, split, expected) in [
        (&whole, SplitEntities::Complete, Vec::new()),
        (&endless, SplitEntities::Complete, Vec::new()),
        (&partial, SplitEntities::Complete, vec!["urn:bare"]),
        (&partial, SplitEntities::Split, Vec::new()),
    ] {
        let found: Vec<&str> = listed_by_an_answer(answer, &params, split).map(Identifier::as_str).collect();
        assert_eq!(found, expected, "{split:?}");
    }
}

/// Clauses 5.7.3.4 and 5.7.4.4: a source's entity whose methods obtained no
/// value holds data in the interval all the same, whether the source answers
/// an empty array or a null, which clause 4.5.0 rules out as a value. A null
/// naming a period outside the interval holds none in it.
#[test]
fn a_source_aggregate_without_a_value_joins_while_it_holds_data_in_the_window() {
    let answer = |average: Value| aggregate(&json!({"id": "urn:a", "type": "T", "name": {"type": "Property", "avg": average}}));
    let inside = json!([[null, "2024-01-10T00:00:00Z", "2024-01-11T00:00:00Z"]]);
    let outside = json!([[null, "2024-01-01T00:00:00Z", "2024-01-02T00:00:00Z"]]);
    let after_the_fifth = observed_within(TimeInterval::After(january(5)));
    for (average, joins) in [(json!([]), true), (inside, true), (outside, false)] {
        let answers = || vec![forwarded(ForwardingMode::Inclusive, vec![answer(average.clone())])];
        let queried = merge_temporal_query_results(Vec::new(), answers(), narrowed(after_the_fifth, EmptiedEntity::LeftOut));
        assert_eq!(queried.len(), usize::from(joins), "{average}");
        let retrieved = merge_temporal_retrieve_results(None, answers(), narrowed(after_the_fifth, EmptiedEntity::LeftOut));
        assert_eq!(retrieved.is_some(), joins, "{average}");
    }
}

/// Clause 4.5.19.0 has an element for each period "in the time range of the
/// query", so the last one of a range that is no multiple of `aggrPeriodDuration`
/// joins with the instances it holds. The one period of a query without a duration
/// lies in the range as a whole.
#[test]
fn the_last_period_of_a_source_joins_though_it_ends_after_the_window() {
    let averages = json!([
        [1, "2024-01-05T00:00:00Z", "2024-01-06T00:00:00Z"],
        [2, "2024-01-06T00:00:00Z", "2024-01-07T00:00:00Z"]
    ]);
    let answers = || {
        vec![forwarded(
            ForwardingMode::Inclusive,
            vec![aggregate(&json!({"id": "urn:a", "type": "T", "name": {"type": "Property", "avg": averages}}))],
        )]
    };
    let window = TimeInterval::Between {
        from: january(5),
        to: january(6) + TimeDelta::hours(12),
    };
    for (duration, last) in [("P1D", 7), ("", 6)] {
        let narrowing = SourceNarrowing {
            duration: AggregationPeriod::of_parameter(duration).expect("a valid duration"),
            ..narrowed(observed_within(window), EmptiedEntity::LeftOut)
        };
        let queried = merge_temporal_query_results(Vec::new(), answers(), narrowing);
        let retrieved = merge_temporal_retrieve_results(None, answers(), narrowing).expect("an entity");
        for merged in [&queried[0], &retrieved] {
            assert_eq!(merged.instant_span(TimeProp::Observed), Some((january(5), january(last))), "{duration}");
        }
    }
}

/// Clauses 4.5.5.3, 5.7.3.4 and 5.7.4.4: versions are settled before the `datasetId`s
/// keep theirs. This broker holds a later version of the speed of day 1 in a dataset
/// the query doesn't name, so its own part lacks it, and the source's is none of the
/// merged entity. The source has data of the entity all the same, so its type joins.
#[tokio::test]
async fn an_instance_held_here_in_a_later_version_joins_nothing() {
    let part_here = || history(json!({"id": "urn:a", "type": "T"}));
    let held_later = history(json!({"id": "urn:a", "type": "T", "speed": [observed(2, 9, Some("urn:i:1"))]})).await;
    let mut versions = HeldVersions::default();
    let entity_id: Identifier = "urn:a".parse().expect("an identifier");
    let later = held_later.instances().expect("a history of instances");
    for (name, instance) in later.instances() {
        versions.add(&entity_id, name, instance);
    }
    for (answered, left) in [
        (json!([observed(1, 1, Some("urn:i:1"))]), Vec::new()),
        (json!([observed(1, 1, Some("urn:i:1")), observed(3, 3, Some("urn:i:2"))]), vec![january(3)]),
        (json!([observed(1, 12, Some("urn:i:1"))]), vec![january(12)]),
    ] {
        let mut answers = Vec::new();
        for _ in 0..2 {
            let part = history(json!({"id": "urn:a", "type": "U", "speed": answered})).await;
            answers.push(vec![forwarded(ForwardingMode::Inclusive, vec![part])]);
        }
        let narrowing = SourceNarrowing {
            held: Some(&versions),
            ..narrowed(observed_within(TimeInterval::After(january(1))), EmptiedEntity::LeftOut)
        };
        let queried = merge_temporal_query_results(vec![part_here().await], answers.remove(0), narrowing);
        let retrieved = merge_temporal_retrieve_results(Some(part_here().await), answers.remove(0), narrowing).expect("an entity");
        for merged in [&queried[0], &retrieved] {
            assert_eq!(speed_instants(merged), left, "{answered}");
            assert_eq!(merged.instances().map(|document| document.types().len()), Some(2), "{answered}");
        }
    }
}

/// Clauses 4.5.5.3 and 4.5.7: another source answers the version this broker has
/// replaced without its `instanceId`. It is that version, and gives way with it,
/// whichever source answered first.
#[tokio::test]
async fn an_unnamed_instance_gives_way_with_the_version_it_is_of() {
    let held_later = history(json!({"id": "urn:a", "type": "T", "speed": [observed(2, 9, Some("urn:i:1"))]})).await;
    let mut versions = HeldVersions::default();
    let entity_id: Identifier = "urn:a".parse().expect("an identifier");
    for (name, instance) in held_later.instances().expect("a history of instances").instances() {
        versions.add(&entity_id, name, instance);
    }
    let narrowing = SourceNarrowing {
        held: Some(&versions),
        ..narrowed(observed_within(TimeInterval::After(january(1))), EmptiedEntity::LeftOut)
    };
    let named = observed(1, 2, Some("urn:i:1"));
    let unnamed = observed(1, 2, None);
    for order in [[&named, &unnamed], [&unnamed, &named]] {
        let mut answers = Vec::new();
        for instance in order {
            let part = history(json!({"id": "urn:a", "type": "T", "speed": [instance, observed(3, 3, None)]})).await;
            answers.push(forwarded(ForwardingMode::Inclusive, vec![part]));
        }
        let part_here = history(json!({"id": "urn:a", "type": "T"})).await;
        let merged = merge_temporal_retrieve_results(Some(part_here), answers, narrowing).expect("an entity");
        assert_eq!(speed_instants(&merged), [january(3)], "{order:?}");
    }
}

/// Clause 4.5.9: a read asked for `temporalValues` is gathered as
/// instances, so what two holders answer for one `datasetId` is the instances
/// of one dataset, which the writer then writes as one object of pairs.
#[tokio::test]
async fn merged_temporal_values_merge_pairs() {
    let dataset = |value: u32, day: u32| {
        let mut instance = observed(value, day, None);
        instance["datasetId"] = json!("urn:ngsi-ld:Dataset:a");
        instance
    };
    let local = history(json!({"id": "urn:a", "type": "T", "speed": [dataset(1, 1)]})).await;
    let remote = history(json!({"id": "urn:a", "type": "T", "speed": [dataset(2, 2)]})).await;
    let result = merge_temporal_query_results(
        vec![local],
        vec![forwarded(ForwardingMode::Inclusive, vec![remote])],
        narrowed(observed_unbounded(), EmptiedEntity::LeftOut),
    );
    let TemporalHistory::Instances(document) = &result[0] else {
        panic!("a history of instances");
    };
    let datasets: Vec<_> = document
        .instances()
        .map(|(_, instance)| instance.dataset_id().map(ToString::to_string))
        .collect();
    assert_eq!(datasets, vec![Some("urn:ngsi-ld:Dataset:a".to_owned()); 2]);
}

/// Clause 4.16: a source's part of an Entity gives it the source's types, in a
/// query and in a retrieval alike. A part with nothing in the window is removed
/// before the merge (clauses 5.7.3.4 and 5.7.4.4), and gives none.
#[tokio::test]
async fn a_joining_source_gives_the_entity_its_types() {
    let local = || async { history(json!({"id": "urn:a", "type": "Pond", "speed": [observed(10, 10, None)]})).await };
    let remote = || async { history(json!({"id": "urn:a", "type": "Basin", "speed": [observed(1, 1, None)]})).await };
    let types = |history: &TemporalHistory| {
        let TemporalHistory::Instances(document) = history else {
            panic!("a history of instances");
        };
        document.types().iter().map(ToString::to_string).collect::<Vec<_>>()
    };
    let pond = "https://uri.etsi.org/ngsi-ld/default-context/Pond";
    let basin = "https://uri.etsi.org/ngsi-ld/default-context/Basin";
    for (interval, expected) in [(TimeInterval::Unbounded, vec![pond, basin]), (TimeInterval::After(january(5)), vec![pond])] {
        let answers = || async { vec![forwarded(ForwardingMode::Inclusive, vec![remote().await])] };
        let queried = merge_temporal_query_results(
            vec![local().await],
            answers().await,
            narrowed(observed_within(interval), EmptiedEntity::LeftOut),
        );
        assert_eq!(types(&queried[0]), expected, "{interval:?}");
        let retrieved = merge_temporal_retrieve_results(
            Some(local().await),
            answers().await,
            narrowed(observed_within(interval), EmptiedEntity::LeftOut),
        )
        .expect("the held entity");
        assert_eq!(types(&retrieved), expected, "{interval:?}");
    }
}

/// The day of January each Scope event of `history` was set or removed on, in
/// the order the merge lists them.
fn scope_days(history: &TemporalHistory) -> Vec<u32> {
    let TemporalHistory::Instances(document) = history else {
        panic!("a history of instances");
    };
    document
        .instances()
        .filter(|(name, _)| name.as_str() == SCOPE)
        .filter_map(|(_, instance)| instance.instant_on(TimeProp::Observed).or_else(|| instance.instant_on(TimeProp::Deleted)))
        .map(|instant| instant.day())
        .collect()
}

const SCOPE: &str = "https://uri.etsi.org/ngsi-ld/scope";

fn scoped(scope: &str, day: u32) -> Value {
    json!({"type": "Property", "value": scope, "observedAt": format!("2024-01-{day:02}T00:00:00Z")})
}

/// A removed Scope, which carries no `observedAt` (clause 4.5.7).
fn unscoped(day: u32) -> Value {
    json!({"type": "Property", "value": "urn:ngsi-ld:null", "deletedAt": format!("2024-01-{day:02}T00:00:00Z")})
}

/// Clause 4.18: a Scope is valid from the time it was set until the next Scope
/// event, whoever recorded either. The one in force when the window opens is
/// the latest of every holder, answered with the time it was set (annex C,
/// clause C.5.16).
#[tokio::test]
async fn the_scope_in_force_when_the_window_opens_is_the_latest_any_holder_set() {
    let local = |scope: Vec<Value>| async move { history(json!({"id": "urn:a", "type": "T", "speed": [observed(10, 10, None)], "scope": scope})).await };
    let remote = |scope: Vec<Value>| async move { history(json!({"id": "urn:a", "type": "T", "speed": [observed(20, 9, None)], "scope": scope})).await };
    let cases = [
        (vec![scoped("/b", 2)], vec![scoped("/a", 1), scoped("/c", 3), scoped("/d", 8)], vec![3, 8]),
        (vec![scoped("/b", 4)], vec![scoped("/c", 3), scoped("/d", 8)], vec![4, 8]),
        (vec![scoped("/b", 2)], vec![unscoped(4), scoped("/d", 8)], vec![4, 8]),
        (vec![scoped("/b", 2), scoped("/d", 8)], vec![scoped("/c", 5), unscoped(7)], vec![5, 7, 8]),
        (vec![scoped("/b", 2)], vec![scoped("/e", 13)], vec![2]),
    ];
    let window = observed_within(TimeInterval::Between {
        from: january(5),
        to: january(12),
    });
    for (held, answered, expected) in cases {
        let answers = || async { vec![forwarded(ForwardingMode::Inclusive, vec![remote(answered.clone()).await])] };
        let queried = merge_temporal_query_results(vec![local(held.clone()).await], answers().await, narrowed(window, EmptiedEntity::LeftOut));
        assert_eq!(scope_days(&queried[0]), expected, "{held:?} beside {answered:?}");
        let retrieved =
            merge_temporal_retrieve_results(Some(local(held.clone()).await), answers().await, narrowed(window, EmptiedEntity::LeftOut)).expect("an entity");
        assert_eq!(scope_days(&retrieved), expected, "{held:?} beside {answered:?}");
    }
}

/// Clauses 5.7.3.4 and 5.7.4.4 select an entity by the data its Attributes hold
/// in the interval, which a Scope set before it is none of.
#[tokio::test]
async fn a_source_entity_with_a_scope_in_force_and_nothing_in_the_window_does_not_join() {
    let after_the_fifth = observed_within(TimeInterval::After(january(5)));
    let answers = || async {
        let entity = history(json!({"id": "urn:a", "type": "T", "speed": [observed(1, 1, None)], "scope": [scoped("/a", 1)]})).await;
        vec![forwarded(ForwardingMode::Inclusive, vec![entity])]
    };
    let queried = merge_temporal_query_results(Vec::new(), answers().await, narrowed(after_the_fifth, EmptiedEntity::LeftOut));
    assert!(queried.is_empty(), "{queried:?}");
    let retrieved = merge_temporal_retrieve_results(None, answers().await, narrowed(after_the_fifth, EmptiedEntity::LeftOut));
    assert!(retrieved.is_none(), "{retrieved:?}");
}

/// `instance` as a broker answers it under `sysAttrs`, stamped at `hour` of
/// January 20.
fn stamped(mut instance: Value, hour: u32) -> Value {
    for time in ["createdAt", "modifiedAt"] {
        instance[time] = json!(format!("2024-01-20T{hour:02}:00:00Z"));
    }
    instance
}

/// Clause 4.5.7 lets a holder answer an instance without an `instanceId`, and a
/// Scope has none (clause 4.5.6). One that several answers hold is one instance,
/// whether two registrations lead to its holder or two holders recorded it, and
/// whichever answered first. The Scope in force when the window opens is no
/// exception.
#[tokio::test]
async fn an_instance_several_answers_hold_is_listed_once() {
    let zone = |hour: u32, scope: Vec<Value>, speed: Vec<Value>| async move {
        let [scope, speed] = [scope, speed].map(|instances| instances.into_iter().map(|instance| stamped(instance, hour)).collect::<Vec<_>>());
        history(json!({"id": "urn:a", "type": "T", "scope": scope, "speed": speed})).await
    };
    let here = zone(1, vec![scoped("/a", 1), scoped("/b", 6)], vec![observed(1, 6, Some("urn:i1"))]).await;
    let there = zone(
        2,
        vec![scoped("/a", 1), scoped("/c", 8)],
        vec![observed(1, 6, None), observed(2, 7, None), observed(3, 7, None)],
    )
    .await;
    let window = observed_within(TimeInterval::After(january(5)));
    for order in [[&here, &there, &there], [&there, &here, &there], [&there, &there, &here]] {
        for held_here in [0, 1] {
            let (local, sources) = order.split_at(held_here);
            let local = || local.first().map(|held| TemporalHistory::clone(held));
            let answers = || {
                sources
                    .iter()
                    .map(|answer| forwarded(ForwardingMode::Inclusive, vec![TemporalHistory::clone(answer)]))
                    .collect::<Vec<_>>()
            };
            let queried = merge_temporal_query_results(local().into_iter().collect(), answers(), narrowed(window, EmptiedEntity::LeftOut));
            let retrieved = merge_temporal_retrieve_results(local(), answers(), narrowed(window, EmptiedEntity::LeftOut)).expect("an entity");
            for merged in [&queried[0], &retrieved] {
                assert_eq!(scope_days(merged), [1, 6, 8]);
                assert_eq!(speed_instants(merged), [january(6), january(7), january(7)]);
            }
        }
    }
}

/// Clause 5.7.3.4 asks an entity for data in the window, and an entity may be held in
/// parts: one that holds the Scope in force alone gives it to the entity another has
/// data of, whoever answered first, and no older one of theirs stays. Its types stay
/// out, as those of any part without data.
#[tokio::test]
async fn a_part_with_the_scope_in_force_alone_gives_it_to_the_entity_another_has_data_of() {
    let window = observed_within(TimeInterval::After(january(5)));
    let scoped_alone = || history(json!({"id": "urn:a", "type": "U", "speed": [observed(1, 1, None)], "scope": [scoped("/b", 3)]}));
    let with_data = |scope: Vec<Value>| history(json!({"id": "urn:a", "type": "T", "speed": [observed(20, 9, None)], "scope": scope}));
    for (scope, expected) in [
        (vec![scoped("/a", 2)], vec![3]),
        (vec![scoped("/c", 4)], vec![4]),
        (vec![scoped("/a", 2), scoped("/d", 8)], vec![3, 8]),
    ] {
        let narrowing = || narrowed(window, EmptiedEntity::LeftOut);
        let answer = |entity| forwarded(ForwardingMode::Inclusive, vec![entity]);
        let mut held_here = with_data(scope.clone()).await;
        let part = scoped_alone().await.into_instances().expect("a history of instances");
        join_scope_in_force(&mut held_here, &part, window);
        let mut merged = vec![held_here];
        for answers in [
            vec![answer(scoped_alone().await), answer(with_data(scope.clone()).await)],
            vec![answer(with_data(scope.clone()).await), answer(scoped_alone().await)],
        ] {
            merged.extend(merge_temporal_retrieve_results(None, answers, narrowing()));
        }
        let scoped_there = || async { vec![answer(scoped_alone().await)] };
        merged.extend(merge_temporal_retrieve_results(
            Some(with_data(scope.clone()).await),
            scoped_there().await,
            narrowing(),
        ));
        merged.extend(merge_temporal_query_results(
            vec![with_data(scope.clone()).await],
            scoped_there().await,
            narrowing(),
        ));
        assert_eq!(merged.len(), 5);
        for entity in &merged {
            assert_eq!(scope_days(entity), expected, "{scope:?}");
            let types = entity
                .instances()
                .map_or_default(|document| document.types().iter().map(ToString::to_string).collect::<Vec<_>>());
            assert_eq!(types, ["https://uri.etsi.org/ngsi-ld/default-context/T"]);
        }
    }
}

/// Clause 4.5.7 dates a removal by its `deletedAt`, so a Scope removed in the window is
/// data of it.
#[tokio::test]
async fn a_source_entity_whose_scope_was_removed_in_the_window_joins() {
    let window = observed_within(TimeInterval::After(january(5)));
    for (day, joins) in [(4, false), (5, true), (7, true)] {
        let answers = vec![forwarded(
            ForwardingMode::Inclusive,
            vec![history(json!({"id": "urn:a", "type": "T", "scope": [unscoped(day)]})).await],
        )];
        let retrieved = merge_temporal_retrieve_results(None, answers, narrowed(window, EmptiedEntity::LeftOut));
        assert_eq!(retrieved.as_ref().map(scope_days), joins.then(|| vec![day]));
    }
}
