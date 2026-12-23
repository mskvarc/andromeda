use crate::{
    entity_type::EntityTypeValue,
    temporal::{
        StreamExtent,
        aggregated_entity::{AggregateValue, AggregatedTemporalEntity, AggregatedTriple, AggregatedValues},
        aggregation_row::{AggregationAverage, AggregationMinMax, GroupKeyValue, TemporalAggregationRow},
        period_bounds::PeriodBounds,
        temporal_document::MergeMode,
    },
};
use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, attribute_name::AttributeName, attribute_type::AttributeType, time::date_time::NgsiLdDateTime};
use andromeda_ngsi_ld_number::JsonNumber;
use andromeda_ngsi_ld_query::temporal::{aggregation_period::AggregationPeriod, window::TimeInterval};
use chrono::{DateTime, Utc};

const WEIGHT: &str = "https://uri.etsi.org/ngsi-ld/default-context/weight";

fn instant(raw: &str) -> DateTime<Utc> {
    raw.parse::<NgsiLdDateTime>().expect("a valid instant").get()
}

fn weight() -> AttributeName {
    WEIGHT.parse().expect("a valid attribute name")
}

/// The period from `start` to `end`.
fn period(start: &str, end: &str) -> PeriodBounds {
    PeriodBounds {
        start: instant(start),
        end: instant(end),
    }
}

/// One period of the weight attribute, no method having obtained a value.
fn bucket(start: &str, end: &str) -> TemporalAggregationRow {
    TemporalAggregationRow {
        attribute_name: weight(),
        attribute_type: AttributeType::Property,
        dataset_id: Some("urn:ngsi-ld:Dataset:a".parse().expect("a dataset identifier")),
        period: period(start, end),
        avg: None,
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

fn entity(rows: &[TemporalAggregationRow], methods: &[AggrMethod], depth: usize) -> AggregatedTemporalEntity {
    AggregatedTemporalEntity::from_rows(
        "urn:ngsi-ld:Vehicle:1".parse().expect("an identifier"),
        EntityTypeValue::Single("Vehicle".parse().expect("a type")),
        rows,
        methods,
        depth,
        AttributeName::clone,
    )
}

/// Clause 4.5.19 makes the first member of a triple "the value obtained after
/// applying the aggregation method over the period", which a period holding no
/// instance does not have, and clause 4.5.0 rules null out, so the hour between
/// the two stored ones has no triple for any method, a count included.
#[test]
fn a_period_holding_no_instance_has_no_triple() {
    let mut first = bucket("2026-01-01T00:00:00Z", "2026-01-01T01:00:00Z");
    first.total_count = Some(1);
    first.avg = Some(AggregationAverage::Number(JsonNumber::from(10)));
    let mut third = bucket("2026-01-01T02:00:00Z", "2026-01-01T03:00:00Z");
    third.total_count = Some(1);
    third.avg = Some(AggregationAverage::Number(JsonNumber::from(20)));
    let aggregated = entity(&[first, third], &[AggrMethod::TotalCount, AggrMethod::Avg], 0);
    let instances = &aggregated.attrs[&weight()];
    let AggregatedValues::Triples(counts) = &instances[0].aggregates[0].values else {
        panic!("totalCount is triples");
    };
    pretty_assertions::assert_eq!(counts.len(), 2);
    let AggregatedValues::Triples(averages) = &instances[0].aggregates[1].values else {
        panic!("avg is triples");
    };
    pretty_assertions::assert_eq!(
        averages,
        &vec![
            AggregatedTriple {
                value: AggregateValue::Number(JsonNumber::from(10)),
                period: period("2026-01-01T00:00:00Z", "2026-01-01T01:00:00Z"),
            },
            AggregatedTriple {
                value: AggregateValue::Number(JsonNumber::from(20)),
                period: period("2026-01-01T02:00:00Z", "2026-01-01T03:00:00Z"),
            },
        ]
    );
}

/// Clause 4.5.19: one triple per period and method, the exact numbers kept.
#[test]
fn aggregated_rows_become_typed_triples() {
    let mut first = bucket("2026-01-01T00:00:00Z", "2026-01-01T01:00:00Z");
    first.avg = Some(AggregationAverage::Number(JsonNumber::from(2)));
    first.max = Some(AggregationMinMax::Number(JsonNumber::from(9)));
    let mut second = bucket("2026-01-01T01:00:00Z", "2026-01-01T02:00:00Z");
    second.avg = Some(AggregationAverage::Number(JsonNumber::from(3)));
    second.max = Some(AggregationMinMax::Number(JsonNumber::from(8)));
    let aggregated = entity(&[first, second], &[AggrMethod::Avg, AggrMethod::Max], 0);
    let instances = &aggregated.attrs[&weight()];
    pretty_assertions::assert_eq!(instances.len(), 1);
    pretty_assertions::assert_eq!(instances[0].aggregates.len(), 2);
    let AggregatedValues::Triples(avg) = &instances[0].aggregates[0].values else {
        panic!("avg is triples");
    };
    pretty_assertions::assert_eq!(avg.len(), 2);
    pretty_assertions::assert_eq!(avg[1].value, AggregateValue::Number(JsonNumber::from(3)));
    pretty_assertions::assert_eq!(avg[0].period.start, instant("2026-01-01T00:00:00Z"));
}

/// The grouped extension nests the triples by group key, in the order of the
/// rows the store returned.
#[test]
fn grouped_aggregation_nests_by_group_key() {
    let mut kilograms = bucket("2026-01-01T00:00:00Z", "2026-01-01T01:00:00Z");
    kilograms.total_count = Some(2);
    kilograms.group_keys = vec![GroupKeyValue::Value("KGM".to_owned())];
    let mut absent = bucket("2026-01-01T00:00:00Z", "2026-01-01T01:00:00Z");
    absent.total_count = Some(1);
    absent.group_keys = vec![GroupKeyValue::Absent];
    let aggregated = entity(&[kilograms, absent], &[AggrMethod::TotalCount], 1);
    let AggregatedValues::Grouped(groups) = &aggregated.attrs[&weight()][0].aggregates[0].values else {
        panic!("the values are grouped");
    };
    pretty_assertions::assert_eq!(
        groups.keys().cloned().collect::<Vec<_>>(),
        vec![GroupKeyValue::Value("KGM".to_owned()), GroupKeyValue::Absent]
    );
}

/// Instances of one attribute are told apart by `datasetId`.
#[test]
fn two_datasets_are_two_aggregated_instances() {
    let mut default_instance = bucket("2026-01-01T00:00:00Z", "2026-01-01T01:00:00Z");
    default_instance.dataset_id = None;
    let named = bucket("2026-01-01T00:00:00Z", "2026-01-01T01:00:00Z");
    let aggregated = entity(&[default_instance, named], &[AggrMethod::TotalCount], 0);
    pretty_assertions::assert_eq!(aggregated.attrs[&weight()].len(), 2);
    assert!(aggregated.attrs[&weight()][0].dataset_id.is_none());
}

/// Hourly periods of the weight attribute from midnight, `from..to` hours,
/// each counting one instance.
fn hours(from: u32, to: u32) -> Vec<TemporalAggregationRow> {
    (from..to)
        .map(|hour| {
            let mut row = bucket(&format!("2026-01-01T{hour:02}:00:00Z"), &format!("2026-01-01T{:02}:00:00Z", hour + 1));
            row.total_count = Some(1);
            row
        })
        .collect()
}

/// Clause 6.3.10 reports an aggregated page by its periods: the least recent
/// start and the most recent end of any of them.
#[test]
fn the_period_span_runs_from_the_first_start_to_the_last_end() {
    let aggregated = entity(&hours(2, 7), &[AggrMethod::TotalCount], 0);
    pretty_assertions::assert_eq!(aggregated.period_span(), Some(period("2026-01-01T02:00:00Z", "2026-01-01T07:00:00Z")));
    pretty_assertions::assert_eq!(entity(&[], &[AggrMethod::TotalCount], 0).period_span(), None);
}

/// Clause 4.5.19.1: a whole-range aggregation reports one range, so closing an
/// entity sets every triple's bounds, at whatever depth a grouping nests them.
#[test]
fn closing_the_periods_sets_every_bound_at_any_depth() {
    let range = period("2026-01-01T00:00:00Z", "2026-01-02T00:00:00Z");
    for depth in [0, 1] {
        let mut rows = hours(2, 4);
        for (index, row) in rows.iter_mut().enumerate() {
            row.max = Some(AggregationMinMax::Boolean(true));
            row.group_keys = vec![GroupKeyValue::Value(format!("group-{index}"))];
        }
        let mut aggregated = entity(&rows, &[AggrMethod::TotalCount, AggrMethod::Max], depth);
        aggregated.close_periods_to(range);
        pretty_assertions::assert_eq!(aggregated.period_span(), Some(range), "depth {depth}");
        for aggregate in &aggregated.attrs[&weight()][0].aggregates {
            let triples: Vec<&AggregatedTriple> = match &aggregate.values {
                AggregatedValues::Triples(triples) => triples.iter().collect(),
                AggregatedValues::Grouped(groups) => groups
                    .values()
                    .flat_map(|values| match values {
                        AggregatedValues::Triples(triples) => triples.iter(),
                        AggregatedValues::Grouped(_) => panic!("one grouping term nests one level"),
                    })
                    .collect(),
            };
            pretty_assertions::assert_eq!(triples.len(), 2);
            assert!(triples.iter().all(|triple| triple.period == range));
        }
    }
}

/// A merged page complete up to 05:00 keeps the periods lying wholly before
/// it, at whatever depth a grouping nests them.
#[test]
fn only_the_periods_wholly_on_the_admitted_side_are_retained() {
    let bound = instant("2026-01-01T05:00:00Z");
    for depth in [0, 1] {
        let mut rows = hours(2, 7);
        for row in &mut rows {
            row.group_keys = vec![GroupKeyValue::Value("KGM".to_owned())];
        }
        let mut aggregated = entity(&rows, &[AggrMethod::TotalCount], depth);
        aggregated.retain_periods(|at| at <= bound);
        pretty_assertions::assert_eq!(
            aggregated.period_span(),
            Some(period("2026-01-01T02:00:00Z", "2026-01-01T05:00:00Z")),
            "depth {depth}"
        );
    }
}

/// Clause 4.11: a source's aggregate joins with only the periods lying wholly
/// in the requested window, a period ending on the window's closing instant
/// included, at whatever depth a grouping nests them.
#[test]
fn only_the_periods_lying_wholly_in_the_window_are_retained() {
    let window = TimeInterval::Between {
        from: instant("2026-01-01T03:00:00Z"),
        to: instant("2026-01-01T05:00:00Z"),
    };
    for depth in [0, 1] {
        let mut rows = hours(2, 7);
        for row in &mut rows {
            row.group_keys = vec![GroupKeyValue::Value("KGM".to_owned())];
        }
        let mut aggregated = entity(&rows, &[AggrMethod::TotalCount], depth);
        aggregated.retain_periods_within(window, None);
        pretty_assertions::assert_eq!(
            aggregated.period_span(),
            Some(period("2026-01-01T03:00:00Z", "2026-01-01T05:00:00Z")),
            "depth {depth}"
        );
    }
    let mut outside = entity(&hours(2, 7), &[AggrMethod::TotalCount], 0);
    outside.retain_periods_within(TimeInterval::After(instant("2026-01-02T00:00:00Z")), None);
    assert!(outside.attrs.is_empty(), "an attribute left without a period is removed");
    pretty_assertions::assert_eq!(outside.period_span(), None);
    let mut unbounded = entity(&hours(2, 7), &[AggrMethod::TotalCount], 0);
    unbounded.retain_periods_within(TimeInterval::Unbounded, None);
    pretty_assertions::assert_eq!(unbounded.period_span(), Some(period("2026-01-01T02:00:00Z", "2026-01-01T07:00:00Z")));
}

/// Clause 4.5.19.0 has an element for each period "in the time range of the
/// query". One laid from its start ends after a range that is no multiple of it,
/// and one laid from elsewhere may start before it. A period that only touches the
/// range holds none of it, and one longer than the query's is of a source that
/// answered another query.
#[test]
fn a_period_of_the_query_that_reaches_past_the_window_is_retained() {
    let window = |from: &str, to: &str| TimeInterval::Between {
        from: instant(from),
        to: instant(to),
    };
    let duration = |raw: &str| AggregationPeriod::of_parameter(raw).expect("a valid duration");
    let whole = Some(period("2026-01-01T02:00:00Z", "2026-01-01T04:00:00Z"));
    for (interval, asked, kept) in [
        (window("2026-01-01T02:00:00Z", "2026-01-01T03:30:00Z"), "PT1H", whole),
        (window("2026-01-01T02:30:00Z", "2026-01-01T04:00:00Z"), "PT1H", whole),
        (
            window("2026-01-01T03:00:00Z", "2026-01-01T04:00:00Z"),
            "PT1H",
            Some(period("2026-01-01T03:00:00Z", "2026-01-01T04:00:00Z")),
        ),
        (TimeInterval::Before(instant("2026-01-01T03:30:00Z")), "PT1H", whole),
        (
            window("2026-01-01T02:00:00Z", "2026-01-01T03:30:00Z"),
            "PT30M",
            Some(period("2026-01-01T02:00:00Z", "2026-01-01T03:00:00Z")),
        ),
        (
            window("2026-01-01T02:00:00Z", "2026-01-01T03:30:00Z"),
            "",
            Some(period("2026-01-01T02:00:00Z", "2026-01-01T03:00:00Z")),
        ),
        (window("2026-01-01T04:00:00Z", "2026-01-01T05:00:00Z"), "PT1H", None),
        (TimeInterval::Before(instant("2026-01-01T02:00:00Z")), "PT1H", None),
    ] {
        let mut aggregated = entity(&hours(2, 4), &[AggrMethod::TotalCount], 0);
        aggregated.retain_periods_within(interval, duration(asked));
        pretty_assertions::assert_eq!(aggregated.period_span(), kept, "{interval:?} {asked}");
    }
}

/// A source that answers a period between two others would have the instances they
/// share counted twice.
#[test]
fn a_period_between_two_of_the_entitys_own_is_dropped_where_it_reaches_past_the_window() {
    let window = TimeInterval::Between {
        from: instant("2026-01-01T03:00:00Z"),
        to: instant("2026-01-01T04:00:00Z"),
    };
    let hour = AggregationPeriod::of_parameter("PT1H").expect("a valid duration");
    let mut rows = hours(2, 4);
    rows.push(bucket("2026-01-01T03:30:00Z", "2026-01-01T04:30:00Z"));
    let mut aggregated = entity(&rows, &[AggrMethod::TotalCount], 0);
    aggregated.retain_periods_within(window, hour);
    pretty_assertions::assert_eq!(aggregated.period_span(), Some(period("2026-01-01T03:00:00Z", "2026-01-01T04:00:00Z")));
}

/// The triples of the method requested in position `method`, ungrouped.
fn triples(aggregated: &AggregatedTemporalEntity, method: usize) -> &[AggregatedTriple] {
    let AggregatedValues::Triples(triples) = &aggregated.attrs[&weight()][0].aggregates[method].values else {
        panic!("the values are not grouped");
    };
    triples
}

/// Clause 4.5.0 rules null out as a value, so a period a method obtains no
/// value for has no triple of that method, while the methods that obtain one
/// keep theirs.
#[test]
fn a_method_has_a_triple_only_for_the_periods_it_obtains_a_value_for() {
    let mut rows = hours(2, 4);
    rows[1].stddev = Some(JsonNumber::from(3));
    let aggregated = entity(&rows, &[AggrMethod::StdDev, AggrMethod::Avg, AggrMethod::TotalCount], 0);
    pretty_assertions::assert_eq!(
        triples(&aggregated, 0),
        [AggregatedTriple {
            value: AggregateValue::Number(JsonNumber::from(3)),
            period: period("2026-01-01T03:00:00Z", "2026-01-01T04:00:00Z"),
        }]
    );
    pretty_assertions::assert_eq!(triples(&aggregated, 1), []);
    pretty_assertions::assert_eq!(triples(&aggregated, 2).len(), 2);
}

/// A method obtaining no value in a group names the group all the same, so the
/// methods of one attribute hold the same keys.
#[test]
fn every_method_names_the_same_groups() {
    let mut rows = hours(2, 4);
    for (row, unit) in rows.iter_mut().zip(["KGM", "GRM"]) {
        row.group_keys = vec![GroupKeyValue::Value(unit.to_owned())];
    }
    rows[1].stddev = Some(JsonNumber::from(3));
    let aggregated = entity(&rows, &[AggrMethod::StdDev, AggrMethod::TotalCount], 1);
    let held = |method: usize| {
        let AggregatedValues::Grouped(groups) = &aggregated.attrs[&weight()][0].aggregates[method].values else {
            panic!("the values are grouped");
        };
        groups
            .iter()
            .map(|(key, values)| match values {
                AggregatedValues::Triples(triples) => (key.as_map_key(), triples.len()),
                AggregatedValues::Grouped(_) => panic!("one grouping term nests one level"),
            })
            .collect::<Vec<_>>()
    };
    pretty_assertions::assert_eq!(held(0), [("KGM", 0), ("GRM", 1)]);
    pretty_assertions::assert_eq!(held(1), [("KGM", 1), ("GRM", 1)]);
}

/// Clauses 4.5.19.1 and 6.3.10: an attribute no method obtains a value for was
/// aggregated over its periods all the same, so they report the page, close to
/// the response's whole range and are cut as any others.
#[test]
fn the_periods_no_method_obtains_a_value_for_are_reported_closed_and_cut() {
    let valueless = || entity(&hours(2, 7), &[AggrMethod::Avg], 0);
    assert!(valueless().holds_instances());
    pretty_assertions::assert_eq!(valueless().period_span(), Some(period("2026-01-01T02:00:00Z", "2026-01-01T07:00:00Z")));
    let mut closed = valueless();
    let range = period("2026-01-01T00:00:00Z", "2026-01-02T00:00:00Z");
    closed.close_periods_to(range);
    pretty_assertions::assert_eq!(closed.period_span(), Some(range));
    let mut cut = valueless();
    cut.retain_periods(|at| at <= instant("2026-01-01T05:00:00Z"));
    pretty_assertions::assert_eq!(cut.period_span(), Some(period("2026-01-01T02:00:00Z", "2026-01-01T05:00:00Z")));
}

/// Clause 4.11: an attribute no method obtains a value for is held to the
/// window by the periods it was aggregated over, and stays when its holder
/// names none, having been asked for the window itself.
#[test]
fn a_window_removes_a_valueless_attribute_only_when_its_periods_lie_outside() {
    let outside = TimeInterval::After(instant("2026-01-02T00:00:00Z"));
    let inside = TimeInterval::After(instant("2026-01-01T00:00:00Z"));
    for (interval, held) in [(outside, false), (inside, true)] {
        let mut valueless = entity(&hours(2, 7), &[AggrMethod::Avg], 0);
        valueless.retain_periods_within(interval, None);
        pretty_assertions::assert_eq!(valueless.holds_instances(), held, "{interval:?}");
    }
    let mut unnamed = entity(&hours(2, 7), &[AggrMethod::Avg], 0);
    for attribute in unnamed.attrs.values_mut().flatten() {
        attribute.periods.clear();
    }
    unnamed.retain_periods_within(outside, None);
    assert!(unnamed.holds_instances());
    pretty_assertions::assert_eq!(unnamed.period_span(), None);
}

/// Clause 4.16: two holders' aggregates of one id are of one Entity, whose
/// types are those both name, each once and the held ones first, whatever the
/// mode of the holder joining.
#[test]
fn a_merge_names_the_types_of_both_holders_once() {
    let typed = |names: &[&str]| {
        let mut aggregated = entity(&[], &[AggrMethod::TotalCount], 0);
        aggregated.type_ = EntityTypeValue::naming(names.iter().map(|name| name.parse().expect("a type")));
        aggregated
    };
    for mode in [MergeMode::Inclusive, MergeMode::Auxiliary] {
        for (held, received, merged) in [
            (vec!["Pond"], vec!["Pond"], vec!["Pond"]),
            (vec!["Pond"], vec!["Basin"], vec!["Pond", "Basin"]),
            (vec!["Pond", "Lake"], vec!["Pond", "Basin"], vec!["Pond", "Lake", "Basin"]),
        ] {
            let mut aggregated = typed(&held);
            aggregated.merge(typed(&received), mode);
            pretty_assertions::assert_eq!(aggregated.type_, typed(&merged).type_, "{held:?} with {received:?}, {mode:?}");
        }
    }
}
