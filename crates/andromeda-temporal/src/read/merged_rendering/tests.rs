use crate::{
    error::TemporalError,
    instance_narrowing::InstanceNarrowing,
    merged_parts::{EntityParts, LocalPart},
    port::history_reader::{RecordedAttributeShape, RecordedValueKind},
    query_reading::QueryReading,
    read::merged_rendering::MergedRendering,
    stub_broker::{StubBroker, admitted, live_target, service_over, uri},
    temporal_validation_reason::TemporalValidationReason,
    value_keys::KeyInstances,
};
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_expansion::entity_expansion::EntityExpansion;
use andromeda_ngsi_ld_lexicon::{
    aggr_method::AggrMethod,
    attribute_type::AttributeType,
    entity_type_name::EntityTypeName,
    temporal_format::TemporalFormat,
    time_rel::TimeRel,
};
use andromeda_ngsi_ld_model::{
    entity_type::EntityTypeValue,
    received::{ReceivedElement, ReceivedEntities},
    temporal::{
        StreamExtent,
        TemporalValue,
        aggregated_entity::{AggregateValue, AggregatedValues},
        aggregation_row::{AggregationAverage, GroupKeyValue, TemporalAggregationRow},
        period_bounds::PeriodBounds,
        temporal_body::{EvolutionShape, TemporalBody},
        temporal_document::TemporalDocument,
        temporal_history::TemporalHistory,
    },
};
use andromeda_ngsi_ld_number::JsonNumber;
use andromeda_ngsi_ld_query::{filter::language_targeting::LanguageTargeting, projection::written_projection_term::WrittenProjectionTerm};
use andromeda_ngsi_ld_representation::compact_node::context_reading::ContextReading;
use andromeda_ngsi_ld_request::{
    error::ParameterError,
    query::temporal::{TemporalQueryParameters, admitted::AdmittedTemporalRequest},
    representation_parameter::WrittenValue,
};
use pct::form;
use pretty_assertions::assert_eq;
use sonic_rs::{Value, json};
use std::sync::Arc;

const SPEED: &str = "https://example.com/speed";

fn context() -> ContextSpec {
    ContextSpec::from_body(JsonLiteral::admit(&json!({"speed": SPEED}).to_string()).expect("an admissible literal"))
}

/// The history one source answered the entity with: one `speed` observation of
/// `value`.
async fn answered(value: i64) -> TemporalDocument {
    answered_as("Thing", value, "2024-01-01T00:30:00Z").await
}

/// The history a source typing the entity `entity_type` answered it with: one
/// `speed` of `value` observed at `at`.
async fn answered_as(entity_type: &str, value: i64, at: &str) -> TemporalDocument {
    document(json!({
        "id": "urn:ngsi-ld:T:A",
        "type": entity_type,
        "speed": [{"type": "Property", "value": value, "observedAt": at}]
    }))
    .await
}

/// The history a source answered as `answer`.
async fn document(answer: Value) -> TemporalDocument {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("build engine");
    let ReceivedEntities(mut elements) = ReceivedEntities::from_slice(answer.to_string().as_bytes()).expect("an answer");
    let Some(ReceivedElement::Read(contextual)) = elements.pop() else {
        panic!("the answer is a temporal entity");
    };
    let TemporalBody::Evolution(entity) = contextual
        .temporal(ContextReading::keyword_spellings(), EvolutionShape::Instances)
        .expect("the answer reads")
    else {
        panic!("the answer is a Temporal Evolution");
    };
    let expansion = EntityExpansion::prepare(&engine, &context()).await.expect("the context resolves");
    expansion.temporal(entity).await.expect("the answer expands")
}

/// The one period the store aggregated to, over every instance it was given.
fn aggregate_of_the_merged_instances(average: i64) -> TemporalAggregationRow {
    TemporalAggregationRow {
        attribute_name: SPEED.parse().expect("an attribute name"),
        attribute_type: AttributeType::Property,
        dataset_id: None,
        period: PeriodBounds {
            start: "2024-01-01T00:00:00Z".parse().expect("a valid instant"),
            end: "2024-01-02T00:00:00Z".parse().expect("a valid instant"),
        },
        avg: Some(AggregationAverage::Number(JsonNumber::from(average))),
        min: None,
        max: None,
        sum: None,
        sumsq: None,
        stddev: None,
        total_count: None,
        distinct_count: None,
        group_keys: Vec::new(),
        stream_extent: StreamExtent::Whole,
    }
}

fn aggregated_query() -> AdmittedTemporalRequest {
    admitted(TemporalQueryParameters {
        timerel: Some(TimeRel::After),
        time_at: Some("2024-01-01T00:00:00Z".parse().expect("a valid instant")),
        format: Some(WrittenValue::Supported(TemporalFormat::AggregatedValues)),
        aggr_methods: Some(vec![AggrMethod::Avg]),
        ..TemporalQueryParameters::default()
    })
}

/// Clause 5.7.4.4: two aggregates of one period are no aggregate of their
/// union, so the instances a source answered are handed to the store, which
/// aggregates them beside the local ones in one statement; what the entity is
/// rendered with is what the store answered, never an aggregate this service
/// computed or a source's own appended.
#[tokio::test]
async fn aggregation_over_sources_uses_the_merged_instances() {
    // Local instances 1 and 3 and the answered 5 average to 3.
    let broker = Arc::new(StubBroker::new([(uri("urn:ngsi-ld:T:A"), Vec::new())]).aggregating(vec![aggregate_of_the_merged_instances(3)]));
    let service = service_over(Arc::clone(&broker), None);

    let rendering = service
        .render_merged_aggregations(
            &live_target(),
            &aggregated_query(),
            QueryReading {
                context: &context(),
                language_targeting: LanguageTargeting::Specification,
            },
            vec![EntityParts {
                entity_id: uri("urn:ngsi-ld:T:A"),
                local: LocalPart::Included,
                answered: vec![answered(5).await],
                keys: Vec::new(),
            }],
            InstanceNarrowing::ByEachHolder,
        )
        .await
        .expect("the merged aggregation renders");

    let handed = broker.merged_answers();
    assert_eq!(handed.len(), 1, "the answered instance reaches the store");
    assert_eq!(
        handed[0].value,
        TemporalValue::Number {
            number: JsonNumber::from(5),
            datatype: None
        }
    );
    let [TemporalHistory::Aggregates(entity)] = rendering.entities.as_slice() else {
        panic!("one aggregated entity: {rendering:?}");
    };
    let AggregatedValues::Triples(triples) = &entity.attrs["speed"][0].aggregates[0].values else {
        panic!("the standard format is not grouped");
    };
    assert_eq!(triples.len(), 1);
    assert!(
        matches!(&triples[0].value, AggregateValue::Number(number) if *number == JsonNumber::from(3)),
        "{triples:?}"
    );
    assert!(rendering.warnings.is_empty(), "{:?}", rendering.warnings);
}

/// Clause 4.5.7: a source may answer an instance without an `instanceId`. One
/// two answers hold is aggregated once and two readings of one instant both are,
/// and an instance the groups are keyed by is none of them.
#[tokio::test]
async fn an_instance_two_answers_hold_is_aggregated_once() {
    let speeds = |values: &'static [i64]| async move {
        let instances: Vec<Value> = values
            .iter()
            .map(|value| json!({"type": "Property", "value": value, "observedAt": "2024-01-01T00:30:00Z"}))
            .collect();
        document(json!({"id": "urn:ngsi-ld:T:A", "type": "Thing", "speed": instances})).await
    };
    let broker = Arc::new(StubBroker::new([(uri("urn:ngsi-ld:T:A"), Vec::new())]).aggregating(vec![aggregate_of_the_merged_instances(3)]));
    service_over(Arc::clone(&broker), None)
        .render_merged_aggregations(
            &live_target(),
            &aggregated_query(),
            QueryReading {
                context: &context(),
                language_targeting: LanguageTargeting::Specification,
            },
            vec![EntityParts {
                entity_id: uri("urn:ngsi-ld:T:A"),
                local: LocalPart::Included,
                answered: vec![speeds(&[1, 2]).await, speeds(&[1, 2, 3]).await],
                keys: vec![speeds(&[3]).await],
            }],
            InstanceNarrowing::ByEachHolder,
        )
        .await
        .expect("the merged aggregation renders");
    let handed: Vec<TemporalValue> = broker.merged_answers().into_iter().map(|row| row.value).collect();
    let expected = [1, 2, 3].map(|value| TemporalValue::Number {
        number: JsonNumber::from(value),
        datatype: None,
    });
    assert_eq!(handed, expected);
}

/// Clause 5.7.4.4: without split entities a local part that failed the filters
/// is no part of the entity merged into S4, so the store is told to leave this
/// broker's instances out and the entity is named by the types its answered
/// parts carry, not by the local catalogue.
#[tokio::test]
async fn an_excluded_local_part_is_left_to_the_store_and_the_answered_types_name_the_entity() {
    let broker = Arc::new(StubBroker::new([(uri("urn:ngsi-ld:T:A"), Vec::new())]).aggregating(vec![aggregate_of_the_merged_instances(5)]));
    let service = service_over(Arc::clone(&broker), None);

    service
        .render_merged_aggregations(
            &live_target(),
            &aggregated_query(),
            QueryReading {
                context: &context(),
                language_targeting: LanguageTargeting::Specification,
            },
            vec![EntityParts {
                entity_id: uri("urn:ngsi-ld:T:A"),
                local: LocalPart::Excluded,
                answered: vec![answered(5).await],
                keys: Vec::new(),
            }],
            InstanceNarrowing::ByEachHolder,
        )
        .await
        .expect("the merged aggregation renders");

    let answered_type: EntityTypeName = "https://uri.etsi.org/ngsi-ld/default-context/Thing".parse().expect("a type IRI");
    assert_eq!(
        broker.merged_entities(),
        vec![(uri("urn:ngsi-ld:T:A"), LocalPart::Excluded, vec![answered_type])]
    );
}

/// Clause 5.7.4.4 looks for the local Entities of the types a query names, so a part
/// recorded under another, here a Thing, keys no group of the others. It names no
/// type of the entity either way.
#[tokio::test]
async fn a_part_of_another_type_keys_no_group() {
    for (selected, local) in [
        (None, LocalPart::KeysAlone(KeyInstances::Every)),
        (Some("https://example.com/Thing"), LocalPart::KeysAlone(KeyInstances::Every)),
        (Some("https://example.com/Basin"), LocalPart::Excluded),
    ] {
        let broker = Arc::new(StubBroker::new([(uri("urn:ngsi-ld:T:A"), Vec::new())]).aggregating(vec![aggregate_of_the_merged_instances(5)]));
        let mut params = TemporalQueryParameters::clone(&aggregated_query());
        params.entity_type = selected.map(|name| name.parse().expect("a type selection"));
        service_over(Arc::clone(&broker), None)
            .render_merged_aggregations(
                &live_target(),
                &admitted(params),
                QueryReading {
                    context: &context(),
                    language_targeting: LanguageTargeting::Specification,
                },
                vec![EntityParts {
                    entity_id: uri("urn:ngsi-ld:T:A"),
                    local: LocalPart::KeysAlone(KeyInstances::Every),
                    answered: vec![answered(5).await],
                    keys: Vec::new(),
                }],
                InstanceNarrowing::ByEachHolder,
            )
            .await
            .expect("the merged aggregation renders");
        assert_eq!(
            broker.merged_entities(),
            vec![(uri("urn:ngsi-ld:T:A"), local, vec![default_type("Thing")])],
            "{selected:?}"
        );
    }
}

/// The type a source's `name` expands to under the core context.
fn default_type(name: &str) -> EntityTypeName {
    format!("https://uri.etsi.org/ngsi-ld/default-context/{name}").parse().expect("a type IRI")
}

/// The types the store aggregates the entity of `local` and `answered` under,
/// and the `type` it is rendered with.
async fn types_over(local: LocalPart, answered: Vec<TemporalDocument>) -> (Vec<EntityTypeName>, EntityTypeValue) {
    let broker = Arc::new(StubBroker::new([(uri("urn:ngsi-ld:T:A"), Vec::new())]).aggregating(vec![aggregate_of_the_merged_instances(5)]));
    let rendering = service_over(Arc::clone(&broker), None)
        .render_merged_aggregations(
            &live_target(),
            &aggregated_query(),
            QueryReading {
                context: &context(),
                language_targeting: LanguageTargeting::Specification,
            },
            vec![EntityParts {
                entity_id: uri("urn:ngsi-ld:T:A"),
                local,
                answered,
                keys: Vec::new(),
            }],
            InstanceNarrowing::ByEachHolder,
        )
        .await
        .expect("the merged aggregation renders");
    let (_, _, staged) = broker.merged_entities().pop().expect("one entity");
    let [TemporalHistory::Aggregates(entity)] = rendering.entities.as_slice() else {
        panic!("one aggregated entity: {rendering:?}");
    };
    (staged, entity.type_.clone())
}

/// Clause 4.5.1: an Entity of one type answers its name, however many parts
/// gave it.
#[tokio::test]
async fn a_type_two_parts_give_is_named_once() {
    let (staged, rendered) = types_over(LocalPart::Excluded, vec![answered(5).await, answered(7).await]).await;
    assert_eq!(staged, vec![default_type("Thing")]);
    assert_eq!(rendered, EntityTypeValue::Single("Thing".parse().expect("a type name")));
}

/// Clause 4.16: parts of different types are parts of one Entity, which has
/// the types of both.
#[tokio::test]
async fn the_types_of_two_parts_are_named_once_each() {
    let basin = answered_as("Basin", 7, "2024-01-01T00:40:00Z").await;
    let (staged, rendered) = types_over(LocalPart::Excluded, vec![answered(5).await, basin, answered(9).await]).await;
    assert_eq!(staged, vec![default_type("Thing"), default_type("Basin")]);
    assert_eq!(
        rendered,
        EntityTypeValue::Multiple(vec!["Thing".parse().expect("a type name"), "Basin".parse().expect("a type name")])
    );
}

/// The groups the average speed of an entity merged from `answered` falls in by
/// its type, the store leaving the type to this service.
async fn groups_by_type(answered: Vec<TemporalDocument>) -> Result<Vec<String>, TemporalError> {
    let row = TemporalAggregationRow {
        group_keys: vec![GroupKeyValue::EntityType],
        ..aggregate_of_the_merged_instances(5)
    };
    let mut params = TemporalQueryParameters::clone(&aggregated_query());
    params.format = Some(WrittenValue::Supported(TemporalFormat::GroupedValues));
    params.aggr_group_by = Some("type".to_owned());
    let rendering = service_over(Arc::new(StubBroker::new([]).aggregating(vec![row])), None)
        .render_merged_aggregations(
            &live_target(),
            &admitted(params),
            QueryReading {
                context: &context(),
                language_targeting: LanguageTargeting::Specification,
            },
            vec![EntityParts {
                entity_id: uri("urn:ngsi-ld:T:A"),
                local: LocalPart::Excluded,
                answered,
                keys: Vec::new(),
            }],
            InstanceNarrowing::ByEachHolder,
        )
        .await?;
    let [TemporalHistory::Aggregates(entity)] = rendering.entities.as_slice() else {
        panic!("one aggregated entity: {rendering:?}");
    };
    let AggregatedValues::Grouped(groups) = &entity.attrs["speed"][0].aggregates[0].values else {
        panic!("the grouped format nests its groups: {entity:?}");
    };
    Ok(groups.keys().map(|key| key.as_map_key().to_owned()).collect())
}

/// The group is the `type` the merged entity is written with, so parts of one
/// type are one group, and parts of two leave it no name (clause 4.16).
#[tokio::test]
async fn a_merged_entity_is_grouped_by_the_type_every_part_gives() {
    let alike = groups_by_type(vec![answered(5).await, answered(7).await]).await.expect("one type");
    assert_eq!(alike, vec!["Thing".to_owned()]);
    let basin = answered_as("Basin", 7, "2024-01-01T00:40:00Z").await;
    let refused = groups_by_type(vec![answered(5).await, basin]).await.expect_err("two types");
    assert!(
        matches!(&refused, TemporalError::Validation(TemporalValidationReason::StructuredGroupKey { key }) if key.to_string() == "type"),
        "{refused:?}"
    );
}

/// Clause 4.16: an included local part keeps the types the local catalogue
/// holds for the entity, and gains those its answered parts give.
#[tokio::test]
async fn an_included_local_part_gains_the_answered_types_after_its_own() {
    let (staged, _) = types_over(LocalPart::Included, vec![answered(5).await]).await;
    assert_eq!(staged, vec!["https://example.com/Thing".parse().expect("a type IRI"), default_type("Thing")]);
}

/// Clause 5.7.4.4: an Entity with no data in the temporal query interval is
/// removed before the parts are merged, so its type is no type of the merge.
#[tokio::test]
async fn a_part_with_nothing_in_the_window_gives_no_type() {
    let earlier = answered_as("Basin", 7, "2023-01-01T00:00:00Z").await;
    let (staged, _) = types_over(LocalPart::Excluded, vec![earlier, answered(5).await]).await;
    assert_eq!(staged, vec![default_type("Thing")]);
}

/// Clause 5.7.4.4: an entity this broker does not hold and a source answered
/// outside the window is in no part of the result set, even where the
/// projection keeps no attribute.
#[tokio::test]
async fn an_entity_no_part_holds_in_the_window_is_not_rendered() {
    let mut params = TemporalQueryParameters::clone(&aggregated_query());
    params.pick = Some(vec![WrittenProjectionTerm {
        name: "id".parse().expect("a valid name"),
        linked: Vec::new(),
    }]);
    let rendering = service_over(Arc::new(StubBroker::new([])), None)
        .render_merged_aggregations(
            &live_target(),
            &admitted(params),
            QueryReading {
                context: &context(),
                language_targeting: LanguageTargeting::Specification,
            },
            vec![EntityParts {
                entity_id: uri("urn:ngsi-ld:T:A"),
                local: LocalPart::Included,
                answered: vec![answered_as("Basin", 7, "2023-01-01T00:00:00Z").await],
                keys: Vec::new(),
            }],
            InstanceNarrowing::ByEachHolder,
        )
        .await
        .expect("the merged aggregation renders");
    assert!(rendering.entities.is_empty(), "{rendering:?}");
}

/// The filters and step S8 of clause 5.7.4.4 leave out instances of an entity
/// and never the entity: a source that applied them answers it bare, or with the
/// Scope it was in before the window.
#[tokio::test]
async fn a_bare_entity_is_rendered_for_the_query_that_may_have_emptied_it() {
    for (query, rendered) in [("", 0), ("scopeQ=/Madrid", 0), ("datasetId=@none", 1), ("q=speed%3E2%3Bspeed%3C2", 1)] {
        let window = "timerel=after&timeAt=2024-01-01T00:00:00Z&format=aggregatedValues&aggrMethods=avg";
        let before = json!([{"type": "Property", "value": "/a", "observedAt": "2023-12-01T00:00:00Z"}]);
        for answer in [
            json!({"id": "urn:ngsi-ld:T:A", "type": "Basin"}),
            json!({"id": "urn:ngsi-ld:T:A", "type": "Basin", "scope": before}),
        ] {
            let params = form::from_str(&format!("{window}&{query}")).expect("a valid temporal query");
            let rendering = service_over(Arc::new(StubBroker::new([])), None)
                .render_merged_aggregations(
                    &live_target(),
                    &admitted(params),
                    QueryReading {
                        context: &context(),
                        language_targeting: LanguageTargeting::Specification,
                    },
                    vec![EntityParts {
                        entity_id: uri("urn:ngsi-ld:T:A"),
                        local: LocalPart::Excluded,
                        answered: vec![document(answer).await],
                        keys: Vec::new(),
                    }],
                    InstanceNarrowing::ByEachHolder,
                )
                .await
                .expect("the merged aggregation renders");
            assert_eq!(rendering.entities.len(), rendered, "{query}: {rendering:?}");
        }
    }
}

/// Clause 5.7.4.5 reduces an entity after clause 5.7.4.4 selected it: one whose
/// projection keeps none of its Attributes answers with the `id` and `type` it
/// keeps, as long as the window selects an instance some part holds.
#[tokio::test]
async fn an_entity_the_projection_leaves_no_attribute_keeps_its_id_and_type() {
    let picking = |names: &[&str]| {
        let mut params = TemporalQueryParameters::clone(&aggregated_query());
        params.pick = Some(
            names
                .iter()
                .map(|name| WrittenProjectionTerm {
                    name: name.parse().expect("a valid name"),
                    linked: Vec::new(),
                })
                .collect(),
        );
        admitted(params)
    };
    let mut later = TemporalQueryParameters::clone(&picking(&["id", "type"]));
    later.time_at = Some("2025-01-01T00:00:00Z".parse().expect("a valid instant"));
    for (query, rendered) in [
        (picking(&["id", "type"]), 1),
        (picking(&["brand"]), 0),
        (aggregated_query(), 0),
        (admitted(later), 0),
    ] {
        let service = service_over(Arc::new(StubBroker::new([])), None);
        let rendering = service
            .render_merged_aggregations(
                &live_target(),
                &query,
                QueryReading {
                    context: &context(),
                    language_targeting: LanguageTargeting::Specification,
                },
                vec![EntityParts {
                    entity_id: uri("urn:ngsi-ld:T:A"),
                    local: LocalPart::Excluded,
                    answered: vec![answered(5).await],
                    keys: Vec::new(),
                }],
                InstanceNarrowing::ByEachHolder,
            )
            .await
            .expect("the merged aggregation renders");
        assert_eq!(rendering.entities.len(), rendered, "{query:?}");
        assert!(rendering.warnings.is_empty(), "{:?}", rendering.warnings);
    }
}

/// Clause 5.7.4.4 judges the entity its parts are aggregated into, so units
/// two parts disagree in refuse the request, and no warning stands for the
/// entity.
#[tokio::test]
async fn an_entity_whose_merged_instances_mix_units_refuses_the_request() {
    let broker = StubBroker::new([])
        .mixing(uri("urn:ngsi-ld:T:A"))
        .aggregating(vec![aggregate_of_the_merged_instances(5)]);
    let Err(refused) = service_over(Arc::new(broker), None)
        .render_merged_aggregations(
            &live_target(),
            &aggregated_query(),
            QueryReading {
                context: &context(),
                language_targeting: LanguageTargeting::Specification,
            },
            vec![EntityParts {
                entity_id: uri("urn:ngsi-ld:T:A"),
                local: LocalPart::Included,
                answered: vec![answered(5).await],
                keys: Vec::new(),
            }],
            InstanceNarrowing::ByEachHolder,
        )
        .await
    else {
        panic!("the merged aggregation is refused");
    };
    assert!(refused.refuses_the_aggregate(), "{refused:?}");
}

/// The shape of a Property whose value is of `kind`.
const fn property_of(kind: RecordedValueKind) -> RecordedAttributeShape {
    RecordedAttributeShape {
        family: AttributeType::Property,
        value_kind: kind,
    }
}

/// Rendering `params` over an entity a source answered `speed` of, whose
/// merged instances hold `speed` in `shapes`.
async fn rendered_over(shapes: &[RecordedValueKind], params: &AdmittedTemporalRequest) -> Result<MergedRendering, TemporalError> {
    rendered_by(holding(shapes), params).await
}

/// A broker aggregating merged instances that hold `speed` in `shapes`.
fn holding(shapes: &[RecordedValueKind]) -> StubBroker {
    StubBroker::new([])
        .aggregating(vec![aggregate_of_the_merged_instances(5)])
        .aggregating_over(SPEED.parse().expect("an attribute name"), shapes.iter().copied().map(property_of))
}

/// Rendering `params` at `broker` over an entity a source answered `speed` of.
async fn rendered_by(broker: StubBroker, params: &AdmittedTemporalRequest) -> Result<MergedRendering, TemporalError> {
    service_over(Arc::new(broker), None)
        .render_merged_aggregations(
            &live_target(),
            params,
            QueryReading {
                context: &context(),
                language_targeting: LanguageTargeting::Specification,
            },
            vec![EntityParts {
                entity_id: uri("urn:ngsi-ld:T:A"),
                local: LocalPart::Excluded,
                answered: vec![answered(5).await],
                keys: Vec::new(),
            }],
            InstanceNarrowing::ByEachHolder,
        )
        .await
}

/// `avg` of the attribute `attrs`, `pick` or `omit` names.
fn averaging(attrs: Option<&str>, pick: Option<&str>, omit: Option<&str>) -> AdmittedTemporalRequest {
    let terms = |name: Option<&str>| {
        name.map(|name| {
            vec![WrittenProjectionTerm {
                name: name.parse().expect("a valid name"),
                linked: Vec::new(),
            }]
        })
    };
    let mut params = TemporalQueryParameters::clone(&aggregated_query());
    params.attrs = attrs.map(|name| vec![name.parse().expect("a valid name")]);
    params.pick = terms(pick);
    params.omit = terms(omit);
    admitted(params)
}

/// Clause 5.7.4.4 judges the requested Attributes over the merged entity, so
/// a String a source holds refuses `avg` (Table 4.5.19.1-1) wherever the
/// Attribute is named, beside a Number of another period too, and one that is
/// not named refuses nothing.
#[tokio::test]
async fn a_requested_attribute_a_method_is_not_defined_for_refuses_the_request() {
    let string = [RecordedValueKind::String];
    let both = [RecordedValueKind::Number, RecordedValueKind::String];
    for (shapes, params) in [
        (string.as_slice(), averaging(Some("speed"), None, None)),
        (string.as_slice(), averaging(None, Some("speed"), None)),
        (both.as_slice(), averaging(Some("speed"), None, None)),
    ] {
        let Err(refused) = rendered_over(shapes, &params).await else {
            panic!("the request is refused: {params:?}");
        };
        assert!(
            matches!(
                &refused,
                TemporalError::Request(ParameterError::AggregationIneligible { attribute, method: AggrMethod::Avg }) if attribute.as_str() == SPEED
            ),
            "{refused:?}"
        );
    }
    for params in [aggregated_query(), averaging(None, None, Some("brand"))] {
        let rendering = rendered_over(&string, &params).await.expect("an attribute not named is not judged");
        assert_eq!(rendering.entities.len(), 1, "{params:?}");
    }
}

/// Clause 5.7.4.4 raises `InvalidRequest` for a requested Attribute a method is
/// not defined for, so a String beside a Number of one period refuses the
/// request as one of another period does, and as one Entity held whole. Where
/// the Attribute is not named the period itself is what refuses it.
#[tokio::test]
async fn a_requested_attribute_is_judged_before_the_values_of_a_period_are() {
    let mixing = || holding(&[RecordedValueKind::Number, RecordedValueKind::String]).mixing(uri("urn:ngsi-ld:T:A"));
    let Err(ineligible) = rendered_by(mixing(), &averaging(Some("speed"), None, None)).await else {
        panic!("the request is refused");
    };
    assert!(
        matches!(&ineligible, TemporalError::Request(ParameterError::AggregationIneligible { .. })),
        "{ineligible:?}"
    );
    let Err(mixed) = rendered_by(mixing(), &aggregated_query()).await else {
        panic!("the request is refused");
    };
    assert!(mixed.refuses_the_aggregate(), "{mixed:?}");
}

/// An Attribute one part holds and another does not is judged by the part that
/// holds it, and one no part holds is left out of the answer.
#[tokio::test]
async fn an_eligible_attribute_and_one_no_part_holds_refuse_nothing() {
    for (shapes, params) in [
        ([RecordedValueKind::Number].as_slice(), averaging(Some("speed"), None, None)),
        ([].as_slice(), averaging(Some("speed"), None, None)),
        ([RecordedValueKind::Number].as_slice(), averaging(Some("brand"), None, None)),
    ] {
        let rendering = rendered_over(shapes, &params).await.expect("the request is eligible");
        assert_eq!(rendering.entities.len(), 1, "{params:?}");
    }
}

/// Clause 5.7.3.4 leaves out an entity without data in the interval of the
/// temporal query, or of the Attributes specified. A retrieval with neither answers
/// what a holder has of the entity, though that be nothing to aggregate.
#[tokio::test]
async fn an_entity_without_an_attribute_is_rendered_where_nothing_restricts_the_retrieval() {
    let scoped = || {
        document(json!({
            "id": "urn:ngsi-ld:T:A",
            "type": "Thing",
            "scope": [{"type": "Property", "value": "/a", "observedAt": "2024-01-01T00:30:00Z"}]
        }))
    };
    let mut unrestricted = TemporalQueryParameters::clone(&aggregated_query());
    (unrestricted.timerel, unrestricted.time_at) = (None, None);
    let mut listing = unrestricted.clone();
    listing.attrs = Some(vec!["speed".parse().expect("a valid name")]);
    for (params, rendered) in [(admitted(unrestricted), 1), (admitted(listing), 0), (aggregated_query(), 0)] {
        let rendering = service_over(Arc::new(StubBroker::new([])), None)
            .render_merged_aggregations(
                &live_target(),
                &params,
                QueryReading {
                    context: &context(),
                    language_targeting: LanguageTargeting::Specification,
                },
                vec![EntityParts {
                    entity_id: uri("urn:ngsi-ld:T:A"),
                    local: LocalPart::Excluded,
                    answered: vec![scoped().await],
                    keys: Vec::new(),
                }],
                InstanceNarrowing::ByEachHolder,
            )
            .await
            .expect("the merged aggregation renders");
        assert_eq!(rendering.entities.len(), rendered, "{params:?}");
    }
}
