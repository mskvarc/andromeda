use crate::{
    temporal::{
        TemporalQueryParameters,
        query::{
            answer_period::{SourcePeriods, close_to_ends, ends_of_sources},
            forwarding::ForwardedHistory,
        },
    },
    test_history::{held_aggregates, held_history},
};
use andromeda_federation::{
    outcome::ForwardedTemporalEntities,
    partial_page::PartialPage,
    result_budget::{ResultBudget, ResultLimits},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{registration::forwarding_mode::ForwardingMode, temporal::temporal_history::TemporalHistory};
use andromeda_temporal::latest_instants::LatestInstants;
use chrono::{DateTime, Timelike, Utc};
use pretty_assertions::assert_eq;
use sonic_rs::json;
use std::{
    collections::{HashMap, HashSet},
    num::NonZeroU32,
};

fn id(number: u32) -> Identifier {
    format!("urn:ngsi-ld:Vehicle:{number}").parse().expect("a valid identifier")
}

fn at(hour: u32) -> DateTime<Utc> {
    format!("2024-01-01T{hour:02}:00:00Z").parse().expect("a valid instant")
}

/// The aggregates of the vehicle `number` over the range from midnight to
/// `end` o'clock.
fn aggregated(number: u32, end: u32) -> TemporalHistory {
    held_aggregates(&json!({
        "id": id(number).to_string(),
        "type": "Vehicle",
        "speed": {"type": "Property", "avg": [[1, "2024-01-01T00:00:00Z", format!("2024-01-01T{end:02}:00:00Z")]]},
    }))
}

/// The vehicle `number`, no method having obtained a value for its one
/// attribute.
fn valueless(number: u32) -> TemporalHistory {
    held_aggregates(&json!({"id": id(number).to_string(), "type": "Vehicle", "name": {"type": "Property", "avg": []}}))
}

fn answered(entities: Vec<TemporalHistory>, partial_pages: Vec<PartialPage>) -> ForwardedTemporalEntities {
    ForwardedTemporalEntities {
        registration_id: None,
        mode: ForwardingMode::Inclusive,
        entities,
        warnings: Vec::new(),
        linked_map: None,
        partial_pages,
    }
}

fn history(sources: Vec<ForwardedTemporalEntities>) -> ForwardedHistory {
    ForwardedHistory {
        sources,
        budget: ResultBudget::new(ResultLimits {
            distinct_entities: NonZeroU32::MIN,
            source_rows: NonZeroU32::MIN,
        }),
        refusing: Vec::new(),
        failing: Vec::new(),
        declined: None,
        unjudged: Vec::new(),
        undecided: HashSet::new(),
        past_the_cut: Vec::new(),
        latest_instants: None,
    }
}

fn query(raw: &str) -> TemporalQueryParameters {
    serde_urlencoded::from_str(raw).expect("a valid temporal query")
}

/// The hour the range of each of `answer` ends at.
fn ends(answer: &[TemporalHistory]) -> Vec<Option<u32>> {
    answer
        .iter()
        .map(|history| match history {
            TemporalHistory::Aggregates(entity) => entity.period_span().map(|span| span.end.hour()),
            TemporalHistory::Instances(_) => panic!("aggregates"),
        })
        .collect()
}

/// A query that names its end or a period keeps the periods it is answered
/// with, and so does an answer that stops short of the window.
#[tokio::test]
async fn the_latest_instances_say_the_end_only_where_the_query_leaves_it_open() {
    let latest = held_history(json!({
        "id": id(1).to_string(),
        "type": "Vehicle",
        "speed": [{"type": "Property", "value": 1, "observedAt": "2024-01-01T12:00:00Z"}],
    }))
    .await;
    let after = "timerel=after&timeAt=2024-01-01T00:00:00Z";
    let (whole, cut) = (Vec::new, || vec![PartialPage::Unranged]);
    for (params, first, second, known) in [
        (after.to_owned(), whole(), whole(), true),
        (format!("{after}&aggrPeriodDuration=PT0S"), whole(), whole(), true),
        (format!("{after}&aggrPeriodDuration=PT1H"), whole(), whole(), false),
        ("timerel=before&timeAt=2024-01-02T00:00:00Z".to_owned(), whole(), whole(), false),
        (
            "timerel=between&timeAt=2024-01-01T00:00:00Z&endTimeAt=2024-01-02T00:00:00Z".to_owned(),
            whole(),
            whole(),
            false,
        ),
        (after.to_owned(), cut(), whole(), false),
        (after.to_owned(), whole(), cut(), false),
    ] {
        let first = history(vec![answered(vec![aggregated(1, 17)], first)]);
        let second = history(vec![answered(vec![latest.clone()], second)]);
        assert_eq!(ends_of_sources(&query(&params), &first, &second).is_some(), known, "{params}");
    }
}

/// An entity a source alone holds is the source's to end. One aggregated here
/// ends where its instances do, and the parts of one that could not be leave
/// open what its aggregate is of.
#[test]
fn the_end_of_an_answer_waits_for_the_aggregates_only_a_source_computed() {
    let sources = || {
        let mut history = history(vec![
            answered(vec![aggregated(1, 17), aggregated(2, 17), aggregated(3, 17)], Vec::new()),
            answered(vec![aggregated(3, 18)], Vec::new()),
        ]);
        history.latest_instants = Some(LatestInstants::default());
        history
    };
    let held_here = HashSet::from([id(2), id(4)]);
    let answer = [aggregated(1, 17), aggregated(2, 14), aggregated(3, 14), aggregated(4, 14)];
    let there = |aggregated_here: &[u32], answer: &[TemporalHistory]| -> Option<Vec<Identifier>> {
        let here: HashSet<Identifier> = aggregated_here.iter().copied().map(id).collect();
        let periods = SourcePeriods::of(&mut sources(), &held_here, |entity_id| here.contains(entity_id)).expect("the latest instances are known");
        periods
            .source_aggregates(answer)
            .map(|there| there.into_iter().filter_map(TemporalHistory::id).cloned().collect())
    };
    assert_eq!(there(&[2, 3], &answer), Some(vec![id(1)]));
    assert_eq!(there(&[2], &answer), None);
    assert_eq!(there(&[2], &answer[..2]), Some(vec![id(1)]), "an entity the answer leaves out settles nothing");
    let mut unasked = sources();
    unasked.latest_instants = None;
    assert!(SourcePeriods::of(&mut unasked, &held_here, |_| false).is_none());
}

/// Clause 4.5.19.1: the range belongs to the query, so what the sources and
/// this broker aggregated ends on the latest instance any of it holds.
#[test]
fn every_aggregate_of_an_answer_ends_on_the_latest_instance_it_holds() {
    for (answer, known, end) in [
        (vec![aggregated(1, 17)], vec![(1, 12)], vec![Some(12)]),
        (vec![aggregated(1, 17), aggregated(2, 18)], vec![(1, 12), (2, 11)], vec![Some(12); 2]),
        (vec![aggregated(1, 17), aggregated(2, 14)], vec![(1, 12)], vec![Some(14); 2]),
        (vec![aggregated(1, 17), valueless(2)], vec![(1, 12), (2, 15)], vec![Some(15), None]),
        (vec![aggregated(1, 17)], vec![(1, 19)], vec![Some(17)]),
    ] {
        let mut answer = answer;
        let known: HashMap<Identifier, DateTime<Utc>> = known.into_iter().map(|(number, hour)| (id(number), at(hour))).collect();
        close_to_ends(&mut answer, &known);
        assert_eq!(ends(&answer), end, "{known:?}");
        let starts = answer.iter().filter_map(|history| history.instant_span(query("").timeproperty_or_default()));
        assert!(starts.into_iter().all(|(start, _)| start == at(0)), "the start is the one the query names");
    }
}
