use crate::{
    temporal::{
        aggregate_gap::AggregateGap,
        query::{
            dataset_keeping::DatasetKeeping,
            forwarding::ForwardedHistory,
            unaggregated_parts::{asked_for_their_latest, join_latest, unaggregated_entities},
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
use andromeda_ngsi_ld_model::{registration::forwarding_mode::ForwardingMode, temporal::temporal_history::TemporalHistory};
use sonic_rs::json;
use std::{collections::HashSet, num::NonZeroU32};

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
        sources,
        budget: ResultBudget::new(ResultLimits {
            distinct_entities: NonZeroU32::MIN,
            source_rows: NonZeroU32::MIN,
        }),
        failing: Vec::new(),
        unjudged: Vec::new(),
        undecided: HashSet::new(),
        past_the_cut: Vec::new(),
        refusing: refusing.iter().map(|name| registration(name)).collect(),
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
    );
    pretty_assertions::assert_eq!(held(&history), vec![(registration("b").to_string(), vehicles(&[1, 2]), 0)]);
    pretty_assertions::assert_eq!(unaggregated_entities(&history.sources).collect::<Vec<_>>(), vec![&id("urn:ngsi-ld:Vehicle:2")]);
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
        join_latest(&mut history, self::history(vec![answer], &[]));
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

/// A source that refuses its latest instances too refuses for a reason of its
/// own, which the client is told once.
#[tokio::test]
async fn a_source_that_refuses_its_latest_instances_too_keeps_its_warning() {
    let refusal = || answered("b", Vec::new(), vec![warning("returned HTTP 400")]);
    let mut history = history(vec![refusal()], &["b"]);
    join_latest(&mut history, self::history(vec![refusal()], &["b"]));
    pretty_assertions::assert_eq!(held(&history), vec![(registration("b").to_string(), Vec::new(), 1)]);
    pretty_assertions::assert_eq!(history.refusing, vec![registration("b")]);
}

/// What a source leaves out cannot be told when it does not answer its latest
/// instances, so its warning reaches the client.
#[tokio::test]
async fn the_warning_of_a_source_that_fails_to_answer_its_latest_instances_is_added() {
    let mut history = history(vec![answered("b", vec![aggregates(1)], vec![warning("stale")])], &[]);
    join_latest(
        &mut history,
        self::history(vec![answered("b", Vec::new(), vec![warning("stale"), warning("returned HTTP 503")])], &[]),
    );
    pretty_assertions::assert_eq!(held(&history), vec![(registration("b").to_string(), vehicles(&[1]), 2)]);
}

/// Clause 6.3.17: a 404 leaves no entry, and the entities the source then
/// answers are still its part.
#[tokio::test]
async fn the_entities_of_a_source_that_left_no_entry_join_the_history() {
    let mut history = history(vec![answered("c", vec![aggregates(1)], Vec::new())], &[]);
    join_latest(&mut history, self::history(vec![answered("b", vec![latest(2).await], Vec::new())], &[]));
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
    let asked = |gap: AggregateGap, keeping: DatasetKeeping| -> Vec<&str> {
        asked_for_their_latest(gap, keeping, &history).map_or_default(|reach| {
            ["answering", "refusing", "failing", "silent"]
                .into_iter()
                .filter(|name| reach.admits(&registration(name)))
                .collect()
        })
    };
    pretty_assertions::assert_eq!(asked(AggregateGap::Closed, DatasetKeeping::Sources), Vec::<&str>::new());
    pretty_assertions::assert_eq!(asked(AggregateGap::Refusal, DatasetKeeping::Sources), vec!["refusing"]);
    let every_other = vec!["answering", "refusing", "silent"];
    pretty_assertions::assert_eq!(asked(AggregateGap::Omission, DatasetKeeping::Sources), every_other);
    pretty_assertions::assert_eq!(asked(AggregateGap::Omission, DatasetKeeping::SourcesBesideSelection), every_other);
    history.refusing.clear();
    pretty_assertions::assert_eq!(asked_for_their_latest(AggregateGap::Refusal, DatasetKeeping::Sources, &history), None);
    history.sources.clear();
    pretty_assertions::assert_eq!(asked_for_their_latest(AggregateGap::Omission, DatasetKeeping::Sources, &history), None);
    assert!(
        asked_for_their_latest(AggregateGap::Omission, DatasetKeeping::SourcesBesideSelection, &history)
            .is_some_and(|reach| reach.admits(&registration("silent")) && !reach.admits(&registration("failing")))
    );
}
