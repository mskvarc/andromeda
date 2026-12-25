use crate::{
    answered_fixture::answered,
    append_intent::TemporalObservationIdentity,
    error::TemporalError,
    local_in_effect::LocalInEffect,
    local_versions::HeldVersion,
    query_reading::QueryReading,
    remote_linked::{RemoteTemporalLinkedSource, TemporalLinkedWindow},
    split_settlement::{AnsweredParts, SplitSettlement},
    stub_broker::{StubBroker, admitted, live_target, service, service_over, uri},
};
use andromeda_context_commit::{write_id::WriteId, write_ordinal::WriteOrdinal};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_linked_retrieval::{
    held::HeldIdentifiers,
    source::{RemoteReach, RemoteResolution},
};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    attribute_type::AttributeType,
    identifier::Identifier,
    instance_identity::InstanceIdentity,
    time::date_time::NgsiLdDateTime,
    time_prop::TimeProp,
    time_rel::TimeRel,
};
use andromeda_ngsi_ld_model::temporal::{
    StreamExtent,
    TemporalHistoryRow,
    TemporalValue,
    evolution_instance::EvolutionInstance,
    temporal_document::{TemporalDocument, scope_history::scope_instant},
    temporal_history::TemporalHistory,
    text_annotation::TextAnnotation,
};
use andromeda_ngsi_ld_number::JsonNumber;
use andromeda_ngsi_ld_query::{
    filter::language_targeting::LanguageTargeting,
    scope::scope_query::ScopeQuery,
    split_filter::LeafTruths,
    temporal::contributed_entities::{ContributedEntities, ContributedRendering},
};
use andromeda_ngsi_ld_representation::{join_mode::JoinMode, linked_resolution_failure::LinkedResolutionFailureKind};
use andromeda_ngsi_ld_request::query::temporal::{TemporalQueryParameters, admitted::AdmittedTemporalRequest};
use andromeda_persistence_failure::persistence_failure::PersistenceFailure;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sonic_rs::{JsonContainerTrait, JsonValueMutTrait, Value, json};
use std::{
    collections::HashMap,
    num::{NonZeroU32, NonZeroUsize},
    sync::{Arc, Mutex},
};
use uuid::Uuid;

const VEHICLE: &str = "urn:ngsi-ld:Vehicle:1";
const PARKING: &str = "urn:ngsi-ld:Parking:1";

fn at(raw: &str) -> DateTime<Utc> {
    raw.parse::<NgsiLdDateTime>().expect("a valid instant").get()
}

/// A split query over the window from 12:00 to 13:00 on `observedAt`,
/// filtering with `q`, every name a full IRI.
fn split_params(q: &str) -> TemporalQueryParameters {
    TemporalQueryParameters {
        // Clause 4.5.23 under `temporal_linked_retrieval`: a hop needs a join
        // that walks at least as deep, and the deepest hop here crosses two.
        join: Some(JoinMode::Flat),
        join_level: NonZeroU32::new(2),
        entity_type: Some("https://example.com/Vehicle".parse().expect("a valid type")),
        q: Some(q.parse().expect("a valid q")),
        timerel: Some(TimeRel::Between),
        time_at: Some(at("2020-08-01T12:00:00Z")),
        end_time_at: Some(at("2020-08-01T13:00:00Z")),
        timeproperty: Some(TimeProp::Observed),
        ..TemporalQueryParameters::default()
    }
}

/// One row of `attribute` holding `value`, observed at `observed`.
fn row(attribute: &str, family: AttributeType, value: TemporalValue, observed: &str) -> TemporalHistoryRow {
    let instant = at(observed);
    TemporalHistoryRow {
        attribute_name: attribute.parse::<AttributeName>().expect("a valid attribute IRI"),
        attribute_type: family,
        dataset_id: None,
        value,
        observed_at: Some(instant),
        recorded_at: instant,
        created_at: Some(instant),
        modified_at: Some(instant),
        instance: EvolutionInstance::Attribute(InstanceIdentity::Verbatim(uri(&format!("urn:ngsi-ld:Instance:{attribute}:{observed}")))),
        metadata: None,
        stream_extent: StreamExtent::Whole,
    }
}

fn number(value: f64) -> TemporalValue {
    TemporalValue::Number {
        number: JsonNumber::try_from(value).expect("a finite number"),
        datatype: None,
    }
}

fn free(value: f64, observed: &str) -> TemporalHistoryRow {
    row("https://example.com/free", AttributeType::Property, number(value), observed)
}

fn parked_in(observed: &str) -> TemporalHistoryRow {
    row(
        "https://example.com/parkedIn",
        AttributeType::Relationship,
        TemporalValue::Uri(uri(PARKING).as_uri().clone()),
        observed,
    )
}

/// The part of Vehicle 1 a source answered with, holding `members`.
async fn vehicle_part(members: Value) -> TemporalDocument {
    let mut answer = json!({"id": VEHICLE, "type": "Vehicle"});
    if let (Some(entity), Some(members)) = (answer.as_object_mut(), members.as_object()) {
        for (name, member) in members {
            entity.insert(name, member.clone());
        }
    }
    answered(&answer).await
}

/// [`split_params`], admitted.
fn split_query(q: &str) -> AdmittedTemporalRequest {
    admitted(split_params(q))
}

/// Which contributed entities `broker` and the answered parts keep under `q`.
async fn retained(broker: StubBroker, q: &str, in_window: &[&TemporalDocument], in_effect: &[&TemporalDocument], local: &LocalInEffect) -> Vec<Identifier> {
    let service = service(broker);
    let parts = AnsweredParts {
        in_window: in_window.to_vec(),
        in_effect: in_effect.to_vec(),
    };
    let settlement = service
        .settle_split_filters(
            &live_target(),
            &split_query(q),
            QueryReading {
                context: &ContextSpec::none(),
                language_targeting: LanguageTargeting::Specification,
            },
            &parts,
            local,
        )
        .await
        .expect("the settlement runs");
    settlement.retained.into_iter().collect()
}

/// What `broker` holds in force of Vehicle 1 under `q`, read as the
/// settlement reads it.
async fn local_in_effect(broker: StubBroker, q: &str) -> LocalInEffect {
    service(broker)
        .read_local_in_effect(
            &live_target(),
            &split_query(q),
            QueryReading {
                context: &ContextSpec::none(),
                language_targeting: LanguageTargeting::Specification,
            },
            &[uri(VEHICLE)],
        )
        .await
        .expect("the local part reads")
}

/// The Scope event rows `scope_row` states: `path` observed at `observed`.
fn scope_row(path: &str, observed: &str) -> TemporalHistoryRow {
    row(
        "https://uri.etsi.org/ngsi-ld/scope",
        AttributeType::Property,
        TemporalValue::String {
            text: path.to_owned(),
            annotation: TextAnnotation::Plain,
        },
        observed,
    )
}

/// A split query over the same window filtering with `scopeQ`.
fn scope_query(scope_q: &str) -> AdmittedTemporalRequest {
    admitted(TemporalQueryParameters {
        q: None,
        scope_q: Some(scope_q.parse::<ScopeQuery>().expect("a valid scopeQ")),
        ..split_params(ABOVE_50)
    })
}

/// What the parts of `broker` and the answered ones make of `scopeQ=/Madrid`.
async fn settled_in_madrid(broker: StubBroker, in_window: &TemporalDocument, in_effect: &[&TemporalDocument], local: &LocalInEffect) -> SplitSettlement {
    let parts = AnsweredParts {
        in_window: vec![in_window],
        in_effect: in_effect.to_vec(),
    };
    service(broker)
        .settle_split_filters(
            &live_target(),
            &scope_query("/Madrid"),
            QueryReading {
                context: &ContextSpec::none(),
                language_targeting: LanguageTargeting::Specification,
            },
            &parts,
            local,
        )
        .await
        .expect("the settlement runs")
}

/// Which contributed entities `broker` and the answered parts keep under
/// `scopeQ=/Madrid`.
async fn retained_in_madrid(broker: StubBroker, in_window: &TemporalDocument, in_effect: &[&TemporalDocument], local: &LocalInEffect) -> Vec<Identifier> {
    settled_in_madrid(broker, in_window, in_effect, local).await.retained.into_iter().collect()
}

/// The Scope `broker` holds in force for Vehicle 1 under `scopeQ=/Madrid`,
/// read as the settlement reads it.
async fn local_scope_in_effect(broker: StubBroker) -> LocalInEffect {
    service(broker)
        .read_local_in_effect(
            &live_target(),
            &scope_query("/Madrid"),
            QueryReading {
                context: &ContextSpec::none(),
                language_targeting: LanguageTargeting::Specification,
            },
            &[uri(VEHICLE)],
        )
        .await
        .expect("the local part reads")
}

const ABOVE_50: &str = "\"https://example.com/speed\">50";

/// Clause 5.7.4.4 step S2: a source answered speed 60 observed at 11:00, before
/// the window opens at 12:00, and nothing inside it, so the Vehicle is not
/// retained; the same instance observed at 12:10 is.
#[tokio::test]
async fn a_source_instance_before_the_window_selects_nothing() {
    let broker = || StubBroker::new([]).judging(uri(VEHICLE), LeafTruths::none(1));
    let nothing = LocalInEffect::default();
    let before = vehicle_part(json!({"speed": [{"type": "Property", "value": 60, "observedAt": "2020-08-01T11:00:00Z"}]})).await;
    pretty_assertions::assert_eq!(retained(broker(), ABOVE_50, &[&before], &[], &nothing).await, Vec::<Identifier>::new());
    pretty_assertions::assert_eq!(retained(broker(), ABOVE_50, &[], &[&before], &nothing).await, Vec::<Identifier>::new());
    let inside = vehicle_part(json!({"speed": [{"type": "Property", "value": 60, "observedAt": "2020-08-01T12:10:00Z"}]})).await;
    pretty_assertions::assert_eq!(retained(broker(), ABOVE_50, &[&inside], &[], &nothing).await, vec![uri(VEHICLE)]);
}

/// Clause 5.7.4.4: the leaves of a conjunction may each hold in another part,
/// every one over the instances inside the window. The broker's part holds
/// `brand` and not `speed`; the leaves come in the normal form's order, `brand`
/// before `speed`.
#[tokio::test]
async fn each_leaf_may_hold_in_another_part() {
    let q = "\"https://example.com/speed\">50;\"https://example.com/brand\"==\"Mercedes\"";
    let broker = || StubBroker::new([]).judging(uri(VEHICLE), LeafTruths::from_vec(vec![true, false]));
    let nothing = LocalInEffect::default();
    let fast = vehicle_part(json!({"speed": [{"type": "Property", "value": 60, "observedAt": "2020-08-01T12:10:00Z"}]})).await;
    pretty_assertions::assert_eq!(retained(broker(), q, &[&fast], &[], &nothing).await, vec![uri(VEHICLE)]);
    let slow = vehicle_part(json!({"speed": [{"type": "Property", "value": 40, "observedAt": "2020-08-01T12:10:00Z"}]})).await;
    pretty_assertions::assert_eq!(retained(broker(), q, &[&slow], &[], &nothing).await, Vec::<Identifier>::new());
}

/// Clauses 4.5.5.3 and 5.7.4.4: two sources hold one instance, 60 until 12:20 and
/// 40 since, and the filters read the entity, which has the 40. The same values
/// under two `instanceId`s are two instances, and either selects.
#[tokio::test]
async fn a_version_another_source_replaced_selects_nothing() {
    let broker = || StubBroker::new([]).judging(uri(VEHICLE), LeafTruths::none(1));
    let nothing = LocalInEffect::default();
    let held = |value: u32, modified: &str, name: &str| {
        let instance = json!({
            "type": "Property",
            "value": value,
            "observedAt": "2020-08-01T12:10:00Z",
            "modifiedAt": format!("2020-08-01T{modified}:00Z"),
            "instanceId": format!("urn:ngsi-ld:Instance:{name}")
        });
        vehicle_part(json!({"speed": [instance]}))
    };
    let (replaced, replacing, other) = (held(60, "12:10", "a").await, held(40, "12:20", "a").await, held(40, "12:20", "b").await);
    let below_50 = "\"https://example.com/speed\"<50";
    for (q, parts, selected) in [
        (ABOVE_50, [&replaced, &replacing], false),
        (ABOVE_50, [&replacing, &replaced], false),
        (below_50, [&replaced, &replacing], true),
        (ABOVE_50, [&replaced, &other], true),
        (below_50, [&replaced, &other], true),
    ] {
        let expected: Vec<Identifier> = selected.then(|| uri(VEHICLE)).into_iter().collect();
        pretty_assertions::assert_eq!(retained(broker(), q, &parts, &[], &nothing).await, expected, "{q}");
    }
}

/// The version of the `speed` named `a` of Vehicle 1 that this broker holds, observed
/// at 12:10 and modified at `modified`.
fn held_speed(modified: &str) -> HeldVersion {
    HeldVersion::new(
        (uri(VEHICLE), "https://example.com/speed".parse().expect("a valid attribute IRI")),
        InstanceIdentity::Verbatim(uri("urn:ngsi-ld:Instance:a")),
        (Some(at("2020-08-01T12:10:00Z")), Some(at(modified))),
        TemporalObservationIdentity {
            write_id: WriteId::from_uuid(Uuid::from_u128(1)),
            ordinal: WriteOrdinal::at(0),
        },
    )
    .expect("a version that reads")
}

/// Clauses 4.5.5.3 and 5.7.4.4: this broker holds an instance a source holds too, and
/// the filters read the version modified last, whichever of the two has it. The store
/// reads its own part, without the instance once the source has the later one.
#[tokio::test]
async fn a_version_replaced_here_or_at_a_source_selects_nothing() {
    let nothing = LocalInEffect::default();
    let answered_as = |value: u32| {
        let instance = json!({
            "type": "Property",
            "value": value,
            "observedAt": "2020-08-01T12:10:00Z",
            "modifiedAt": "2020-08-01T12:20:00Z",
            "instanceId": "urn:ngsi-ld:Instance:a"
        });
        vehicle_part(json!({"speed": [instance]}))
    };
    let (fast, slow) = (answered_as(60).await, answered_as(40).await);
    for (case, answer, here, held, selected) in [
        ("the 40 of the source replaces the 60 here", &slow, true, "2020-08-01T12:15:00Z", false),
        ("the 60 of the source replaces the 40 here", &fast, false, "2020-08-01T12:15:00Z", true),
        ("the 40 here replaces the 60 of the source", &fast, false, "2020-08-01T12:25:00Z", false),
        ("the 60 here replaces the 40 of the source", &slow, true, "2020-08-01T12:25:00Z", true),
    ] {
        let broker = StubBroker::new([])
            .judging(uri(VEHICLE), LeafTruths::from_vec(vec![here]))
            .judging_without(uri(VEHICLE), LeafTruths::none(1))
            .holding_versions(vec![held_speed(held)]);
        let expected: Vec<Identifier> = selected.then(|| uri(VEHICLE)).into_iter().collect();
        pretty_assertions::assert_eq!(retained(broker, ABOVE_50, &[answer], &[], &nothing).await, expected, "{case}");
    }
}

/// Clause 4.18 with clause 5.7.4.4: the local Scope /Madrid set at 11:00 is in
/// force at 12:00 alone, and a source's /Spain set at 11:30 supersedes it, so
/// the Vehicle is kept without the source's answer and dropped with it.
#[tokio::test]
async fn a_local_scope_in_force_a_source_event_supersedes_is_not_retained() {
    let broker = || {
        StubBroker::new([])
            .judging(uri(VEHICLE), LeafTruths::none(1))
            .holding_in_effect(uri(VEHICLE), vec![scope_row("/Madrid", "2020-08-01T11:00:00Z")])
    };
    let local = local_scope_in_effect(broker()).await;
    let window = vehicle_part(json!({"brand": [{"type": "Property", "value": "Mercedes", "observedAt": "2020-08-01T12:10:00Z"}]})).await;
    let spain = vehicle_part(json!({"scope": [{"type": "Property", "value": "/Spain", "observedAt": "2020-08-01T11:30:00Z"}]})).await;
    pretty_assertions::assert_eq!(retained_in_madrid(broker(), &window, &[], &local).await, vec![uri(VEHICLE)]);
    pretty_assertions::assert_eq!(retained_in_madrid(broker(), &window, &[&spain], &local).await, Vec::<Identifier>::new());
}

/// Clause 4.18 has one Scope in force at an instant, the latest any part holds, so
/// the entity is answered with the one that decided the filter: not with an older
/// one of the holder that answered the window, and with the removal that ended it.
/// What was set in the window stays beside it.
#[tokio::test]
async fn an_entity_is_answered_with_the_scope_that_was_in_force_when_the_window_opened() {
    let scope = |value: &str, observed: &str| json!({"type": "Property", "value": value, "observedAt": observed});
    let removed = json!({"type": "Property", "value": "urn:ngsi-ld:null", "deletedAt": "2020-08-01T11:30:00Z"});
    let brand = json!([{"type": "Property", "value": "Mercedes", "observedAt": "2020-08-01T12:10:00Z"}]);
    let older = scope("/Spain", "2020-08-01T11:00:00Z");
    let inside = scope("/Madrid", "2020-08-01T12:10:00Z");
    let later = scope("/Madrid", "2020-08-01T11:30:00Z");
    for (held, probed, answered) in [
        (json!([older]), &later, vec!["2020-08-01T11:30:00Z"]),
        (json!([older, inside]), &removed, vec!["2020-08-01T11:30:00Z", "2020-08-01T12:10:00Z"]),
        (json!([older, inside]), &older, vec!["2020-08-01T11:00:00Z", "2020-08-01T12:10:00Z"]),
    ] {
        let window = vehicle_part(json!({"brand": brand, "scope": held})).await;
        let probe = vehicle_part(json!({"scope": [probed]})).await;
        let broker = StubBroker::new([]).judging(uri(VEHICLE), LeafTruths::none(1));
        let settlement = settled_in_madrid(broker, &window, &[&probe], &LocalInEffect::default()).await;
        let contributed = ContributedEntities::new([uri(VEHICLE)], ContributedRendering::WholeWindow);
        let mut merged = [TemporalHistory::Instances(window)];
        settlement.narrowing.expect("a scope query").narrow(&mut merged, &contributed);
        let document = merged[0].instances().expect("a history of instances");
        let events: Vec<DateTime<Utc>> = document
            .instances()
            .filter(|(name, _)| name.is_scope())
            .filter_map(|(_, event)| scope_instant(event, TimeProp::Observed))
            .collect();
        pretty_assertions::assert_eq!(events, answered.into_iter().map(at).collect::<Vec<_>>(), "{probed}");
        pretty_assertions::assert_eq!(document.axis_instances().count(), 1);
    }
}

/// The Scope this broker holds in force is read beside the part it holds of the
/// window, which has it too, and clause 4.5.6 gives a Scope no `instanceId` to tell
/// one event by: each is answered once, a removal that its `deletedAt` alone dates
/// among them.
#[tokio::test]
async fn a_scope_held_here_is_answered_once() {
    let recorded = |value: TemporalValue, observed: &str| TemporalHistoryRow {
        value,
        instance: EvolutionInstance::Scope,
        ..scope_row("/Madrid", observed)
    };
    let set = |observed: &str| recorded(TemporalValue::Scopes(vec!["/Madrid".parse().expect("a scope path")]), observed);
    let removed = |observed: &str| {
        let deleted_at = observed.parse::<NgsiLdDateTime>().expect("a valid instant").get();
        recorded(TemporalValue::Tombstone { deleted_at }, observed)
    };
    let (before, inside) = ("2020-08-01T11:30:00Z", "2020-08-01T12:20:00Z");
    let madrid = |observed: &str| json!({"type": "Property", "value": "/Madrid", "observedAt": observed});
    let ended = |deleted: &str| json!({"type": "Property", "value": "urn:ngsi-ld:null", "deletedAt": deleted});
    for (rows, evolution) in [
        (vec![set(before)], json!([madrid(before)])),
        (vec![removed(before), set(inside)], json!([ended(before), madrid(inside)])),
    ] {
        let events = rows.len();
        let broker = || {
            StubBroker::new([])
                .judging(uri(VEHICLE), LeafTruths::none(1))
                .holding_in_effect(uri(VEHICLE), rows.clone())
        };
        let local = local_scope_in_effect(broker()).await;
        let window = vehicle_part(json!({"scope": evolution})).await;
        let older = vehicle_part(json!({"scope": [{"type": "Property", "value": "/Spain", "observedAt": "2020-08-01T11:00:00Z"}]})).await;
        let settlement = settled_in_madrid(broker(), &window, &[&older], &local).await;
        let mut merged = [TemporalHistory::Instances(window)];
        let contributed = ContributedEntities::new([uri(VEHICLE)], ContributedRendering::WholeWindow);
        settlement.narrowing.expect("a scope query").narrow(&mut merged, &contributed);
        pretty_assertions::assert_eq!(merged[0].instances().map(TemporalDocument::instance_count), Some(events), "{rows:?}");
    }
}

/// Clause 5.7.4.4 judges the filters over what every holder has of an entity. A Scope
/// set in the window by a part without an Attribute instance there selects the entity,
/// and is answered with it, whether this broker holds the part or a source does.
#[tokio::test]
async fn a_scope_set_in_the_window_beside_no_instance_selects_the_entity() {
    let (inside, after) = ("2020-08-01T12:20:00Z", "2020-08-01T13:20:00Z");
    let brand = json!([{"type": "Property", "value": "Mercedes", "observedAt": "2020-08-01T12:10:00Z"}]);
    for (set, selected) in [(inside, 1), (after, 0)] {
        let holding = |rows| {
            StubBroker::new([])
                .judging(uri(VEHICLE), LeafTruths::none(1))
                .holding_in_effect(uri(VEHICLE), rows)
        };
        let here = holding(vec![TemporalHistoryRow {
            value: TemporalValue::Scopes(vec!["/Madrid".parse().expect("a scope path")]),
            instance: EvolutionInstance::Scope,
            ..scope_row("/Madrid", set)
        }]);
        let held_here = local_scope_in_effect(here).await;
        let answered = vehicle_part(json!({"scope": [{"type": "Property", "value": "/Madrid", "observedAt": set}]})).await;
        let window = vehicle_part(json!({"brand": brand})).await;
        for (probed, local) in [(vec![], &held_here), (vec![&answered], &LocalInEffect::default())] {
            let settlement = settled_in_madrid(holding(Vec::new()), &window, &probed, local).await;
            pretty_assertions::assert_eq!(settlement.retained.len(), selected, "{set}");
            let mut merged = [TemporalHistory::Instances(window.clone())];
            let contributed = ContributedEntities::new([uri(VEHICLE)], ContributedRendering::WholeWindow);
            settlement.narrowing.expect("a scope query").narrow(&mut merged, &contributed);
            let events = merged[0]
                .instances()
                .map(|document| document.instances().filter(|(name, _)| name.is_scope()).count());
            pretty_assertions::assert_eq!(events, Some(selected), "{set}");
        }
    }
}

/// Clause 4.18: a query without a scope filter reads no Scope in force from
/// this broker.
#[tokio::test]
async fn a_query_without_a_scope_filter_reads_no_scope_in_force() {
    let broker = StubBroker::new([]).holding_in_effect(uri(VEHICLE), vec![scope_row("/Madrid", "2020-08-01T11:00:00Z")]);
    let local = local_in_effect(broker, ABOVE_50).await;
    assert!(local.part_of(&uri(VEHICLE)).is_none());
}

const FREE_PARKING: &str = "\"https://example.com/parkedIn\"{\"https://example.com/free\"}>0";

/// Clause 4.9 under `temporal_linked_retrieval`: a source's Relationship
/// reaches the entity this broker holds, judged on its instances inside the
/// window.
#[tokio::test]
async fn a_remote_relationship_reaches_a_local_target_over_the_window() {
    let window = vehicle_part(json!({
        "https://example.com/parkedIn": [{"type": "Relationship", "object": PARKING, "observedAt": "2020-08-01T12:10:00Z"}]
    }))
    .await;
    let nothing = LocalInEffect::default();
    let free_spots = StubBroker::new([]).paging(uri(PARKING), vec![free(3.0, "2020-08-01T12:20:00Z")]);
    pretty_assertions::assert_eq!(retained(free_spots, FREE_PARKING, &[&window], &[], &nothing).await, vec![uri(VEHICLE)]);
    let full = StubBroker::new([]).paging(uri(PARKING), vec![free(0.0, "2020-08-01T12:20:00Z")]);
    pretty_assertions::assert_eq!(retained(full, FREE_PARKING, &[&window], &[], &nothing).await, Vec::<Identifier>::new());
}

/// The Relationship this broker holds inside the window reaches its target in
/// memory too, beside a source's part of the same Vehicle.
#[tokio::test]
async fn a_local_relationship_reaches_its_target_in_memory() {
    let broker = StubBroker::new([])
        .relating(uri(VEHICLE), vec![parked_in("2020-08-01T12:10:00Z")])
        .paging(uri(PARKING), vec![free(3.0, "2020-08-01T12:20:00Z")]);
    let window = vehicle_part(json!({"brand": [{"type": "Property", "value": "Mercedes", "observedAt": "2020-08-01T12:10:00Z"}]})).await;
    let nothing = LocalInEffect::default();
    pretty_assertions::assert_eq!(retained(broker, FREE_PARKING, &[&window], &[], &nothing).await, vec![uri(VEHICLE)]);
}

/// Clause 5.7.4.4: without a value, geo or scope filter S7 is S4, so every
/// contributed entity is kept.
#[tokio::test]
async fn a_query_without_filters_keeps_every_contributed_entity() {
    let window = vehicle_part(json!({"brand": [{"type": "Property", "value": "Mercedes", "observedAt": "2020-08-01T12:10:00Z"}]})).await;
    let service = service(StubBroker::new([]));
    let params = admitted(TemporalQueryParameters {
        q: None,
        ..split_params(ABOVE_50)
    });
    let parts = AnsweredParts {
        in_window: vec![&window],
        in_effect: Vec::new(),
    };
    let settlement = service
        .settle_split_filters(
            &live_target(),
            &params,
            QueryReading {
                context: &ContextSpec::none(),
                language_targeting: LanguageTargeting::Specification,
            },
            &parts,
            &LocalInEffect::default(),
        )
        .await
        .expect("the settlement runs");
    pretty_assertions::assert_eq!(settlement.retained.into_iter().collect::<Vec<_>>(), vec![uri(VEHICLE)]);
}
const OPERATED_BY: &str = "\"https://example.com/parkedIn\"{\"https://example.com/operator\"{\"https://example.com/employees\"}}>10";

/// The remainder of the system as the entities it holds, a request it refuses,
/// and the attributes each request asked for.
#[derive(Debug)]
struct OtherHolders {
    /// What the sources answer for each entity: one history per source.
    held: HashMap<Identifier, Vec<TemporalHistory>>,
    /// Whether the remainder of the system cannot be consulted at all.
    unreachable: bool,
    /// The entities and attributes each request named, in order.
    asked: Mutex<Vec<(Identifier, Option<Vec<AttributeName>>)>>,
}

impl OtherHolders {
    fn new(held: impl IntoIterator<Item = (Identifier, Vec<TemporalHistory>)>) -> Arc<OtherHolders> {
        Arc::new(OtherHolders {
            held: held.into_iter().collect(),
            unreachable: false,
            asked: Mutex::new(Vec::new()),
        })
    }

    fn unreachable() -> Arc<OtherHolders> {
        Arc::new(OtherHolders {
            held: HashMap::new(),
            unreachable: true,
            asked: Mutex::new(Vec::new()),
        })
    }

    fn asked(&self) -> Vec<(Identifier, Option<Vec<AttributeName>>)> {
        self.asked.lock().expect("the lock is never poisoned").clone()
    }
}

#[async_trait]
impl RemoteTemporalLinkedSource for OtherHolders {
    async fn remote_reach(&self, _id: &Identifier, _context: &ContextSpec) -> RemoteReach {
        RemoteReach::SingleEntity
    }

    async fn fetch_linked_temporal(
        &self,
        id: &Identifier,
        _remaining_depth: NonZeroU32,
        _held: HeldIdentifiers<'_>,
        window: &TemporalLinkedWindow,
        _context: &ContextSpec,
    ) -> Result<RemoteResolution<TemporalHistory>, TemporalError> {
        self.asked.lock().expect("the lock is never poisoned").push((id.clone(), window.attrs.clone()));
        if self.unreachable {
            return Err(TemporalError::from(PersistenceFailure::Unavailable));
        }
        Ok(RemoteResolution {
            entities: self.held.get(id).cloned().unwrap_or_default(),
            failures: Vec::new(),
        })
    }

    fn concurrency(&self) -> NonZeroUsize {
        NonZeroUsize::MIN
    }
}

/// What a source holds of `id`, as it answers for it.
async fn held_by_source(id: &str, members: Value) -> (Identifier, Vec<TemporalHistory>) {
    let mut answer = json!({"id": id, "type": "Parking"});
    if let (Some(entity), Some(members)) = (answer.as_object_mut(), members.as_object()) {
        for (name, member) in members {
            entity.insert(name, member.clone());
        }
    }
    (uri(id), vec![TemporalHistory::Instances(answered(&answer).await)])
}

/// The settlement of `q` over the Vehicle part `window`, this broker holding
/// `broker` and the remainder of the system `others`.
async fn settled_beside(broker: StubBroker, others: &Arc<OtherHolders>, q: &str, window: &TemporalDocument) -> SplitSettlement {
    settled_under(broker, others, &split_query(q), window).await
}

/// As [`settled_beside`], under the query `params`.
async fn settled_under(broker: StubBroker, others: &Arc<OtherHolders>, params: &AdmittedTemporalRequest, window: &TemporalDocument) -> SplitSettlement {
    let service = service_over(Arc::new(broker), Some(Arc::clone(others) as Arc<dyn RemoteTemporalLinkedSource>));
    let parts = AnsweredParts {
        in_window: vec![window],
        in_effect: Vec::new(),
    };
    service
        .settle_split_filters(
            &live_target(),
            params,
            QueryReading {
                context: &ContextSpec::none(),
                language_targeting: LanguageTargeting::Specification,
            },
            &parts,
            &LocalInEffect::default(),
        )
        .await
        .expect("the settlement runs")
}

async fn parked_vehicle() -> TemporalDocument {
    vehicle_part(json!({
        "https://example.com/parkedIn": [{"type": "Relationship", "object": PARKING, "observedAt": "2020-08-01T12:10:00Z"}]
    }))
    .await
}

/// Clause 5.7.4.4: a hop target whose first half this broker holds and whose
/// second half a source holds is judged on both, so the later source instance
/// `free>0` holds where the local `free=0` alone does not.
#[tokio::test]
async fn a_target_split_between_this_broker_and_a_source_is_judged_on_both_halves() {
    let window = parked_vehicle().await;
    let local = || StubBroker::new([]).paging(uri(PARKING), vec![free(0.0, "2020-08-01T12:20:00Z")]);
    let source = OtherHolders::new([held_by_source(
        PARKING,
        json!({"https://example.com/free": [{"type": "Property", "value": 3, "observedAt": "2020-08-01T12:40:00Z"}]}),
    )
    .await]);
    pretty_assertions::assert_eq!(
        settled_beside(local(), &source, FREE_PARKING, &window)
            .await
            .retained
            .into_iter()
            .collect::<Vec<_>>(),
        vec![uri(VEHICLE)]
    );
    let silent = OtherHolders::new([]);
    pretty_assertions::assert_eq!(settled_beside(local(), &silent, FREE_PARKING, &window).await.retained.len(), 0);
}

/// Clause 5.5.13: a query with `local` uses no registration, so a hop of it reads the
/// target of this broker alone.
#[tokio::test]
async fn a_hop_of_a_query_limited_to_this_broker_asks_nobody() {
    let window = parked_vehicle().await;
    for (local, asked) in [(None, 1), (Some(true), 0)] {
        let here = StubBroker::new([]).paging(uri(PARKING), vec![free(3.0, "2020-08-01T12:20:00Z")]);
        let source = OtherHolders::new([]);
        let params = admitted(TemporalQueryParameters {
            local,
            ..split_params(FREE_PARKING)
        });
        let settlement = settled_under(here, &source, &params, &window).await;
        pretty_assertions::assert_eq!(settlement.retained.into_iter().collect::<Vec<_>>(), vec![uri(VEHICLE)], "{local:?}");
        pretty_assertions::assert_eq!(source.asked().len(), asked, "{local:?}");
    }
}

/// A target no registration of this broker records is held by two sources,
/// each with one half of it; the halves are merged before the hop is judged.
#[tokio::test]
async fn a_target_held_only_by_two_sources_is_judged_on_the_union() {
    let window = parked_vehicle().await;
    let (id, mut first) = held_by_source(
        PARKING,
        json!({"https://example.com/free": [{"type": "Property", "value": 0, "observedAt": "2020-08-01T12:20:00Z"}]}),
    )
    .await;
    let (_, second) = held_by_source(
        PARKING,
        json!({"https://example.com/free": [{"type": "Property", "value": 3, "observedAt": "2020-08-01T12:40:00Z"}]}),
    )
    .await;
    first.extend(second);
    let sources = OtherHolders::new([(id, first)]);
    let settlement = settled_beside(StubBroker::new([]), &sources, FREE_PARKING, &window).await;
    pretty_assertions::assert_eq!(settlement.retained.into_iter().collect::<Vec<_>>(), vec![uri(VEHICLE)]);
    pretty_assertions::assert_eq!(settlement.incomplete.len(), 0);
}

/// Clause 4.5.23: a source that cannot be consulted leaves its part out, the
/// part this broker holds still decides the hop, and the failure is reported.
#[tokio::test]
async fn a_failing_source_leaves_its_part_out_and_is_reported() {
    let window = parked_vehicle().await;
    let local = StubBroker::new([]).paging(uri(PARKING), vec![free(3.0, "2020-08-01T12:20:00Z")]);
    let settlement = settled_beside(local, &OtherHolders::unreachable(), FREE_PARKING, &window).await;
    pretty_assertions::assert_eq!(settlement.retained.into_iter().collect::<Vec<_>>(), vec![uri(VEHICLE)]);
    pretty_assertions::assert_eq!(
        settlement
            .incomplete
            .iter()
            .map(|failure| (failure.id.clone(), failure.kind))
            .collect::<Vec<_>>(),
        vec![(uri(PARKING), LinkedResolutionFailureKind::Unreachable)]
    );
}

/// Every depth of a two-hop term reads the union of its holders: the Parking
/// is local, the Company it names a source's, and each is asked only for the
/// attribute the hops read of it.
#[tokio::test]
async fn a_two_hop_term_reads_each_depth_from_every_holder_for_the_attributes_it_needs() {
    let window = parked_vehicle().await;
    let local = StubBroker::new([]).paging(
        uri(PARKING),
        vec![row(
            "https://example.com/operator",
            AttributeType::Relationship,
            TemporalValue::Uri(uri("urn:ngsi-ld:Company:1").as_uri().clone()),
            "2020-08-01T12:20:00Z",
        )],
    );
    let company = held_by_source(
        "urn:ngsi-ld:Company:1",
        json!({"https://example.com/employees": [{"type": "Property", "value": 40, "observedAt": "2020-08-01T12:30:00Z"}]}),
    )
    .await;
    let source = OtherHolders::new([company]);
    let settlement = settled_beside(local, &source, OPERATED_BY, &window).await;
    pretty_assertions::assert_eq!(settlement.retained.into_iter().collect::<Vec<_>>(), vec![uri(VEHICLE)]);
    let name = |iri: &str| iri.parse::<AttributeName>().expect("a valid attribute IRI");
    pretty_assertions::assert_eq!(
        source.asked(),
        vec![
            (uri(PARKING), Some(vec![name("https://example.com/operator")])),
            (uri("urn:ngsi-ld:Company:1"), Some(vec![name("https://example.com/employees")])),
        ]
    );
}

/// Clause 5.7.4.4 steps S2 and S3: the Parking was last written at 11:00 and
/// holds nothing inside the window, so the hop reads nothing of it, whether a
/// source or this broker holds it.
#[tokio::test]
async fn a_hop_target_written_only_before_the_window_satisfies_no_hop() {
    let window = parked_vehicle().await;
    let source = OtherHolders::new([held_by_source(
        PARKING,
        json!({"https://example.com/free": [{"type": "Property", "value": 3, "observedAt": "2020-08-01T11:00:00Z"}]}),
    )
    .await]);
    pretty_assertions::assert_eq!(settled_beside(StubBroker::new([]), &source, FREE_PARKING, &window).await.retained.len(), 0);
    let local = StubBroker::new([]).paging(uri(PARKING), vec![free(3.0, "2020-08-01T11:00:00Z")]);
    pretty_assertions::assert_eq!(settled_beside(local, &OtherHolders::new([]), FREE_PARKING, &window).await.retained.len(), 0);
}

/// The holders of a hop target are asked once, for the attributes the hop
/// reads of it over the window, and never for what the target held before the
/// window opened.
#[tokio::test]
async fn the_holders_are_asked_for_the_window_alone() {
    let window = parked_vehicle().await;
    let holders = OtherHolders::new([]);
    let _ = settled_beside(StubBroker::new([]), &holders, FREE_PARKING, &window).await;
    pretty_assertions::assert_eq!(
        holders.asked(),
        vec![(
            uri(PARKING),
            Some(vec!["https://example.com/free".parse::<AttributeName>().expect("a valid attribute IRI")])
        )]
    );
}

/// Clause 5.7.4.4 decides the filters over the gathered parts only of the
/// entities a source contributed to: the local read decided every other one,
/// so the settlement keeps it whatever it retained.
#[test]
fn a_settlement_drops_only_the_contributed_entities_it_did_not_retain() {
    let id = |raw: &str| raw.parse::<Identifier>().expect("a valid identifier");
    let contributed = ContributedEntities::new([id("urn:ngsi-ld:Vehicle:1"), id("urn:ngsi-ld:Vehicle:2")], ContributedRendering::Local);
    let settlement = SplitSettlement {
        retained: [id("urn:ngsi-ld:Vehicle:2")].into_iter().collect(),
        ..SplitSettlement::default()
    };
    assert!(!settlement.keeps(&contributed, &id("urn:ngsi-ld:Vehicle:1")));
    assert!(settlement.keeps(&contributed, &id("urn:ngsi-ld:Vehicle:2")));
    assert!(settlement.keeps(&contributed, &id("urn:ngsi-ld:Vehicle:3")));
}
