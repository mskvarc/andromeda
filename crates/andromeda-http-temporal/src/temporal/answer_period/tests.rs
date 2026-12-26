use crate::{
    temporal::{
        TemporalQueryParameters,
        answer_period::{AnswerPeriod, SourceAggregates},
    },
    test_history::held_aggregates,
};
use andromeda_federation::{outcome::ForwardedTemporalEntities, partial_page::PartialPage};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{registration::forwarding_mode::ForwardingMode, temporal::temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
use chrono::{DateTime, Timelike, Utc};
use pct::form;
use pretty_assertions::assert_eq;
use sonic_rs::{Value, json};
use std::{collections::HashMap, num::NonZeroU32};

/// The hours a period runs from and to.
type Hours = (u32, u32);

fn id(number: u32) -> Identifier {
    format!("urn:ngsi-ld:Vehicle:{number}").parse().expect("a valid identifier")
}

fn registration(number: u32) -> Identifier {
    format!("urn:ngsi-ld:ContextSourceRegistration:{number}").parse().expect("a valid identifier")
}

fn at(hour: u32) -> DateTime<Utc> {
    format!("2024-01-01T{hour:02}:00:00Z").parse().expect("a valid instant")
}

/// The vehicle `number`, each of its `attributes` counted over the period from
/// one hour to another; without hours, no method obtained a value.
fn aggregated(number: u32, attributes: &[&str], hours: Option<Hours>) -> TemporalHistory {
    let mut vehicle = json!({"id": id(number).to_string(), "type": "Vehicle"});
    for attribute in attributes {
        let triples: Vec<Value> = hours
            .into_iter()
            .map(|(from, to)| json!([1, format!("2024-01-01T{from:02}:00:00Z"), format!("2024-01-01T{to:02}:00:00Z")]))
            .collect();
        vehicle[*attribute] = json!({"type": "Property", "totalCount": triples});
    }
    held_aggregates(&vehicle)
}

fn answered(number: u32, entities: Vec<TemporalHistory>) -> ForwardedTemporalEntities {
    ForwardedTemporalEntities {
        registration_id: Some(registration(number)),
        mode: ForwardingMode::Inclusive,
        entities,
        warnings: Vec::new(),
        linked_map: None,
        partial_pages: Vec::new(),
    }
}

/// A query for one aggregate over the whole range.
fn whole_range() -> TemporalQueryParameters {
    form::from_str("format=aggregatedValues&aggrMethods=totalCount").expect("a valid temporal query")
}

const AFTER: fn() -> TimeInterval = || TimeInterval::After(at(0));
const BEFORE: fn() -> TimeInterval = || TimeInterval::Before(at(23));

/// The hours of the period of each of `answer`.
fn hours(answer: &[TemporalHistory]) -> Vec<Option<Hours>> {
    answer
        .iter()
        .map(|history| match history {
            TemporalHistory::Aggregates(entity) => entity.period_span().map(|span| (span.start.hour(), span.end.hour())),
            TemporalHistory::Instances(_) => panic!("aggregates"),
        })
        .collect()
}

/// The entities asked about of an answer over `interval` to which `sources`
/// contributed, and the hours it is closed to once `counted` answered.
fn closed(
    interval: TimeInterval,
    mut answer: Vec<TemporalHistory>,
    sources: &[ForwardedTemporalEntities],
    counted: &[ForwardedTemporalEntities],
) -> (Vec<Identifier>, Vec<Option<Hours>>) {
    let aggregates = SourceAggregates::of(&whole_range(), sources, |_| false);
    let mut period = AnswerPeriod::of((interval, None), &answer, &aggregates, &HashMap::new());
    let asked = period
        .open()
        .map_or_default(|open| open.counting(&TemporalQueryParameters::default()).id.unwrap_or_default());
    period.settle(counted);
    period.close(&mut answer);
    (asked, hours(&answer))
}

/// Clause 4.5.19.1: the range belongs to the query, so the aggregates a source
/// computed and this broker's own share one, and the source's answer says where
/// its own lie.
#[test]
fn aggregates_of_every_holder_close_to_one_period_without_a_question() {
    let there = || aggregated(2, &["speed"], Some((8, 12)));
    for (interval, here, period) in [
        (AFTER(), (0, 14), (0, 14)),
        (AFTER(), (0, 10), (0, 12)),
        (BEFORE(), (9, 23), (8, 23)),
        (BEFORE(), (6, 23), (6, 23)),
        (TimeInterval::Unbounded, (9, 10), (8, 12)),
        (TimeInterval::Between { from: at(1), to: at(20) }, (1, 20), (1, 20)),
    ] {
        let answer = vec![aggregated(1, &["speed"], Some(here)), there()];
        assert_eq!(
            closed(interval, answer, &[answered(7, vec![there()])], &[]),
            (Vec::new(), vec![Some(period); 2]),
            "{interval:?}"
        );
    }
}

/// A source aggregated over more than the answer holds of it: an Attribute
/// `pick` left out, or an entity of another page. What it counts says where the
/// rest lies.
#[test]
fn a_source_whose_answer_is_not_shown_whole_is_asked_where_the_rest_lies() {
    let brand = || aggregated(2, &["speed", "brand"], Some((4, 17)));
    let speed = || aggregated(2, &["speed"], Some((4, 17)));
    for sources in [
        vec![answered(7, vec![brand()])],
        vec![answered(7, vec![speed(), aggregated(3, &["speed"], Some((4, 17)))])],
    ] {
        for (interval, counted, period) in [
            (AFTER(), (0, 12), (0, 12)),
            (BEFORE(), (8, 23), (8, 23)),
            (TimeInterval::Unbounded, (8, 12), (8, 12)),
        ] {
            let counted = [answered(7, vec![aggregated(2, &["speed"], Some(counted))])];
            assert_eq!(
                closed(interval, vec![speed()], &sources, &counted),
                (vec![id(2)], vec![Some(period)]),
                "{interval:?}"
            );
        }
    }
}

/// The question names what the answer shows of the open aggregates and the
/// registrations that led to them, and nothing else.
#[test]
fn only_the_open_aggregates_are_asked_about() {
    let answer = [
        aggregated(1, &["speed"], Some((0, 9))),
        aggregated(2, &["speed", "range"], Some((0, 17))),
        aggregated(4, &["load"], Some((0, 18))),
    ];
    let sources = [
        answered(7, vec![aggregated(2, &["speed", "range", "brand"], Some((0, 17)))]),
        answered(8, vec![aggregated(4, &["load"], Some((0, 18)))]),
        answered(9, vec![aggregated(3, &["brand"], Some((0, 20)))]),
    ];
    let known_ends = HashMap::new();
    let known = AnswerPeriod::of(
        (AFTER(), None),
        &answer,
        &SourceAggregates::of(&whole_range(), &sources, |_| false),
        &known_ends,
    );
    assert!(known.open().is_none(), "the answer of registration 8 ends later than what is open");

    let short = &answer[..2];
    let period = AnswerPeriod::of((AFTER(), None), short, &SourceAggregates::of(&whole_range(), &sources, |_| false), &known_ends);
    let open = period.open().expect("nothing says where vehicle 2 ends");
    let counting = open.counting(&TemporalQueryParameters::default());
    let names = |names: &[&str]| -> Vec<AttributeName> { names.iter().map(|name| name.parse().expect("a valid name")).collect() };
    assert_eq!((counting.id, counting.attrs), (Some(vec![id(2)]), Some(names(&["range", "speed"]))));
    assert_eq!(open.registrations(&[]), vec![registration(7)]);
    assert_eq!(open.registrations(&[registration(7)]), Vec::new());

    let here = SourceAggregates::of(&whole_range(), &sources, |entity_id| *entity_id == id(2));
    assert!(
        AnswerPeriod::of((AFTER(), None), short, &here, &known_ends).open().is_none(),
        "vehicle 2 is aggregated here"
    );
    let ends = HashMap::from([(id(2), at(12))]);
    let mut told = answer[..2].to_vec();
    let period = AnswerPeriod::of((AFTER(), None), &told, &SourceAggregates::of(&whole_range(), &sources, |_| false), &ends);
    assert!(period.open().is_none(), "the latest instance says it");
    period.close(&mut told);
    assert_eq!(hours(&told), vec![Some((0, 12)); 2]);
}

/// A source none of whose methods obtained a value names no period, and one
/// broker holding both vehicles would end them on its last instance all the same.
#[test]
fn a_source_that_names_no_period_is_asked_for_it() {
    let sources = [answered(7, vec![aggregated(2, &["name"], None)])];
    let answer = vec![aggregated(1, &["speed"], Some((0, 14))), aggregated(2, &["name"], None)];
    let counted = [answered(7, vec![aggregated(2, &["name"], Some((0, 15)))])];
    assert_eq!(closed(AFTER(), answer, &sources, &counted), (vec![id(2)], vec![Some((0, 15)), None]));
}

/// The period a source reports bounds its aggregates, so an instance that came
/// in after them widens nothing, and it stands where the source tells no more.
#[test]
fn an_aggregate_stays_within_the_period_reported_with_it() {
    let sources = [answered(7, vec![aggregated(2, &["speed", "brand"], Some((0, 17)))])];
    let partial = ForwardedTemporalEntities {
        partial_pages: vec![PartialPage::Unranged],
        ..answered(7, vec![aggregated(2, &["speed"], Some((0, 9)))])
    };
    for (counted, end) in [
        (vec![answered(7, vec![aggregated(2, &["speed"], Some((0, 19)))])], 17),
        (vec![answered(7, vec![aggregated(5, &["speed"], Some((0, 9)))])], 17),
        (Vec::new(), 17),
        (vec![partial], 17),
    ] {
        let answer = vec![aggregated(1, &["speed"], Some((0, 8))), aggregated(2, &["speed"], Some((0, 17)))];
        assert_eq!(closed(AFTER(), answer, &sources, &counted), (vec![id(2)], vec![Some((0, end)); 2]));
    }
}

/// Clause 6.3.10: an answer that stops short ends where it stops and at no
/// bound of the query, and what lies past the stop is on the next page.
#[test]
fn an_answer_that_stops_short_ends_where_its_aggregates_do() {
    let sources = [ForwardedTemporalEntities {
        partial_pages: vec![PartialPage::Unranged],
        ..answered(7, vec![aggregated(2, &["speed", "brand"], Some((0, 10)))])
    }];
    for interval in [AFTER(), TimeInterval::Between { from: at(0), to: at(23) }] {
        let answer = vec![aggregated(1, &["speed"], Some((0, 9))), aggregated(2, &["speed"], Some((0, 10)))];
        assert_eq!(closed(interval, answer, &sources, &[]), (Vec::new(), vec![Some((0, 10)); 2]), "{interval:?}");
    }
}

/// Vehicle 1 is aggregated here from several parts, and `lastN` leaves out its
/// instance at 03:00, which its source counted. One broker holding both vehicles
/// starts them at the first instance left, the one of vehicle 2.
#[test]
fn a_source_does_not_say_where_the_others_start_once_last_n_shortened_one_of_its_entities() {
    let last = TemporalQueryParameters {
        last_n: NonZeroU32::new(1),
        ..whole_range()
    };
    let sources = [answered(
        7,
        vec![aggregated(1, &["speed"], Some((3, 23))), aggregated(2, &["speed"], Some((3, 23)))],
    )];
    let answer = [aggregated(1, &["speed"], Some((10, 23))), aggregated(2, &["speed"], Some((3, 23)))];
    let here = |entity_id: &Identifier| *entity_id == id(1);
    for (params, interval, asked) in [
        (&last, BEFORE(), true),
        (&last, TimeInterval::Between { from: at(1), to: at(23) }, false),
        (&whole_range(), BEFORE(), false),
    ] {
        let aggregates = SourceAggregates::of(params, &sources, here);
        let period = AnswerPeriod::of((interval, None), &answer, &aggregates, &HashMap::new());
        assert_eq!(period.open().is_some(), asked, "{interval:?} {:?}", params.last_n);
    }
}
