use crate::{
    temporal::{
        TemporalQueryParameters,
        aggregate_gap::AggregateGap,
        query::{
            forwarding::ForwardedHistory,
            unaggregated_parts::{asked_for_their_latest, join_latest, unaggregated_entities, unsettled_registrations},
            undecided_parts::entities_without_an_aggregate_before_the_cut,
        },
    },
    test_history::{held_aggregates, held_history},
};
use andromeda_entity_map::contribution::AnswerExtent;
use andromeda_federation::{dataset_keeping::DatasetKeeping, outcome::ForwardedTemporalEntities, partial_page::PartialPage};
use andromeda_http_headers::ngsild_warning::{NgsiLdWarning, WarnCode};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{registration::forwarding_mode::ForwardingMode, temporal::temporal_history::TemporalHistory};
use sonic_rs::{Value, json};
use std::collections::HashSet;

fn id(raw: &str) -> Identifier {
    raw.parse().expect("a valid identifier")
}

fn registration(name: &str) -> Identifier {
    id(&format!("urn:ngsi-ld:ContextSourceRegistration:{name}"))
}

fn warning(text: &str) -> NgsiLdWarning {
    NgsiLdWarning::new(WarnCode::MiscellaneousWarning, String::from(text))
}

/// The latest instance a source answered of the vehicle `number`.
async fn latest(number: u32) -> TemporalHistory {
    held_history(json!({
        "id": format!("urn:ngsi-ld:Vehicle:{number}"),
        "type": "Vehicle",
        "speed": [{"type": "Property", "value": 1, "observedAt": "2024-01-01T00:00:00Z"}],
    }))
    .await
}

/// The aggregates a source answered of the vehicle `number`.
fn aggregates(number: u32) -> TemporalHistory {
    held_aggregates(&json!({
        "id": format!("urn:ngsi-ld:Vehicle:{number}"),
        "type": "Vehicle",
        "speed": {"type": "Property", "avg": [[1, "2024-01-01T00:00:00Z", "2024-01-01T01:00:00Z"]]},
    }))
}

/// The vehicle `number` as a source answers it among its aggregates when it has
/// none of it.
fn without_an_aggregate(number: u32) -> TemporalHistory {
    held_aggregates(&json!({"id": format!("urn:ngsi-ld:Vehicle:{number}"), "type": "Vehicle"}))
}

/// What the registration `name` answered.
fn answered(name: &str, entities: Vec<TemporalHistory>, warnings: Vec<NgsiLdWarning>) -> ForwardedTemporalEntities {
    ForwardedTemporalEntities {
        registration_id: Some(registration(name)),
        mode: ForwardingMode::Inclusive,
        entities,
        warnings,
        linked_map: None,
        partial_pages: Vec::new(),
    }
}

fn history(sources: Vec<ForwardedTemporalEntities>, refusing: &[&str]) -> ForwardedHistory {
    ForwardedHistory {
        refusing: refusing.iter().map(|name| registration(name)).collect(),
        ..ForwardedHistory::answered_by(sources)
    }
}

/// Each answer as its registration, the entities it holds and its warnings.
fn held(history: &ForwardedHistory) -> Vec<(String, Vec<String>, usize)> {
    history
        .sources
        .iter()
        .map(|source| {
            (
                source.registration_id.as_ref().map_or_default(ToString::to_string),
                source.entities.iter().filter_map(TemporalHistory::id).map(ToString::to_string).collect(),
                source.warnings.len(),
            )
        })
        .collect()
}

fn vehicles(numbers: &[u32]) -> Vec<String> {
    numbers.iter().map(|number| format!("urn:ngsi-ld:Vehicle:{number}")).collect()
}

/// An entity the source answered no aggregates of joins its answer; one it
/// aggregated keeps the aggregates.
#[tokio::test]
async fn an_entity_the_source_left_out_joins_its_answer_and_an_aggregated_one_stays() {
    let mut history = history(vec![answered("b", vec![aggregates(1)], Vec::new())], &[]);
    join_latest(
        &mut history,
        self::history(vec![answered("b", vec![latest(1).await, latest(2).await], Vec::new())], &[]),
        &TemporalQueryParameters::default(),
    );
    pretty_assertions::assert_eq!(held(&history), vec![(registration("b").to_string(), vehicles(&[1, 2]), 0)]);
    pretty_assertions::assert_eq!(unaggregated_entities(&history.sources).collect::<Vec<_>>(), vec![&id("urn:ngsi-ld:Vehicle:2")]);
}

/// The latest instance of an entity its source aggregated leaves the answer and
/// says where the aggregate ends, unless the query names the end itself.
#[tokio::test]
async fn the_latest_instances_that_are_dropped_say_where_the_aggregates_end() {
    for (timerel, said) in [("after", true), ("before", false)] {
        let params: TemporalQueryParameters =
            serde_urlencoded::from_str(&format!("timerel={timerel}&timeAt=2024-01-01T00:00:00Z")).expect("a valid temporal query");
        let mut history = history(vec![answered("b", vec![aggregates(1)], Vec::new())], &[]);
        join_latest(
            &mut history,
            self::history(vec![answered("b", vec![latest(1).await], Vec::new())], &[]),
            &params,
        );
        pretty_assertions::assert_eq!(unaggregated_entities(&history.sources).count(), 0, "{timerel}");
        let latest = history.latest_instants.expect("the latest instances were asked for");
        pretty_assertions::assert_eq!(latest.ends.is_some(), said, "{timerel}");
    }
}

/// The latest instances of an undecided entity are kept apart from its
/// aggregates. They decide it, unless their source cut that answer short too
/// (clause 6.3.10).
#[tokio::test]
async fn the_latest_instances_of_an_undecided_entity_decide_it_when_they_are_whole() {
    for (partial_pages, undecided) in [
        (Vec::new(), HashSet::new()),
        (vec![PartialPage::Unranged], HashSet::from([id("urn:ngsi-ld:Vehicle:1")])),
    ] {
        let mut history = history(vec![answered("b", vec![aggregates(1), aggregates(2)], Vec::new())], &[]);
        history.undecided = HashSet::from([id("urn:ngsi-ld:Vehicle:1")]);
        let answer = ForwardedTemporalEntities {
            partial_pages,
            ..answered("b", vec![latest(1).await, latest(2).await], Vec::new())
        };
        join_latest(&mut history, self::history(vec![answer], &[]), &TemporalQueryParameters::default());
        pretty_assertions::assert_eq!(history.undecided, undecided);
        pretty_assertions::assert_eq!(
            history.past_the_cut.iter().filter_map(TemporalHistory::id).collect::<Vec<_>>(),
            vec![&id("urn:ngsi-ld:Vehicle:1")]
        );
        pretty_assertions::assert_eq!(unaggregated_entities(&history.sources).count(), 0);
    }
}

/// A registration sent one read per information block answers in several
/// entries: an entity every read holding it aggregated stays, and one a read
/// left out is taken from its latest instances whole.
#[tokio::test]
async fn an_entity_one_of_several_reads_left_out_is_not_taken_from_the_others() {
    let aggregated = || {
        history(
            vec![answered("b", vec![aggregates(1)], Vec::new()), answered("b", vec![aggregates(2)], Vec::new())],
            &[],
        )
    };
    let mut complete = aggregated();
    join_latest(
        &mut complete,
        history(
            vec![
                answered("b", vec![latest(1).await], Vec::new()),
                answered("b", vec![latest(2).await], Vec::new()),
            ],
            &[],
        ),
        &TemporalQueryParameters::default(),
    );
    pretty_assertions::assert_eq!(unaggregated_entities(&complete.sources).count(), 0);

    let mut lacking = aggregated();
    join_latest(
        &mut lacking,
        history(
            vec![
                answered("b", vec![latest(1).await, latest(2).await], Vec::new()),
                answered("b", vec![latest(2).await], Vec::new()),
            ],
            &[],
        ),
        &TemporalQueryParameters::default(),
    );
    let left_out = id("urn:ngsi-ld:Vehicle:2");
    assert!(unaggregated_entities(&lacking.sources).count() > 0);
    assert!(unaggregated_entities(&lacking.sources).all(|entity| *entity == left_out));
    let still_aggregated = lacking
        .sources
        .iter()
        .flat_map(|source| source.entities.iter())
        .filter(|entity| matches!(entity, TemporalHistory::Aggregates(_)))
        .filter_map(TemporalHistory::id)
        .collect::<Vec<_>>();
    pretty_assertions::assert_eq!(still_aggregated, vec![&id("urn:ngsi-ld:Vehicle:1")]);
}

/// The refusal of a source that answers its latest instances is a step of the
/// read: neither it nor its warning remains.
#[tokio::test]
async fn a_refusing_source_that_answers_its_latest_instances_loses_its_refusal() {
    let refusal = answered("b", Vec::new(), vec![warning("returned HTTP 400")]);
    let mut history = history(vec![refusal, answered("c", vec![aggregates(1)], Vec::new())], &["b"]);
    join_latest(
        &mut history,
        self::history(
            vec![
                answered("b", vec![latest(2).await], Vec::new()),
                answered("c", vec![latest(1).await], Vec::new()),
            ],
            &[],
        ),
        &TemporalQueryParameters::default(),
    );
    pretty_assertions::assert_eq!(
        held(&history),
        vec![
            (registration("c").to_string(), vehicles(&[1]), 0),
            (registration("b").to_string(), vehicles(&[2]), 0),
        ]
    );
    pretty_assertions::assert_eq!(history.refusing, Vec::<Identifier>::new());
}

/// Clause 6.3.10: latest instances that stop short leave out the entities
/// without one before the cut, so the silence of their source on an entity says
/// nothing, whether they replace its refusal, are all it was asked for, or stand
/// beside aggregates that may leave the entity out as well.
#[tokio::test]
async fn a_source_whose_latest_instances_stop_short_contributes_in_part() {
    let refusal = answered("refusing", Vec::new(), vec![warning("returned HTTP 400")]);
    let mut history = history(vec![refusal, answered("aggregating", vec![aggregates(1)], Vec::new())], &["refusing"]);
    let mut latest_of_each = Vec::new();
    for name in ["refusing", "aggregating", "silent", "whole"] {
        latest_of_each.push(ForwardedTemporalEntities {
            partial_pages: (name != "whole").then_some(PartialPage::Unranged).into_iter().collect(),
            ..answered(name, vec![latest(2).await], Vec::new())
        });
    }
    join_latest(&mut history, self::history(latest_of_each, &[]), &TemporalQueryParameters::default());
    let extents: Vec<(Identifier, AnswerExtent)> = history
        .contributions()
        .into_iter()
        .map(|contribution| (contribution.registration, contribution.extent))
        .collect();
    pretty_assertions::assert_eq!(
        extents,
        [
            (registration("aggregating"), AnswerExtent::InPart),
            (registration("refusing"), AnswerExtent::InPart),
            (registration("silent"), AnswerExtent::InPart),
            (registration("whole"), AnswerExtent::InFull),
        ]
    );
}

/// A source that refuses its latest instances too refuses for a reason of its
/// own, which the client is told once.
#[tokio::test]
async fn a_source_that_refuses_its_latest_instances_too_keeps_its_warning() {
    let refusal = || answered("b", Vec::new(), vec![warning("returned HTTP 400")]);
    let mut history = history(vec![refusal()], &["b"]);
    join_latest(&mut history, self::history(vec![refusal()], &["b"]), &TemporalQueryParameters::default());
    pretty_assertions::assert_eq!(held(&history), vec![(registration("b").to_string(), Vec::new(), 1)]);
    pretty_assertions::assert_eq!(history.refusing, vec![registration("b")]);
}

/// Clause 6.3.7: a source that refuses the representation supports the
/// normalized one, so one that gives no instances either failed: the client is
/// told that alone, and nothing further is asked of it.
#[tokio::test]
async fn a_refusing_source_that_fails_to_answer_its_latest_instances_is_failing() {
    let answer = |status: &str| answered("b", Vec::new(), vec![warning(&format!("returned HTTP {status}"))]);
    let mut history = history(vec![answer("501")], &["b"]);
    let mut latest = self::history(vec![answer("503")], &[]);
    latest.failing = vec![registration("b")];
    join_latest(&mut history, latest, &TemporalQueryParameters::default());
    pretty_assertions::assert_eq!(
        history.sources.iter().flat_map(|source| &source.warnings).collect::<Vec<_>>(),
        [&warning("returned HTTP 503")]
    );
    pretty_assertions::assert_eq!((history.refusing, history.failing), (Vec::new(), vec![registration("b")]));
}

/// What a source leaves out cannot be told when it does not answer its latest
/// instances, so its warning reaches the client.
#[tokio::test]
async fn the_warning_of_a_source_that_fails_to_answer_its_latest_instances_is_added() {
    let mut history = history(vec![answered("b", vec![aggregates(1)], vec![warning("stale")])], &[]);
    join_latest(
        &mut history,
        self::history(vec![answered("b", Vec::new(), vec![warning("stale"), warning("returned HTTP 503")])], &[]),
        &TemporalQueryParameters::default(),
    );
    pretty_assertions::assert_eq!(held(&history), vec![(registration("b").to_string(), vehicles(&[1]), 2)]);
}

/// A source that was not asked for its aggregates has no entry, and the entities
/// of its latest instances are still its part.
#[tokio::test]
async fn the_entities_of_a_source_that_left_no_entry_join_the_history() {
    let mut history = history(vec![answered("c", vec![aggregates(1)], Vec::new())], &[]);
    join_latest(
        &mut history,
        self::history(vec![answered("b", vec![latest(2).await], Vec::new())], &[]),
        &TemporalQueryParameters::default(),
    );
    pretty_assertions::assert_eq!(
        held(&history),
        vec![
            (registration("c").to_string(), vehicles(&[1]), 0),
            (registration("b").to_string(), vehicles(&[2]), 0),
        ]
    );
}

/// A source told every Attribute the client asks for judged them all, so only
/// the one that refused is asked for its latest instances; one told too few
/// may have left an entity out of its answer, so every one that answered is.
/// Where the instances also select by the datasets their sources leave out, one
/// that was not asked for its aggregates may hold them alone.
#[tokio::test]
async fn only_the_sources_that_left_the_gap_are_asked_again() {
    let mut history = history(
        vec![
            answered("answering", vec![aggregates(1)], Vec::new()),
            answered("refusing", Vec::new(), Vec::new()),
        ],
        &["refusing"],
    );
    history.failing = vec![registration("failing")];
    pretty_assertions::assert_eq!(asked(AggregateGap::Closed, DatasetKeeping::Sources, &history), Vec::<&str>::new());
    pretty_assertions::assert_eq!(asked(AggregateGap::Refusal, DatasetKeeping::Sources, &history), vec!["refusing"]);
    let every_other = vec!["answering", "refusing", "silent"];
    pretty_assertions::assert_eq!(asked(AggregateGap::Omission, DatasetKeeping::Sources, &history), every_other);
    pretty_assertions::assert_eq!(asked(AggregateGap::Omission, DatasetKeeping::SourcesBesideSelection, &history), every_other);
    history.refusing.clear();
    pretty_assertions::assert_eq!(asked(AggregateGap::Refusal, DatasetKeeping::Sources, &history), Vec::<&str>::new());
    history.sources.clear();
    pretty_assertions::assert_eq!(asked(AggregateGap::Omission, DatasetKeeping::Sources, &history), Vec::<&str>::new());
    pretty_assertions::assert_eq!(asked(AggregateGap::Omission, DatasetKeeping::SourcesBesideSelection, &history), every_other);
}

/// The registrations of `history` asked for their latest instances.
fn asked(gap: AggregateGap, keeping: DatasetKeeping, history: &ForwardedHistory) -> Vec<&'static str> {
    let unsettled = unsettled_registrations(history);
    asked_for_their_latest(gap, keeping, (history, &unsettled)).map_or_default(|reach| {
        ["answering", "refusing", "failing", "silent"]
            .into_iter()
            .filter(|name| reach.admits(&registration(name)))
            .collect()
    })
}

/// A source told every Attribute judged the entities it gives no aggregate of
/// too, and is asked nothing more, unless its answer stopped short of them
/// (clause 6.3.10).
#[tokio::test]
async fn a_source_without_an_aggregate_of_an_entity_is_asked_again_only_past_a_cut() {
    for (partial_pages, expected) in [(Vec::new(), vec![]), (vec![PartialPage::Unranged], vec!["answering"])] {
        let short = ForwardedTemporalEntities {
            partial_pages: partial_pages.clone(),
            ..answered("answering", vec![aggregates(1), without_an_aggregate(2)], Vec::new())
        };
        let told = ForwardedTemporalEntities {
            partial_pages,
            ..answered("silent", vec![aggregates(3)], Vec::new())
        };
        let mut history = history(vec![short, told], &[]);
        history.undecided = entities_without_an_aggregate_before_the_cut(&history).cloned().collect();
        pretty_assertions::assert_eq!(asked(AggregateGap::Refusal, DatasetKeeping::Sources, &history), expected);
    }
}

/// Whether the latest instance `instances` of the vehicle 1 tells that a source
/// that gave no aggregate of it had one to give, in the dataset a.
fn left_unaggregated(sources: Vec<ForwardedTemporalEntities>, instances: Vec<ForwardedTemporalEntities>) -> bool {
    let params: TemporalQueryParameters = serde_urlencoded::from_str("datasetId=urn:ngsi-ld:Dataset:a").expect("a valid temporal query");
    let mut history = history(sources, &[]);
    join_latest(&mut history, self::history(instances, &[]), &params);
    unaggregated_entities(&history.sources).count() > 0
}

/// An instance in a dataset the query does not name is none the source left
/// unaggregated, and neither is a history without one. Each read of a
/// registration is judged beside the others.
#[tokio::test]
async fn an_entity_without_an_aggregate_joins_only_by_an_instance_there_was_to_aggregate() {
    let vehicle = |speed: Option<Value>| async {
        let mut vehicle = json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle"});
        if let Some(dataset) = speed {
            vehicle["speed"] = json!([{"type": "Property", "value": 1, "observedAt": "2024-01-01T00:00:00Z", "datasetId": dataset}]);
        }
        answered("b", vec![held_history(vehicle).await], Vec::new())
    };
    for (dataset, joins) in [
        (None, false),
        (Some(json!("urn:ngsi-ld:Dataset:b")), false),
        (Some(json!("urn:ngsi-ld:Dataset:a")), true),
    ] {
        let bare = || answered("b", vec![without_an_aggregate(1)], Vec::new());
        let alone = left_unaggregated(vec![bare()], vec![vehicle(dataset.clone()).await]);
        pretty_assertions::assert_eq!(alone, joins, "{dataset:?}");
        let blocks = vec![answered("b", vec![aggregates(1)], Vec::new()), bare()];
        let named = vehicle(Some(json!("urn:ngsi-ld:Dataset:a"))).await;
        let beside = left_unaggregated(blocks, vec![named, vehicle(dataset.clone()).await]);
        pretty_assertions::assert_eq!(beside, joins, "{dataset:?} beside an aggregate");
    }
}

/// An instance past the cut of an answer says why it gives no aggregate of its
/// entity: the instance stands for it, and its history is not asked for. One the
/// answer covers is what its source left out, and so may one be where the answer
/// names no end.
#[tokio::test]
async fn an_entity_is_left_unaggregated_by_an_instance_the_cut_answer_covers() {
    let ends = |end: &str| PartialPage::Ranged(format!("DateTime 2023-01-01T00:00:00Z-{end}/*").parse().expect("a content range"));
    for (cut, left_out) in [
        (ends("2023-12-31T00:00:00Z"), vec![]),
        (ends("2024-01-02T00:00:00Z"), vec![id("urn:ngsi-ld:Vehicle:2")]),
        (PartialPage::Unranged, vec![id("urn:ngsi-ld:Vehicle:2")]),
    ] {
        let short = ForwardedTemporalEntities {
            partial_pages: vec![cut],
            ..answered("b", vec![aggregates(1), without_an_aggregate(2), without_an_aggregate(3)], Vec::new())
        };
        let mut history = history(vec![short], &[]);
        history.undecided = entities_without_an_aggregate_before_the_cut(&history).cloned().collect();
        pretty_assertions::assert_eq!(history.undecided, HashSet::from([id("urn:ngsi-ld:Vehicle:2"), id("urn:ngsi-ld:Vehicle:3")]));
        let bare = held_history(json!({"id": "urn:ngsi-ld:Vehicle:3", "type": "Vehicle"})).await;
        join_latest(
            &mut history,
            self::history(vec![answered("b", vec![latest(1).await, latest(2).await, bare], Vec::new())], &[]),
            &TemporalQueryParameters::default(),
        );
        pretty_assertions::assert_eq!(unaggregated_entities(&history.sources).cloned().collect::<Vec<_>>(), left_out);
        pretty_assertions::assert_eq!(history.undecided, HashSet::new());
        pretty_assertions::assert_eq!(history.past_the_cut.iter().map(TemporalHistory::instance_count).collect::<Vec<_>>(), vec![1, 0]);
    }
}
