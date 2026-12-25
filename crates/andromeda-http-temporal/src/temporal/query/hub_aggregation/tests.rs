use crate::{
    temporal::{
        TemporalQueryParameters,
        query::{
            filter_decision::FilterDecision,
            forwarding::ForwardedHistory,
            hub_aggregation::{HubAggregates, name_by_every_part, parts_past_the_cut, with_local_parts},
            key_instances::GatheredKeys,
            merged_history::MergedTemporalHistory,
            second_round::SecondRound,
        },
    },
    test_history::{held_aggregates, held_history},
};
use andromeda_federation::{outcome::ForwardedTemporalEntities, partial_page::PartialPage, split_entities::SplitEntities, temporal_result::SourceNarrowing};
use andromeda_http_headers::ngsild_warning::{NgsiLdWarning, WarnCode};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    registration::forwarding_mode::ForwardingMode,
    temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory},
};
use andromeda_temporal::merged_parts::LocalPart;
use sonic_rs::json;
use std::collections::HashSet;

fn id(raw: &str) -> Identifier {
    raw.parse().expect("a valid identifier")
}

/// The history of the vehicle `number`, holding `speed` readings `values`.
async fn vehicle(number: u32, values: &[u32]) -> TemporalHistory {
    let instances: Vec<_> = values
        .iter()
        .enumerate()
        .map(|(minute, value)| json!({"type": "Property", "value": value, "observedAt": format!("2024-01-01T00:{minute:02}:00Z")}))
        .collect();
    held_history(json!({"id": format!("urn:ngsi-ld:Vehicle:{number}"), "type": "Vehicle", "speed": instances})).await
}

/// The instance document of a history read from a source.
fn document(history: TemporalHistory) -> TemporalDocument {
    match history {
        TemporalHistory::Instances(document) => document,
        TemporalHistory::Aggregates(entity) => panic!("an instance history, not the aggregates of {}", entity.id),
    }
}

/// One source's answer holding `entities`.
fn answered(entities: Vec<TemporalHistory>) -> ForwardedTemporalEntities {
    ForwardedTemporalEntities {
        registration_id: None,
        mode: ForwardingMode::Inclusive,
        entities,
        warnings: Vec::new(),
        linked_map: None,
        partial_pages: Vec::new(),
    }
}

fn ids_of(entities: &[TemporalHistory]) -> Vec<String> {
    entities.iter().filter_map(|entity| entity.id().map(ToString::to_string)).collect()
}

/// The aggregates of the vehicle `number`, as a source answers them.
fn aggregated_vehicle(number: u32) -> TemporalHistory {
    held_aggregates(&json!({
        "id": format!("urn:ngsi-ld:Vehicle:{number}"),
        "type": "Vehicle",
        "speed": {"type": "Property", "avg": [[1, "2024-01-01T00:00:00Z", "2024-01-01T01:00:00Z"]]},
    }))
}

/// The vehicle `number` as a source answers it among its aggregates when it has
/// none of it.
fn vehicle_without_an_aggregate(number: u32) -> TemporalHistory {
    held_aggregates(&json!({"id": format!("urn:ngsi-ld:Vehicle:{number}"), "type": "Vehicle"}))
}

/// The latest instance that selects an entity its aggregates say nothing of
/// lies past the cut of the source that stopped short (vehicle 1), and is
/// history its source did not aggregate where that one did not (vehicle 3),
/// whatever another source did. One of a dataset the query does not name
/// (vehicle 2) is neither: step S8 of clause 5.7.4.4 leaves it out.
#[tokio::test]
async fn an_instance_of_a_named_dataset_alone_is_aggregated_past_a_cut_or_asked_for() {
    let params: TemporalQueryParameters = serde_urlencoded::from_str("attrs=speed&datasetId=urn:ngsi-ld:Dataset:a").expect("a valid temporal query");
    let vehicles = |numbers: &[u32]| -> Vec<Identifier> { numbers.iter().map(|number| id(&format!("urn:ngsi-ld:Vehicle:{number}"))).collect() };
    for (partial_pages, past_the_cut, asked_again) in [(vec![PartialPage::Unranged], vec![1], vec![3]), (Vec::new(), vec![], vec![1, 3])] {
        let mut selecting = vec![vehicle(2, &[1]).await];
        for number in [1, 3] {
            let named = held_history(json!({
                "id": format!("urn:ngsi-ld:Vehicle:{number}"),
                "type": "Vehicle",
                "speed": [{"type": "Property", "value": 1, "observedAt": "2024-01-01T00:00:00Z", "datasetId": "urn:ngsi-ld:Dataset:a"}],
            }));
            selecting.push(named.await);
        }
        let answered = ForwardedHistory {
            past_the_cut: selecting,
            ..ForwardedHistory::answered_by(vec![
                ForwardedTemporalEntities {
                    partial_pages,
                    ..answered(vec![aggregated_vehicle(1), aggregated_vehicle(2)])
                },
                answered(vec![aggregated_vehicle(3)]),
            ])
        };
        let parts = parts_past_the_cut(&answered, &params, |_| false);
        pretty_assertions::assert_eq!(parts.into_iter().map(|(entity_id, _)| entity_id).collect::<Vec<_>>(), vehicles(&past_the_cut));
        let asked: HashSet<Identifier> = vehicles(&asked_again).into_iter().collect();
        pretty_assertions::assert_eq!(SecondRound::of(&HashSet::new(), HashSet::new(), &answered, &params).into_entities(), asked);
    }
}

/// An entity whose aggregates all lie past the cut of its source is aggregated
/// over its latest instances, and is not asked for its history. One that holds
/// no instance there has nothing to aggregate.
#[tokio::test]
async fn an_entity_without_an_aggregate_is_aggregated_over_what_it_holds_past_the_cut() {
    let short = ForwardedTemporalEntities {
        partial_pages: vec![PartialPage::Unranged],
        ..answered(vec![aggregated_vehicle(1), vehicle_without_an_aggregate(2), vehicle_without_an_aggregate(3)])
    };
    let history = ForwardedHistory {
        past_the_cut: vec![vehicle(2, &[1]).await, vehicle(3, &[]).await],
        ..ForwardedHistory::answered_by(vec![short])
    };
    let params = TemporalQueryParameters::default();
    let parts = parts_past_the_cut(&history, &params, |_| false);
    pretty_assertions::assert_eq!(
        parts.into_iter().map(|(entity_id, _)| entity_id).collect::<Vec<_>>(),
        vec![id("urn:ngsi-ld:Vehicle:2")]
    );
    pretty_assertions::assert_eq!(
        SecondRound::of(&HashSet::new(), HashSet::new(), &history, &params).into_entities(),
        HashSet::new()
    );
}

/// The instances that told of an unaggregated entity are no aggregate, and
/// neither is another part without any: the entity leaves when its history
/// could not be gathered, unless aggregates of another part stand for it. One
/// no part of which was left unaggregated stays without an aggregate.
#[tokio::test]
async fn an_unaggregated_entity_that_could_not_be_aggregated_here_leaves_the_merge() {
    let mut merged = MergedTemporalHistory {
        entities: vec![
            vehicle(1, &[1]).await,
            aggregated_vehicle(2),
            aggregated_vehicle(3),
            vehicle_without_an_aggregate(4),
            vehicle_without_an_aggregate(5),
        ],
        warnings: Vec::new(),
        contributions: Vec::new(),
        decision: FilterDecision::ByEachHolder,
    };
    let nothing_aggregated = HubAggregates {
        unaggregated: [1, 2, 4].map(|number| id(&format!("urn:ngsi-ld:Vehicle:{number}"))).into_iter().collect(),
        ..HubAggregates::default()
    };
    nothing_aggregated.replace_in(&mut merged);
    pretty_assertions::assert_eq!(
        ids_of(&merged.entities),
        vec!["urn:ngsi-ld:Vehicle:2", "urn:ngsi-ld:Vehicle:3", "urn:ngsi-ld:Vehicle:5"]
    );
}

/// An entity aggregated here takes the place of whatever the merge made of its
/// holders' aggregates; every other entity of the merge stays.
#[tokio::test]
async fn an_entity_aggregated_here_replaces_its_merged_holders() {
    let mut merged = MergedTemporalHistory {
        entities: vec![vehicle(1, &[1]).await, vehicle(2, &[2]).await, vehicle(3, &[3]).await],
        warnings: Vec::new(),
        contributions: Vec::new(),
        decision: FilterDecision::ByEachHolder,
    };
    let aggregated = HubAggregates {
        ids: [id("urn:ngsi-ld:Vehicle:2")].into_iter().collect(),
        unaggregated: HashSet::new(),
        entities: vec![vehicle(2, &[2, 4, 6]).await],
        warnings: vec![NgsiLdWarning::new(WarnCode::RevalidationFailed, String::from("unreadable part"))],
    };
    aggregated.replace_in(&mut merged);
    pretty_assertions::assert_eq!(
        ids_of(&merged.entities),
        vec!["urn:ngsi-ld:Vehicle:1", "urn:ngsi-ld:Vehicle:2", "urn:ngsi-ld:Vehicle:3"]
    );
    pretty_assertions::assert_eq!(merged.entities.get(1).map(TemporalHistory::instance_count), Some(3));
    pretty_assertions::assert_eq!(merged.warnings.len(), 1);
}

/// Clause 5.7.4.4 selects S2 to S4 from the local entities before the merge
/// when entities are not split: an entity the local read left out failed the
/// filters locally, so only its answered parts are aggregated, and one the read
/// returned joins its local instances to them.
#[tokio::test]
async fn only_an_entity_the_local_read_returned_joins_its_local_part() {
    let local = HashSet::from([id("urn:ngsi-ld:Vehicle:1")]);
    let parts = vec![
        (id("urn:ngsi-ld:Vehicle:1"), vec![document(vehicle(1, &[70, 80]).await)]),
        (id("urn:ngsi-ld:Vehicle:2"), vec![document(vehicle(2, &[90]).await)]),
    ];
    let joined: Vec<(String, LocalPart, Vec<usize>)> = with_local_parts(&local, parts, &mut GatheredKeys::default())
        .iter()
        .map(|part| {
            (
                part.entity_id.to_string(),
                part.local,
                part.answered.iter().map(TemporalDocument::instance_count).collect(),
            )
        })
        .collect();
    pretty_assertions::assert_eq!(
        joined,
        vec![
            (String::from("urn:ngsi-ld:Vehicle:1"), LocalPart::Included, vec![2]),
            (String::from("urn:ngsi-ld:Vehicle:2"), LocalPart::Excluded, vec![1]),
        ]
    );
}

/// Clause 4.16: whatever is given for an id is "part of the same Entity, regardless
/// of the Entity Type(s) specified". Clause 5.7.4.4 leaves a part without data of
/// the interval out, and the type it names with it.
#[test]
fn an_entity_aggregated_here_is_named_by_the_parts_that_were_not_asked_for() {
    let typed = |kind: &str, aggregated: bool| {
        let mut vehicle = json!({"id": "urn:ngsi-ld:Vehicle:1", "type": ["Vehicle", kind]});
        if aggregated {
            vehicle["load"] = json!({"type": "Property", "totalCount": [[1, "2024-01-01T00:00:00Z", "2024-01-01T01:00:00Z"]]});
        }
        held_aggregates(&vehicle)
    };
    let history = ForwardedHistory::answered_by(vec![answered(vec![typed("Lorry", true)]), answered(vec![typed("Ferry", false)])]);
    let named_under = |raw: &str| {
        let params: TemporalQueryParameters = serde_urlencoded::from_str(raw).expect("a valid temporal query");
        let mut entities = vec![aggregated_vehicle(1)];
        let narrowing = SourceNarrowing::of(&params, SplitEntities::Split).expect("the window reads back");
        name_by_every_part(&mut entities, &history, narrowing);
        let Some(TemporalHistory::Aggregates(entity)) = entities.pop() else {
            panic!("the vehicle is aggregated");
        };
        entity.type_.iter().map(ToString::to_string).collect::<Vec<_>>()
    };
    let window = "timerel=after&timeAt=2023-01-01T00:00:00Z&format=aggregatedValues&aggrMethods=totalCount&attrs=speed";
    pretty_assertions::assert_eq!(named_under(window), ["Vehicle", "Lorry"]);
}
