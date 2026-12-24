//! The instances an aggregate is of are the ones a listing merges, whoever
//! holds each and whichever answers first.

use crate::{
    answered_fixture::answered,
    answered_history::history_of,
    merged_instances::{
        AnsweredInstances,
        MergedInstances,
        held_instance::{HeldInstance, InstanceRole},
    },
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, instance_identity::InstanceIdentity, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::{
    TemporalHistoryRow,
    TemporalValue,
    evolution_instance::EvolutionInstance,
    temporal_document::{MergeMode, TemporalDocument, held_versions::HeldVersions},
};
use andromeda_ngsi_ld_query::{
    dataset_selector::DatasetFilter,
    projection::{expanded_projection::ExpandedProjection, returned_attributes::ReturnedAttributes},
    temporal::window::{TemporalWindow, TimeInterval},
};
use chrono::{DateTime, Utc};
use iri_rs::IriBuf;
use pretty_assertions::assert_eq;
use sonic_rs::{Value, json};
use std::slice;

/// The hour of the day the tests read.
fn at(hour: u32) -> DateTime<Utc> {
    format!("2026-11-06T{hour:02}:00:00Z").parse().expect("an instant")
}

/// An instance of `value` under `id`, observed and modified at the hours given.
fn instance(id: Option<&str>, value: u32, observed: Option<u32>, modified: u32) -> Value {
    let mut instance = json!({"type": "Property", "value": value, "createdAt": spelled(1), "modifiedAt": spelled(modified)});
    if let Some(id) = id {
        instance["instanceId"] = json!(format!("urn:i:{id}"));
    }
    if let Some(hour) = observed {
        instance["observedAt"] = json!(spelled(hour));
    }
    instance
}

fn spelled(hour: u32) -> String {
    format!("2026-11-06T{hour:02}:00:00Z")
}

/// `instance` in the dataset `name`.
fn in_dataset(mut instance: Value, name: &str) -> Value {
    instance["datasetId"] = json!(format!("urn:ngsi-ld:Dataset:{name}"));
    instance
}

/// `instance` ended at `hour`.
fn deleted(mut instance: Value, hour: u32) -> Value {
    instance["value"] = json!("urn:ngsi-ld:null");
    instance["deletedAt"] = json!(spelled(hour));
    instance
}

/// The evolution that holds `speeds`, and `brands` beside them.
async fn part(speeds: &[Value], brands: &[Value]) -> TemporalDocument {
    let mut entity = json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle"});
    if !speeds.is_empty() {
        entity["speed"] = json!(speeds);
    }
    if !brands.is_empty() {
        entity["brand"] = json!(brands);
    }
    answered(&entity).await
}

/// The rows `document` records.
fn rows_of(document: &TemporalDocument) -> Vec<TemporalHistoryRow> {
    let instances = document.instances().map(|(name, instance)| (name.clone(), vec![instance.clone()]));
    let history = history_of(instances, at(23));
    assert!(history.refusal.is_none(), "{:?}", history.refusal);
    history.rows
}

/// A whole day on `observedAt`.
fn day() -> TemporalWindow {
    window(TimeProp::Observed, TimeInterval::After(at(0)))
}

fn window(timeproperty: TimeProp, interval: TimeInterval) -> TemporalWindow {
    TemporalWindow::builder().timeproperty(timeproperty).interval(interval).build()
}

/// `rows` as a store hands over the ones `sought` finds: whole where an
/// instance without an identity was answered of their moment, and by the
/// instants that order versions otherwise. Beside each stands its row.
fn found(answered: &AnsweredInstances, rows: &[(TemporalHistoryRow, InstanceRole)]) -> (Vec<usize>, Vec<HeldInstance>) {
    let sought = answered.sought();
    let mut positions = Vec::new();
    let mut held = Vec::new();
    for (position, (row, role)) in rows.iter().enumerate() {
        let EvolutionInstance::Attribute(identity) = &row.instance else {
            panic!("an Attribute's row: {row:?}");
        };
        let stands_at = row
            .observed_at
            .map(|instant| (TimeProp::Observed, instant))
            .or(row.modified_at.map(|instant| (TimeProp::Modified, instant)));
        let of_its_attribute = sought.dated.get(&row.attribute_name);
        let found = if stands_at.zip(of_its_attribute).is_some_and(|(dated, instants)| instants.contains(&dated)) {
            HeldInstance::whole(row.clone(), *role).expect("the row reads back")
        } else if sought.identities.contains(identity) {
            HeldInstance::version(row.attribute_name.clone(), *role, identity.clone(), row.observed_at, row.modified_at).expect("the version reads")
        } else {
            continue;
        };
        positions.push(position);
        held.push(found);
    }
    (positions, held)
}

/// The value, dataset and instant of each instance that is aggregated of a
/// local part of `local` and what the sources `answered`, of the datasets `named`
/// alone.
fn aggregated(local: &TemporalDocument, answers: &[TemporalDocument], window: TemporalWindow, named: &DatasetFilter) -> Vec<String> {
    let answered = AnsweredInstances::within(answers.to_vec(), Vec::new(), window, &ReturnedAttributes::Every);
    let in_its_role = |row: TemporalHistoryRow| {
        let role = if named.selects(row.dataset_id.as_ref()) {
            InstanceRole::Aggregated
        } else {
            InstanceRole::OfAnotherDataset
        };
        (row, role)
    };
    let rows: Vec<(TemporalHistoryRow, InstanceRole)> = rows_of(local).into_iter().map(in_its_role).collect();
    let (positions, held) = found(&answered, &rows);
    let MergedInstances {
        displaced,
        aggregated,
        keys,
        deletions: _,
        refusal,
    } = answered.settle(held, None, at(23));
    assert!(keys.is_empty() && refusal.is_none(), "{keys:?} {refusal:?}");
    let displaced: Vec<usize> = displaced.into_iter().map(|position| positions[position]).collect();
    let kept = rows
        .into_iter()
        .enumerate()
        .filter(|(position, (_, role))| *role == InstanceRole::Aggregated && !displaced.contains(position))
        .map(|(_, (row, _))| row);
    summaries(kept.chain(aggregated))
}

/// What tells the instances of a test apart, in the order of the text.
fn summaries(rows: impl Iterator<Item = TemporalHistoryRow>) -> Vec<String> {
    let mut summaries: Vec<String> = rows.map(|row| summary(&row)).collect();
    summaries.sort_unstable();
    summaries
}

/// The value, dataset and instants of `row`.
fn summary(row: &TemporalHistoryRow) -> String {
    let TemporalValue::Number { number, .. } = &row.value else {
        panic!("a number: {row:?}");
    };
    format!("{number} in {:?} at {:?}, modified {:?}", row.dataset_id, row.observed_at, row.modified_at)
}

/// The instances a listing of the same parts has: the part here lacks those of
/// another dataset, whose versions the answers are settled with.
fn listed(local: &TemporalDocument, answers: &[TemporalDocument], window: TemporalWindow, named: &DatasetFilter) -> Vec<String> {
    let mut merged = local.clone();
    merged.retain_within(window);
    let entity_id = merged.id().expect("an identified entity").clone();
    let mut versions = HeldVersions::default();
    for (attribute_name, instance) in merged.instances() {
        versions.add(&entity_id, attribute_name, instance);
    }
    merged.narrow_instances(|_, instance| named.selects(instance.dataset_id()));
    let answers = answers.iter().map(|answer| {
        let mut answer = answer.clone();
        answer.retain_within(window);
        (answer, MergeMode::Inclusive)
    });
    merged.merge_all(answers, &versions, window.timeproperty);
    summaries(rows_of(&merged).into_iter())
}

/// Whatever this broker and two sources hold of one instance and its likes,
/// whichever datasets a request names and whichever source answers first, the
/// aggregate is of what the listing has.
#[tokio::test]
async fn an_aggregate_is_of_the_instances_a_listing_has() {
    let versions = [
        vec![],
        vec![instance(Some("x"), 1, Some(8), 2)],
        vec![instance(Some("x"), 2, Some(20), 1)],
        vec![instance(Some("x"), 3, Some(8), 9)],
        vec![instance(None, 1, Some(8), 3)],
        vec![instance(None, 1, Some(8), 3), instance(None, 1, Some(8), 3)],
        vec![instance(Some("y"), 1, Some(8), 2)],
        vec![in_dataset(instance(Some("x"), 1, Some(9), 2), "a")],
        vec![in_dataset(instance(None, 1, Some(8), 2), "a")],
        vec![instance(Some("x"), 4, None, 21), instance(Some("y"), 5, Some(10), 2)],
        vec![deleted(instance(Some("x"), 1, Some(21), 2), 21)],
        vec![instance(None, 4, None, 21)],
    ];
    let mut parts = Vec::new();
    for speeds in &versions {
        parts.push(part(speeds, &[]).await);
    }
    let here: Vec<&TemporalDocument> = parts
        .iter()
        .filter(|part| {
            part.instances()
                .all(|(_, instance)| instance.instance_id().is_some() && instance.deleted_at().is_none())
        })
        .collect();
    let of_a = DatasetFilter::NamedOnly(vec!["urn:ngsi-ld:Dataset:a".parse().expect("an identifier")]);
    let datasets = [DatasetFilter::Unfiltered, DatasetFilter::DefaultOnly, of_a];
    let answers = || parts.iter().flat_map(|first| parts.iter().map(move |second| [first.clone(), second.clone()]));
    for window in [
        day(),
        window(TimeProp::Modified, TimeInterval::After(at(0))),
        window(TimeProp::Observed, TimeInterval::Before(at(12))),
    ] {
        for local in &here {
            let mut local = (*local).clone();
            local.retain_within(window);
            for (named, mut answers) in datasets.iter().flat_map(|named| answers().map(move |answers| (named, answers))) {
                for answer in &mut answers {
                    answer.narrow_instances(|_, instance| named.selects(instance.dataset_id()));
                }
                let counted = aggregated(&local, &answers, window, named);
                assert_eq!(
                    counted,
                    listed(&local, &answers, window, named),
                    "{local:?} beside {answers:?} on {window:?} of {named:?}"
                );
                answers.reverse();
                assert_eq!(
                    counted,
                    aggregated(&local, &answers, window, named),
                    "{local:?} beside {answers:?} in the other order"
                );
            }
        }
    }
}

/// The instances of `brand` each of `held` and `keys` leaves, with the window
/// opening at noon.
async fn keyed_by(
    held: &[(Value, InstanceRole)],
    answers: &[TemporalDocument],
    keys: &[TemporalDocument],
) -> (Vec<usize>, Vec<TemporalHistoryRow>, Vec<TemporalHistoryRow>) {
    let answered = AnsweredInstances::within(
        answers.to_vec(),
        keys.to_vec(),
        window(TimeProp::Observed, TimeInterval::Between { from: at(12), to: at(18) }),
        &ReturnedAttributes::Every,
    );
    let mut rows = Vec::new();
    for (instance, role) in held {
        rows.extend(rows_of(&part(&[], slice::from_ref(instance)).await).into_iter().map(|row| (row, *role)));
    }
    let (positions, held) = found(&answered, &rows);
    let MergedInstances {
        displaced, aggregated, keys, ..
    } = answered.settle(held, None, at(23));
    (displaced.into_iter().map(|position| positions[position]).collect(), aggregated, keys)
}

/// An instance the answer shows keys the groups where it stands, so an older
/// version of it before the window keys nothing, whoever holds that one.
#[tokio::test]
async fn a_version_before_the_window_of_a_shown_instance_keys_nothing() {
    let (before, inside) = (instance(Some("x"), 1, Some(8), 1), instance(Some("x"), 2, Some(13), 1));
    let answer = part(&[], slice::from_ref(&inside)).await;
    let (displaced, aggregated, keys) = keyed_by(&[(before.clone(), InstanceRole::KeyAlone)], &[answer], &[]).await;
    assert_eq!((displaced, aggregated.len(), keys.len()), (vec![0], 1, 0));

    let answer = part(&[], &[before]).await;
    let (displaced, aggregated, keys) = keyed_by(&[(inside, InstanceRole::Aggregated)], &[], &[answer]).await;
    assert_eq!((displaced, aggregated.len(), keys.len()), (Vec::new(), 0, 0));
}

/// The version of another dataset that stands keys the groups, and one a source
/// answered of the named dataset that it stands in place of is not aggregated. A
/// later one takes its place.
#[tokio::test]
async fn a_version_of_another_dataset_settles_the_answers_and_keys_the_groups() {
    let (older, later) = (instance(Some("x"), 1, Some(13), 1), instance(Some("x"), 2, Some(14), 1));
    for (held, answered, aggregated_there) in [(&later, &older, 0), (&older, &later, 1)] {
        let answer = part(&[], slice::from_ref(answered)).await;
        let held = in_dataset(held.clone(), "b");
        let (displaced, aggregated, keys) = keyed_by(&[(held, InstanceRole::OfAnotherDataset)], &[answer], &[]).await;
        assert_eq!((displaced.len(), aggregated.len(), keys.len()), (aggregated_there, aggregated_there, 0));
    }
}

/// Among the instances that key the groups alone the later version stands, and
/// one placed after the window is in effect at none of its instants.
#[tokio::test]
async fn the_later_of_two_versions_before_the_window_keys_the_groups() {
    let (older, later) = (instance(Some("x"), 1, Some(8), 1), instance(Some("x"), 2, Some(9), 1));
    let after = part(&[], &[instance(Some("z"), 3, Some(19), 1)]).await;
    let answer = part(&[], slice::from_ref(&later)).await;
    let (displaced, _, keys) = keyed_by(&[(older.clone(), InstanceRole::KeyAlone)], &[], &[answer, after]).await;
    assert_eq!((displaced, keys.len()), (vec![0], 1));

    let answer = part(&[], &[older]).await;
    let (displaced, _, keys) = keyed_by(&[(later, InstanceRole::KeyAlone)], &[], &[answer]).await;
    assert_eq!((displaced, keys.len()), (Vec::new(), 0));
}

/// An Attribute the response leaves out is aggregated in no part, so its
/// instances key the groups alone, whichever way they were asked for.
#[tokio::test]
async fn an_attribute_left_out_of_the_response_keys_the_groups_alone() {
    let answer = part(&[instance(None, 1, Some(13), 1)], &[instance(None, 2, Some(13), 1)]).await;
    let speed = [IriBuf::new("https://example.com/speed").expect("an IRI")];
    let projection = ExpandedProjection::default();
    let answered = AnsweredInstances::within(vec![answer], Vec::new(), day(), &ReturnedAttributes::of(&projection, &speed));
    let merged = answered.settle(Vec::new(), None, at(23));
    let names = |rows: &[TemporalHistoryRow]| rows.iter().map(|row| row.attribute_name.to_string()).collect::<Vec<_>>();
    assert_eq!(names(&merged.aggregated), ["https://example.com/speed"]);
    assert_eq!(names(&merged.keys), ["https://example.com/brand"]);
}

/// A deletion is of no aggregate and ends the value of a key, so it is handed
/// over apart whichever way it was answered.
#[tokio::test]
async fn a_deletion_is_apart_from_the_instances_of_either_kind() {
    let aggregated = part(&[deleted(instance(Some("a"), 1, Some(13), 1), 13)], &[]).await;
    let key = part(&[], &[instance(Some("b"), 2, Some(8), 1), deleted(instance(Some("c"), 3, Some(9), 1), 9)]).await;
    let answered = AnsweredInstances::within(vec![aggregated], vec![key], day(), &ReturnedAttributes::Every);
    let merged = answered.settle(Vec::new(), None, at(23));
    let deleted_at: Vec<_> = merged.deletions.iter().map(|row| row.value.deleted_at()).collect();
    assert_eq!(
        (merged.aggregated.len(), merged.keys.len(), deleted_at),
        (0, 1, vec![Some(at(13)), Some(at(9))])
    );
}

/// A store looks for the instance an answer names by its identity, and for one
/// it does not name by the instant that dates it, among those of its Attribute.
#[tokio::test]
async fn a_store_looks_for_an_identity_or_a_moment() {
    let undated = instance(None, 4, None, 21);
    let speeds = [instance(Some("x"), 1, Some(8), 2), instance(None, 2, Some(9), 2), undated];
    let answer = part(&speeds, &[instance(None, 3, Some(10), 2)]).await;
    let sought = AnsweredInstances::within(
        vec![answer],
        Vec::new(),
        window(TimeProp::Modified, TimeInterval::Unbounded),
        &ReturnedAttributes::Every,
    )
    .sought();
    assert_eq!(
        sought.identities,
        [InstanceIdentity::from_identifier("urn:i:x".parse().expect("an identifier"))]
    );
    let of = |term: &str| format!("https://example.com/{term}").parse::<AttributeName>().expect("an Attribute");
    assert_eq!(
        sought.dated,
        [
            (of("speed"), [(TimeProp::Observed, at(9)), (TimeProp::Modified, at(21))].into()),
            (of("brand"), [(TimeProp::Observed, at(10))].into()),
        ]
        .into()
    );
}
