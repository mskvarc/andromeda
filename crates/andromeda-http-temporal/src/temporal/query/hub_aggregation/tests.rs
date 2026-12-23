use crate::{
    temporal::{
        TemporalQueryParameters,
        query::{
            forwarding::ForwardedHistory,
            hub_aggregation::{
                HubAggregates,
                asked_documents,
                entities_asked_again,
                overlapping_entities,
                parts_by_entity,
                parts_past_the_cut,
                with_local_parts,
            },
            key_instances::GatheredKeys,
            merged_history::MergedTemporalHistory,
        },
    },
    test_history::{held_aggregates, held_history},
};
use andromeda_federation::{
    outcome::ForwardedTemporalEntities,
    partial_page::PartialPage,
    result_budget::{ResultBudget, ResultLimits},
};
use andromeda_http_headers::ngsild_warning::{NgsiLdWarning, WarnCode};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    registration::forwarding_mode::ForwardingMode,
    temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory},
};
use andromeda_temporal::merged_parts::LocalPart;
use sonic_rs::json;
use std::{collections::HashSet, num::NonZeroU32};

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

/// Clause 5.7.4.4 merges every part into one entity before aggregating it: an
/// entity held locally and by a source, or by two sources, is held in more
/// than one part, and one only the local read or only one source holds is not.
#[tokio::test]
async fn an_entity_two_parts_hold_overlaps_and_one_a_single_part_holds_does_not() {
    let local = HashSet::from([id("urn:ngsi-ld:Vehicle:1"), id("urn:ngsi-ld:Vehicle:2")]);
    let sources = vec![
        answered(vec![vehicle(2, &[3]).await, vehicle(3, &[4]).await]),
        answered(vec![vehicle(3, &[5]).await, vehicle(4, &[6]).await]),
    ];
    pretty_assertions::assert_eq!(
        overlapping_entities(&local, &sources),
        vec![id("urn:ngsi-ld:Vehicle:2"), id("urn:ngsi-ld:Vehicle:3")]
    );
}

/// A part is a holder, not an answered element: one source naming an entity
/// twice still holds one part of it.
#[tokio::test]
async fn one_source_naming_an_entity_twice_holds_one_part_of_it() {
    let sources = vec![answered(vec![vehicle(5, &[1]).await, vehicle(5, &[2]).await])];
    pretty_assertions::assert_eq!(overlapping_entities(&HashSet::new(), &sources), Vec::<Identifier>::new());
}

/// Three sources holding the same entity make it one overlap, named once.
#[tokio::test]
async fn an_entity_three_sources_hold_is_named_once() {
    let sources = vec![
        answered(vec![vehicle(6, &[1]).await]),
        answered(vec![vehicle(6, &[2]).await]),
        answered(vec![vehicle(6, &[3]).await]),
    ];
    pretty_assertions::assert_eq!(overlapping_entities(&HashSet::new(), &sources), vec![id("urn:ngsi-ld:Vehicle:6")]);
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

/// A source's aggregates are the entity's while no other part exists, none at
/// all included; an entity its source did not aggregate is asked for its
/// instances like one several parts hold, one whose requested Attribute its
/// aggregates leave unjudged too, and named once when it is several of them.
#[tokio::test]
async fn an_entity_its_source_did_not_aggregate_or_judge_is_asked_again_beside_the_overlapping_ones() {
    let local = HashSet::from([id("urn:ngsi-ld:Vehicle:1"), id("urn:ngsi-ld:Vehicle:3")]);
    let sources = vec![answered(vec![
        aggregated_vehicle(1),
        aggregated_vehicle(2),
        vehicle(3, &[1]).await,
        vehicle(4, &[1]).await,
        aggregated_vehicle(5),
        vehicle_without_an_aggregate(6),
    ])];
    let answered = ForwardedHistory {
        sources,
        budget: ResultBudget::new(ResultLimits {
            distinct_entities: NonZeroU32::MIN,
            source_rows: NonZeroU32::MIN,
        }),
        refusing: Vec::new(),
        failing: Vec::new(),
        declined: None,
        unjudged: vec![id("urn:ngsi-ld:Vehicle:5"), id("urn:ngsi-ld:Vehicle:1")],
        undecided: HashSet::new(),
        past_the_cut: Vec::new(),
        latest_instants: None,
    };
    pretty_assertions::assert_eq!(
        entities_asked_again(&local, &answered, &TemporalQueryParameters::default()),
        [1, 3, 4, 5].map(|number| id(&format!("urn:ngsi-ld:Vehicle:{number}")))
    );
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
            sources: vec![
                ForwardedTemporalEntities {
                    partial_pages,
                    ..answered(vec![aggregated_vehicle(1), aggregated_vehicle(2)])
                },
                answered(vec![aggregated_vehicle(3)]),
            ],
            budget: ResultBudget::new(ResultLimits {
                distinct_entities: NonZeroU32::MIN,
                source_rows: NonZeroU32::MIN,
            }),
            refusing: Vec::new(),
            failing: Vec::new(),
            declined: None,
            unjudged: Vec::new(),
            undecided: HashSet::new(),
            past_the_cut: selecting,
            latest_instants: None,
        };
        let parts = parts_past_the_cut(&answered, &params, |_| false);
        pretty_assertions::assert_eq!(parts.into_iter().map(|(entity_id, _)| entity_id).collect::<Vec<_>>(), vehicles(&past_the_cut));
        pretty_assertions::assert_eq!(entities_asked_again(&HashSet::new(), &answered, &params), vehicles(&asked_again));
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
        sources: vec![short],
        budget: ResultBudget::new(ResultLimits {
            distinct_entities: NonZeroU32::MIN,
            source_rows: NonZeroU32::MIN,
        }),
        refusing: Vec::new(),
        failing: Vec::new(),
        declined: None,
        unjudged: Vec::new(),
        undecided: HashSet::new(),
        past_the_cut: vec![vehicle(2, &[1]).await, vehicle(3, &[]).await],
        latest_instants: None,
    };
    let params = TemporalQueryParameters::default();
    let parts = parts_past_the_cut(&history, &params, |_| false);
    pretty_assertions::assert_eq!(
        parts.into_iter().map(|(entity_id, _)| entity_id).collect::<Vec<_>>(),
        vec![id("urn:ngsi-ld:Vehicle:2")]
    );
    pretty_assertions::assert_eq!(entities_asked_again(&HashSet::new(), &history, &params), Vec::<Identifier>::new());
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

/// Every source's document of an entity joins that entity's part list, in the
/// order the sources answered, whatever order the entities came in.
#[tokio::test]
async fn the_documents_of_each_entity_are_gathered_under_it() {
    let documents = vec![
        document(vehicle(2, &[1, 2]).await),
        document(vehicle(1, &[3]).await),
        document(vehicle(2, &[4, 5, 6]).await),
    ];
    let parts = parts_by_entity(documents.into_iter());
    let gathered: Vec<(String, Vec<usize>)> = parts
        .iter()
        .map(|(entity_id, documents)| (entity_id.to_string(), documents.iter().map(TemporalDocument::instance_count).collect()))
        .collect();
    pretty_assertions::assert_eq!(
        gathered,
        vec![
            (String::from("urn:ngsi-ld:Vehicle:1"), vec![1]),
            (String::from("urn:ngsi-ld:Vehicle:2"), vec![2, 3]),
        ]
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

/// A source asked again for the overlapping entities may answer others besides; only the entities asked for are
/// aggregated here, so none the client's query did not select joins the response.
#[tokio::test]
async fn only_the_entities_asked_again_are_taken_from_the_second_round() {
    let sources = vec![answered(vec![vehicle(1, &[1, 2]).await, vehicle(2, &[3]).await])];
    let asked_for = id("urn:ngsi-ld:Vehicle:2");
    let taken: Vec<String> = asked_documents(sources, HashSet::from([&asked_for]))
        .filter_map(|document| document.id().map(ToString::to_string))
        .collect();
    pretty_assertions::assert_eq!(taken, vec![String::from("urn:ngsi-ld:Vehicle:2")]);
}
