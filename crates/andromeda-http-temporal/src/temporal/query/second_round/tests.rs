use crate::{
    temporal::{
        TemporalQueryParameters,
        query::{
            forwarding::ForwardedHistory,
            part_evidence::{AttributesRead, PartEvidence},
            second_round::{Regathered, SecondRound, asked_documents, parts_by_entity, second_query},
        },
    },
    test_history::{held_aggregates, held_history},
};
use andromeda_federation::{outcome::ForwardedTemporalEntities, partial_page::PartialPage, split_entities::SplitEntities};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    registration::forwarding_mode::ForwardingMode,
    temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory},
};
use pretty_assertions::assert_eq;
use sonic_rs::json;
use std::{collections::HashSet, slice};

fn vehicle(number: u32) -> Identifier {
    format!("urn:ngsi-ld:Vehicle:{number}").parse().expect("a valid identifier")
}

fn vehicles(numbers: &[u32]) -> HashSet<Identifier> {
    numbers.iter().copied().map(vehicle).collect()
}

fn registration(name: &str) -> Identifier {
    format!("urn:ngsi-ld:ContextSourceRegistration:{name}").parse().expect("a valid identifier")
}

/// The vehicle `number` with `values` of its speed as instances.
async fn instances(number: u32, values: &[u32]) -> TemporalHistory {
    let speed: Vec<_> = values
        .iter()
        .enumerate()
        .map(|(minute, value)| json!({"type": "Property", "value": value, "observedAt": format!("2024-01-01T00:{minute:02}:00Z")}))
        .collect();
    held_history(json!({"id": vehicle(number).to_string(), "type": "Vehicle", "speed": speed})).await
}

/// The vehicle `number` as a source answers it among its aggregates.
fn aggregates(number: u32) -> TemporalHistory {
    held_aggregates(&json!({
        "id": vehicle(number).to_string(),
        "type": "Vehicle",
        "speed": {"type": "Property", "avg": [[1, "2024-01-01T00:00:00Z", "2024-01-01T01:00:00Z"]]},
    }))
}

/// The vehicle `number` as a source answers it among its aggregates when it has
/// none of it.
fn without_an_aggregate(number: u32) -> TemporalHistory {
    held_aggregates(&json!({"id": vehicle(number).to_string(), "type": "Vehicle"}))
}

/// What the registration `name` answered, whole.
fn answered(name: &str, entities: Vec<TemporalHistory>) -> ForwardedTemporalEntities {
    ForwardedTemporalEntities {
        registration_id: Some(registration(name)),
        mode: ForwardingMode::Inclusive,
        entities,
        warnings: Vec::new(),
        linked_map: None,
        partial_pages: Vec::new(),
    }
}

/// The same answer, cut short of the window.
fn cut(answer: ForwardedTemporalEntities) -> ForwardedTemporalEntities {
    ForwardedTemporalEntities {
        partial_pages: vec![PartialPage::Unranged],
        ..answer
    }
}

/// The entities aggregated here and the ones asked for after `history`, of which
/// this broker holds `held`.
fn round_after(held: &HashSet<Identifier>, history: &ForwardedHistory) -> (HashSet<Identifier>, HashSet<Identifier>) {
    let round = SecondRound::of(held, HashSet::new(), history, &TemporalQueryParameters::default());
    let asked = round.asked.clone();
    (round.into_entities(), asked)
}

/// Clause 5.7.4.4 merges every part into one entity before aggregating it: an
/// entity held locally and by a source (1), or by two sources (2), is held in more
/// than one part, and one only the local read (3) or only one source (4) holds is
/// not. A part is a holder, not an answered element, so one that names an entity
/// twice (5) still holds one part of it.
#[test]
fn an_entity_two_parts_hold_is_aggregated_here_and_one_a_single_part_holds_is_not() {
    let history = ForwardedHistory::answered_by(vec![
        answered("a", vec![aggregates(1), aggregates(2), aggregates(5), aggregates(5)]),
        answered("b", vec![aggregates(2), aggregates(4)]),
    ]);
    assert_eq!(round_after(&vehicles(&[1, 3]), &history), (vehicles(&[1, 2]), vehicles(&[1, 2])));
}

/// A source's aggregates are the entity's while no other part exists, none at
/// all included; an entity its source did not aggregate is asked for its
/// instances like one several parts hold, and one whose requested Attribute its
/// aggregates leave unjudged too.
#[tokio::test]
async fn an_entity_its_source_did_not_aggregate_or_judge_is_asked_for_beside_the_ones_several_parts_hold() {
    let sources = vec![answered(
        "a",
        vec![
            aggregates(1),
            aggregates(2),
            instances(3, &[1]).await,
            instances(4, &[1]).await,
            aggregates(5),
            without_an_aggregate(6),
        ],
    )];
    let history = ForwardedHistory {
        unjudged: vec![vehicle(5), vehicle(1)],
        ..ForwardedHistory::answered_by(sources)
    };
    assert_eq!(round_after(&vehicles(&[1, 3]), &history), (vehicles(&[1, 3, 4, 5]), vehicles(&[1, 3, 4, 5])));
}

/// A part whose latest instances show nothing of the `attrs` list has nothing to be
/// asked for. Its entity is aggregated here all the same where another part is read
/// and this one was not aggregated (4 and 6), for the instances of one and the
/// aggregates of another don't merge.
#[tokio::test]
async fn a_part_without_a_listed_attribute_is_not_asked_for() {
    let sources = vec![
        answered(
            "a",
            vec![aggregates(1), aggregates(2), aggregates(3), aggregates(4), aggregates(5), aggregates(7)],
        ),
        answered(
            "b",
            vec![instances(4, &[1]).await, instances(5, &[1]).await, instances(6, &[1]).await, aggregates(7)],
        ),
    ];
    let listed = [("a", vehicles(&[1, 4, 7])), ("b", vehicles(&[7]))];
    let mut evidence = PartEvidence::default();
    for (source, (name, listed)) in sources.iter().zip(&listed) {
        evidence.note_listed(&registration(name), &[source], listed);
    }
    let history = ForwardedHistory {
        evidence,
        ..ForwardedHistory::answered_by(sources)
    };
    // The local read selects by the list, so what it holds of an entity is read.
    let (aggregated_here, asked) = round_after(&vehicles(&[1, 2, 6]), &history);
    assert_eq!(aggregated_here, vehicles(&[1, 4, 6, 7]));
    assert_eq!(asked, vehicles(&[1, 4, 7]), "vehicle 6 is held here alone as far as the list reads");
}

/// Clause 6.3.10: an answer that stops short may leave out the Attribute the list
/// names, so it says nothing against the part.
#[test]
fn a_part_whose_source_stopped_short_is_asked_for() {
    for (aggregated, latest) in [
        (cut(answered("a", vec![aggregates(1)])), answered("a", vec![aggregates(1)])),
        (answered("a", vec![aggregates(1)]), cut(answered("a", vec![aggregates(1)]))),
    ] {
        let mut evidence = PartEvidence::default();
        evidence.note_listed(&registration("a"), &[&latest], &HashSet::new());
        let history = ForwardedHistory {
            evidence,
            ..ForwardedHistory::answered_by(vec![aggregated])
        };
        assert_eq!(round_after(&vehicles(&[1]), &history), (vehicles(&[1]), vehicles(&[1])));
    }
}

/// An entity this broker refuses to aggregate its part of is judged where it is
/// aggregated here, which another part has it be, whatever that holds.
#[test]
fn a_refused_part_beside_one_without_a_listed_attribute_is_judged_here() {
    let source = answered("a", vec![aggregates(1)]);
    let mut evidence = PartEvidence::default();
    evidence.note_listed(&registration("a"), &[&source], &HashSet::new());
    let history = ForwardedHistory {
        evidence,
        ..ForwardedHistory::answered_by(vec![source])
    };
    let round = SecondRound::of(&vehicles(&[1, 2]), vehicles(&[1, 2]), &history, &TemporalQueryParameters::default());
    assert!(round.asked.is_empty());
    assert_eq!(round.into_entities(), vehicles(&[1]));
}

/// Clause 6.3.7: a source that disregards `format` has answered every instance of
/// the window, unless it stopped short of it, joined the entity later with the
/// latest instance of each Attribute, or counted the last n of its own part.
#[tokio::test]
async fn a_source_that_answered_every_instance_is_not_asked_for_them() {
    let params = |raw: &str| -> TemporalQueryParameters { serde_urlencoded::from_str(raw).expect("a valid temporal query") };
    let whole = answered("a", vec![instances(1, &[1, 2]).await]);
    let and_another = answered("a", vec![instances(1, &[1, 2]).await, instances(2, &[1]).await]);
    let stopped = cut(answered("a", vec![instances(1, &[1, 2]).await]));
    for (case, raw, first, sources, asked) in [
        (
            "whole",
            "format=aggregatedValues",
            &whole,
            answered("a", vec![instances(1, &[1, 2]).await]),
            vec![],
        ),
        (
            "stopped short",
            "format=aggregatedValues",
            &stopped,
            cut(answered("a", vec![instances(1, &[1, 2]).await])),
            vec![1],
        ),
        ("joined by another", "format=aggregatedValues", &whole, and_another, vec![1, 2]),
        (
            "the last n",
            "format=aggregatedValues&lastN=2",
            &whole,
            answered("a", vec![instances(1, &[1, 2]).await]),
            vec![1],
        ),
    ] {
        let history = ForwardedHistory {
            evidence: PartEvidence::of(slice::from_ref(first), &params(raw)),
            ..ForwardedHistory::answered_by(vec![sources])
        };
        let (aggregated_here, asked_for) = round_after(&HashSet::new(), &history);
        assert!(aggregated_here.contains(&vehicle(1)), "{case}");
        assert_eq!(asked_for, vehicles(&asked), "{case}");
    }
}

/// The instance count and the types of `documents`, by the entity they are of.
fn counted(documents: &[TemporalDocument]) -> Vec<(String, usize, usize)> {
    let mut counted: Vec<(String, usize, usize)> = documents
        .iter()
        .map(|document| {
            (
                document.id().map_or_default(ToString::to_string),
                document.instance_count(),
                document.types().len(),
            )
        })
        .collect();
    counted.sort();
    counted
}

/// A part joins with what its source answered already where that is all of it, or
/// holds nothing listed. One asked for its listed instances that its source then
/// says nothing of, as it may where the list selects by another dataset, joins
/// without an instance: its latest one is not all it has.
#[tokio::test]
async fn an_entity_its_source_answers_nothing_more_of_keeps_the_part_it_showed() {
    let sources = vec![
        answered("whole", vec![instances(1, &[1, 2, 3]).await]),
        answered(
            "refusing",
            vec![
                instances(1, &[9]).await,
                instances(2, &[1]).await,
                instances(3, &[1]).await,
                instances(4, &[1]).await,
            ],
        ),
    ];
    let mut evidence = PartEvidence::of(&sources[..1], &TemporalQueryParameters::default());
    evidence.note_listed(&registration("refusing"), &[&sources[1]], &vehicles(&[2, 3, 4]));
    let history = ForwardedHistory {
        evidence,
        ..ForwardedHistory::answered_by(sources)
    };
    let round = SecondRound::of(&vehicles(&[1, 2, 3]), HashSet::new(), &history, &TemporalQueryParameters::default());
    let mut again = Regathered {
        documents: instances(3, &[4, 5]).await.into_instances().into_iter().collect(),
        ..Regathered::default()
    };
    let named = |number: u32, count: usize| (vehicle(number).to_string(), count, 1);
    let known = round.known_documents(&again, AttributesRead::Listed);
    assert_eq!(counted(&known), [named(1, 1), named(1, 3), named(2, 0), named(4, 0)]);
    let known = round.known_documents(&again, AttributesRead::AsAsked);
    assert_eq!(counted(&known), [named(1, 1), named(1, 3)]);
    again.failing.push(registration("refusing"));
    let known = round.known_documents(&again, AttributesRead::Listed);
    assert_eq!(counted(&known), [named(1, 1), named(1, 3)], "a source that failed may have more");
}

/// Clause 5.7.4.4 removes the list from a split query before it is forwarded, and
/// the aggregation reads that list alone unless its periods are laid from the
/// earliest instant of the entity.
#[test]
fn the_list_is_all_that_is_read_unless_the_periods_start_with_the_entity() {
    for (raw, read) in [
        ("timerel=after&timeAt=2024-01-01T00:00:00Z&attrs=speed", AttributesRead::Listed),
        ("timerel=before&timeAt=2024-01-01T00:00:00Z&attrs=speed", AttributesRead::Listed),
        (
            "timerel=after&timeAt=2024-01-01T00:00:00Z&attrs=speed&aggrPeriodDuration=PT1H",
            AttributesRead::Listed,
        ),
        (
            "timerel=before&timeAt=2024-01-01T00:00:00Z&attrs=speed&aggrPeriodDuration=PT1H",
            AttributesRead::AsAsked,
        ),
        ("timerel=after&timeAt=2024-01-01T00:00:00Z", AttributesRead::AsAsked),
        ("timerel=after&timeAt=2024-01-01T00:00:00Z&attrs=speed&q=load%3E1", AttributesRead::AsAsked),
        ("timerel=after&timeAt=2024-01-01T00:00:00Z&attrs=speed&scopeQ=/a", AttributesRead::AsAsked),
    ] {
        let params: TemporalQueryParameters = serde_urlencoded::from_str(raw).expect("a valid temporal query");
        assert_eq!(AttributesRead::of(&params, SplitEntities::Split), read, "{raw}");
        assert_eq!(AttributesRead::of(&params, SplitEntities::Complete), AttributesRead::AsAsked, "{raw}");
    }
}

/// Clause 5.7.4.4 tells the sources of a split query no list, so a request that is to
/// carry it is one for complete entities. The `datasetId`s travel with either.
#[test]
fn the_sources_are_told_the_list_where_nothing_else_is_read() {
    let window = "timerel=after&timeAt=2024-01-01T00:00:00Z&format=aggregatedValues&aggrMethods=max";
    let before = "timerel=before&timeAt=2024-01-01T00:00:00Z&format=aggregatedValues&aggrMethods=max&aggrPeriodDuration=PT1H";
    for (raw, asked_under, told) in [
        (format!("{window}&attrs=speed"), SplitEntities::Complete, true),
        (format!("{window}&attrs=speed&datasetId=@none"), SplitEntities::Complete, true),
        (format!("{before}&attrs=speed"), SplitEntities::Split, true),
        (format!("{before}&attrs=speed&datasetId=@none"), SplitEntities::Split, false),
    ] {
        let params: TemporalQueryParameters = serde_urlencoded::from_str(&raw).expect("a valid temporal query");
        let (asked, split) = second_query(&params, SplitEntities::Split);
        assert_eq!((split, asked.attrs.is_some()), (asked_under, told), "{raw}");
        assert_eq!(asked.names_datasets(), params.names_datasets(), "{raw}");
        let (asked, split) = second_query(&params, SplitEntities::Complete);
        assert_eq!((split, asked.attrs.is_some()), (SplitEntities::Complete, true), "{raw}");
    }
}

/// Every source's document of an entity joins that entity's part list, in the
/// order the sources answered, whatever order the entities came in.
#[tokio::test]
async fn the_documents_of_each_entity_are_gathered_under_it() {
    let mut documents = Vec::new();
    for (number, values) in [(2, vec![1, 2]), (1, vec![3]), (2, vec![4, 5, 6])] {
        documents.extend(instances(number, &values).await.into_instances());
    }
    let parts = parts_by_entity(documents.into_iter());
    let gathered: Vec<(Identifier, Vec<usize>)> = parts
        .into_iter()
        .map(|(entity_id, documents)| (entity_id, documents.iter().map(TemporalDocument::instance_count).collect()))
        .collect();
    assert_eq!(gathered, vec![(vehicle(1), vec![1]), (vehicle(2), vec![2, 3])]);
}

/// A source asked again for some entities may answer others besides; only the entities asked for are
/// aggregated here, so none the client's query did not select joins the response.
#[tokio::test]
async fn only_the_entities_asked_for_are_taken_from_the_second_round() {
    let sources = vec![answered("a", vec![instances(1, &[1, 2]).await, instances(2, &[3]).await])];
    let taken: Vec<Option<Identifier>> = asked_documents(sources, &vehicles(&[2])).map(|document| document.id().cloned()).collect();
    assert_eq!(taken, vec![Some(vehicle(2))]);
}
