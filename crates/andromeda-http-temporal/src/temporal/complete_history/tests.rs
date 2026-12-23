use crate::{
    temporal::{
        complete_history::HistoryCompleteness,
        history_bound::{HistoryBound, Stop, StopSide},
    },
    test_history::held_history,
};
use andromeda_federation::{outcome::ForwardedTemporalEntities, partial_page::PartialPage};
use andromeda_http_headers::{ngsild_content_range::NgsiLdContentRange, ngsild_warning::WarnCode};
use andromeda_ngsi_ld_lexicon::{
    aggr_method::AggrMethod,
    attribute_name::AttributeName,
    attribute_type::AttributeType,
    time::date_time::NgsiLdDateTime,
    time_prop::TimeProp,
    time_rel::TimeRel,
};
use andromeda_ngsi_ld_model::{
    entity_type::EntityTypeValue,
    registration::forwarding_mode::ForwardingMode,
    temporal::{
        StreamExtent,
        aggregated_entity::AggregatedTemporalEntity,
        aggregation_row::TemporalAggregationRow,
        period_bounds::PeriodBounds,
        temporal_history::TemporalHistory,
    },
};
use andromeda_ngsi_ld_query::temporal::{
    continuation::TemporalContinuation,
    contributed_entities::{ContributedEntities, ContributedRendering},
    instance_page::{InstancePage, PageDirection},
    window::{TemporalWindow, TimeInterval},
};
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use andromeda_temporal::service::TemporalRange;
use chrono::{DateTime, Duration, Utc};
use pretty_assertions::assert_eq;
use sonic_rs::{Value, json};
use std::{collections::HashSet, num::NonZeroU32, slice};

fn at(raw: &str) -> DateTime<Utc> {
    raw.parse::<NgsiLdDateTime>().expect("a valid instant").get()
}

fn after_2020() -> TimeInterval {
    TimeInterval::After(at("2020-01-01T00:00:00Z"))
}

fn params(last_n: Option<NonZeroU32>) -> TemporalQueryParameters {
    TemporalQueryParameters {
        timerel: Some(TimeRel::After),
        time_at: Some(at("2020-01-01T00:00:00Z")),
        last_n,
        ..TemporalQueryParameters::default()
    }
}

fn backward_50() -> PageDirection {
    PageDirection::Backward {
        requested: NonZeroU32::new(50).expect("a positive lastN"),
    }
}

/// A source answer holding one entity, cut at each range in `partial`.
async fn source(partial: &[NgsiLdContentRange]) -> ForwardedTemporalEntities {
    ForwardedTemporalEntities {
        registration_id: Some("urn:ngsi-ld:ContextSourceRegistration:1".parse().expect("a valid URI")),
        mode: ForwardingMode::Inclusive,
        entities: vec![held_history(json!({"id": "urn:ngsi-ld:Vehicle:remote", "type": "Vehicle"})).await],
        warnings: Vec::new(),
        linked_map: None,
        partial_pages: partial.iter().cloned().map(PartialPage::Ranged).collect(),
    }
}

fn range(start: &str, end: &str) -> NgsiLdContentRange {
    NgsiLdContentRange::new(at(start), at(end), None)
}

fn local_cut(least: &str, most: &str, direction: PageDirection) -> TemporalRange {
    TemporalRange {
        interval: after_2020(),
        observed: Some((at(least), at(most))),
        direction,
        next: None,
    }
}

fn speed(observed: &str) -> Value {
    json!({"type": "Property", "value": 1, "observedAt": observed})
}

/// The merged history of one entity whose `speed` instances were observed at
/// each instant in `instants`.
async fn merged(instants: &[&str]) -> Vec<TemporalHistory> {
    let instances: Vec<Value> = instants.iter().map(|instant| speed(instant)).collect();
    vec![
        held_history(json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "https://example.com/speed": instances
        }))
        .await,
    ]
}

fn stop_of(completeness: &HistoryCompleteness) -> Option<Stop> {
    match completeness {
        HistoryCompleteness::UpTo(HistoryBound { stop, .. }) => Some(*stop),
        HistoryCompleteness::Local(_) | HistoryCompleteness::Complete => None,
    }
}

/// Without a contributing source the local read's own range stands.
#[tokio::test]
async fn without_a_contributing_source_the_local_range_stands() {
    let local = local_cut("2020-01-01T00:00:00Z", "2020-01-02T00:00:00Z", PageDirection::Forward);
    let completeness = HistoryCompleteness::of(&params(None), Some(local), &[]).expect("a readable window");
    assert!(matches!(completeness, HistoryCompleteness::Local(Some(ref kept)) if kept.observed == local.observed));
}

/// Clause 6.3.10: when every contributor answered in full, so does the
/// response.
#[tokio::test]
async fn when_every_contributor_answered_in_full_the_history_is_complete() {
    let sources = [source(&[]).await];
    let completeness = HistoryCompleteness::of(&params(None), None, &sources).expect("a readable window");
    assert!(matches!(completeness, HistoryCompleteness::Complete));
    assert!(completeness.range(&[], TimeProp::Observed).is_none());
}

/// A source page cut short at no readable range names no stop: the history
/// is bounded only by what the other contributors say, and the source's 111
/// warning says its part may be incomplete.
#[tokio::test]
async fn a_source_page_cut_short_at_no_range_names_no_stop() {
    let mut unranged = source(&[]).await;
    unranged.partial_pages = vec![PartialPage::Unranged];
    let sources = [unranged];
    let completeness = HistoryCompleteness::of(&params(None), None, &sources).expect("a readable window");
    assert!(matches!(completeness, HistoryCompleteness::Complete));
}

/// Forwards, the history is complete up to the earliest stop: the local
/// cut's most recent instant and every source's range-end alike.
#[tokio::test]
async fn forwards_the_bound_is_the_earliest_stop_of_every_contributor() {
    let sources = [
        source(&[range("2020-01-01T00:00:00Z", "2020-01-05T00:00:00Z")]).await,
        source(&[range("2020-01-01T00:00:00Z", "2020-01-03T00:00:00Z")]).await,
    ];
    let local = local_cut("2020-01-01T00:00:00Z", "2020-01-04T00:00:00Z", PageDirection::Forward);
    let completeness = HistoryCompleteness::of(&params(None), Some(local), &sources).expect("a readable window");
    assert_eq!(
        stop_of(&completeness),
        Some(Stop {
            at: at("2020-01-03T00:00:00Z"),
            side: StopSide::Exclusive,
        })
    );
}

/// Backwards (with `lastN`), the history is complete down to the latest
/// stop, and the range reports the requested `lastN`.
#[tokio::test]
async fn backwards_the_bound_is_the_latest_stop_of_every_contributor() {
    let sources = [source(&[range("2021-01-01T00:00:00Z", "2020-06-01T00:00:00Z")]).await];
    let local = local_cut("2020-03-01T00:00:00Z", "2020-12-01T00:00:00Z", backward_50());
    let completeness = HistoryCompleteness::of(&params(NonZeroU32::new(50)), Some(local), &sources).expect("a readable window");
    assert!(matches!(
        completeness,
        HistoryCompleteness::UpTo(HistoryBound { direction: PageDirection::Backward { requested }, stop, .. })
            if stop.at == at("2020-06-01T00:00:00Z") && requested.get() == 50
    ));
}

/// A source's range-end does not say every instance at it was served, so
/// the instances at 01:10 are left to the continuation, which opens past the
/// last instant kept.
#[tokio::test]
async fn a_source_stop_before_the_local_one_is_an_exclusive_bound() {
    let sources = [source(&[range("2020-01-01T00:00:00Z", "2020-01-01T01:10:00Z")]).await];
    let local = local_cut("2020-01-01T01:00:00Z", "2020-01-01T01:19:00Z", PageDirection::Forward);
    let mut completeness = HistoryCompleteness::of(&params(None), Some(local), &sources).expect("a readable window");
    let mut page = merged(&["2020-01-01T01:05:00Z", "2020-01-01T01:10:00Z", "2020-01-01T01:10:00Z", "2020-01-01T01:15:00Z"]).await;
    let warnings = completeness.trim(&mut page, TimeProp::Observed);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(page[0].instance_count(), 1, "{:?}", page[0]);
    let reported = completeness.range(&page, TimeProp::Observed).expect("a partial response");
    assert_eq!(reported.observed, Some((at("2020-01-01T01:05:00Z"), at("2020-01-01T01:05:00Z"))));
    assert_eq!(
        reported.next,
        Some(TemporalContinuation {
            interval: TimeInterval::After(at("2020-01-01T01:05:00.000001Z")),
            last_n: None,
        })
    );
}

/// The local page carries its edge instant whole, so both holders'
/// instances at 01:10 stay.
#[tokio::test]
async fn a_local_stop_before_a_source_one_is_an_inclusive_bound() {
    let sources = [source(&[range("2020-01-01T00:00:00Z", "2020-01-01T01:19:00Z")]).await];
    let local = local_cut("2020-01-01T01:00:00Z", "2020-01-01T01:10:00Z", PageDirection::Forward);
    let mut completeness = HistoryCompleteness::of(&params(None), Some(local), &sources).expect("a readable window");
    let mut page = merged(&["2020-01-01T01:05:00Z", "2020-01-01T01:10:00Z", "2020-01-01T01:10:00Z", "2020-01-01T01:15:00Z"]).await;
    let warnings = completeness.trim(&mut page, TimeProp::Observed);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(page[0].instance_count(), 3, "{:?}", page[0]);
    let reported = completeness.range(&page, TimeProp::Observed).expect("a partial response");
    assert_eq!(
        reported.next.map(|next| next.interval),
        Some(TimeInterval::After(at("2020-01-01T01:10:00.000001Z")))
    );
}

/// Of two stops at one instant the exclusive one admits less, and wins.
#[tokio::test]
async fn a_local_and_a_source_stop_at_one_instant_are_an_exclusive_bound() {
    let sources = [source(&[range("2020-01-01T00:00:00Z", "2020-01-01T01:10:00Z")]).await];
    let local = local_cut("2020-01-01T01:00:00Z", "2020-01-01T01:10:00Z", PageDirection::Forward);
    let completeness = HistoryCompleteness::of(&params(None), Some(local), &sources).expect("a readable window");
    assert_eq!(
        stop_of(&completeness),
        Some(Stop {
            at: at("2020-01-01T01:10:00Z"),
            side: StopSide::Exclusive,
        })
    );
}

/// Every instance of the page lies at the source's stop, so leaving them out
/// would leave the page nothing to advance by: they stay, and the source is
/// reported for what it may hold there beyond its page (clause 6.3.17).
#[tokio::test]
async fn an_exclusive_bound_that_would_leave_nothing_is_taken_inclusively_with_a_warning() {
    let sources = [source(&[range("2020-01-01T00:00:00Z", "2020-01-01T01:10:00Z")]).await];
    let mut completeness = HistoryCompleteness::of(&params(None), None, &sources).expect("a readable window");
    let mut page = merged(&["2020-01-01T01:10:00Z", "2020-01-01T01:10:00Z"]).await;
    let warnings = completeness.trim(&mut page, TimeProp::Observed);
    assert_eq!(page[0].instance_count(), 2, "{:?}", page[0]);
    assert!(
        matches!(warnings.as_slice(), [warning] if warning.code() == WarnCode::RevalidationFailed && warning.text().as_str().contains("urn:ngsi-ld:ContextSourceRegistration:1")),
        "{warnings:?}"
    );
    let reported = completeness.range(&page, TimeProp::Observed).expect("a partial response");
    assert_eq!(
        reported.next.map(|next| next.interval),
        Some(TimeInterval::After(at("2020-01-01T01:10:00.000001Z")))
    );
}

/// A source of a split query answers the attributes the list leaves out here
/// too, so its page may hold nothing the response shows. The page serves the
/// history before the stop all the same, and the client reads on from the stop
/// itself, whose instances the source may not have served whole.
#[tokio::test]
async fn a_page_holding_nothing_before_a_source_stop_ends_just_short_of_it() {
    for (last_n, cut, end, next) in [
        (
            None,
            range("2020-01-01T00:00:00Z", "2020-01-01T01:10:00Z"),
            "2020-01-01T01:09:59.999999Z",
            TimeInterval::After(at("2020-01-01T01:10:00Z")),
        ),
        (
            NonZeroU32::new(50),
            range("2020-01-01T02:00:00Z", "2020-01-01T01:10:00Z"),
            "2020-01-01T01:10:00.000001Z",
            TimeInterval::Between {
                from: at("2020-01-01T00:00:00Z"),
                to: at("2020-01-01T01:10:00.000001Z"),
            },
        ),
    ] {
        let sources = [source(&[cut]).await];
        let mut completeness = HistoryCompleteness::of(&params(last_n), None, &sources).expect("a readable window");
        let mut page = merged(&[if last_n.is_some() { "2020-01-01T01:05:00Z" } else { "2020-01-01T01:15:00Z" }]).await;
        let warnings = completeness.trim(&mut page, TimeProp::Observed);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(page[0].instance_count(), 0, "{:?}", page[0]);
        let reported = completeness.range(&page, TimeProp::Observed).expect("a partial response");
        assert_eq!(reported.observed, Some((at(end), at(end))));
        assert_eq!(reported.next, Some(TemporalContinuation { interval: next, last_n }));
    }
}

/// The window opens at the source's stop, so a page ending short of it would
/// ask for the same page again: the stop is taken inclusively and the source
/// reported.
#[tokio::test]
async fn a_page_holding_nothing_at_the_opening_of_its_window_passes_the_stop_with_a_warning() {
    let sources = [source(&[range("2020-01-01T00:00:00Z", "2020-01-01T00:00:00Z")]).await];
    let mut completeness = HistoryCompleteness::of(&params(None), None, &sources).expect("a readable window");
    let mut page = merged(&["2020-01-01T01:15:00Z"]).await;
    assert_eq!(completeness.trim(&mut page, TimeProp::Observed).len(), 1);
    let reported = completeness.range(&page, TimeProp::Observed).expect("a partial response");
    assert_eq!(
        reported.next.map(|next| next.interval),
        Some(TimeInterval::After(at("2020-01-01T00:00:00.000001Z")))
    );
}

/// Backwards the source's stop at 01:10 is the latest, and exclusive: only
/// 01:15 stays, and the continuation closes before it asking for the 49
/// instances of `lastN` the one stream is still owed.
#[tokio::test]
async fn backwards_a_source_stop_after_the_local_one_is_an_exclusive_bound() {
    let sources = [source(&[range("2020-01-01T02:00:00Z", "2020-01-01T01:10:00Z")]).await];
    let local = local_cut("2020-01-01T01:01:00Z", "2020-01-01T01:20:00Z", backward_50());
    let mut completeness = HistoryCompleteness::of(&params(NonZeroU32::new(50)), Some(local), &sources).expect("a readable window");
    let mut page = merged(&["2020-01-01T01:05:00Z", "2020-01-01T01:10:00Z", "2020-01-01T01:15:00Z"]).await;
    let warnings = completeness.trim(&mut page, TimeProp::Observed);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(page[0].instance_count(), 1, "{:?}", page[0]);
    let reported = completeness.range(&page, TimeProp::Observed).expect("a partial response");
    assert_eq!(reported.observed, Some((at("2020-01-01T01:15:00Z"), at("2020-01-01T01:15:00Z"))));
    assert_eq!(
        reported.next,
        Some(TemporalContinuation {
            interval: TimeInterval::Between {
                from: at("2020-01-01T00:00:00Z"),
                to: at("2020-01-01T01:15:00Z"),
            },
            last_n: NonZeroU32::new(49),
        })
    );
}

/// The `speed` stream of dataset `old` lies wholly past the bound, so it was
/// served nothing and the continuation asks for the whole `lastN` again.
#[tokio::test]
async fn a_dataset_stream_the_bound_leaves_empty_counts_as_served_nothing() {
    let sources = [source(&[range("2020-01-01T02:00:00Z", "2020-01-01T01:10:00Z")]).await];
    let mut completeness = HistoryCompleteness::of(&params(NonZeroU32::new(50)), None, &sources).expect("a readable window");
    let mut page = vec![
        held_history(json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "https://example.com/speed": [
                speed("2020-01-01T01:15:00Z"),
                speed("2020-01-01T01:16:00Z"),
                {"type": "Property", "value": 2, "observedAt": "2020-01-01T01:05:00Z", "datasetId": "urn:ngsi-ld:Dataset:old"}
            ]
        }))
        .await,
    ];
    completeness.trim(&mut page, TimeProp::Observed);
    let reported = completeness.range(&page, TimeProp::Observed).expect("a partial response");
    assert_eq!(reported.next.and_then(|next| next.last_n), NonZeroU32::new(50));
}

/// The instances past the bound are left out, and the range the response
/// reports is the one the trimmed page carries.
#[tokio::test]
async fn instances_past_the_bound_are_left_out_and_the_range_is_the_page_s() {
    let sources = [source(&[range("2020-01-01T00:00:00Z", "2020-01-02T00:00:00Z")]).await];
    let mut completeness = HistoryCompleteness::of(&params(None), None, &sources).expect("a readable window");
    let mut page = merged(&["2020-01-01T12:00:00Z", "2020-01-02T00:00:00Z", "2020-01-03T00:00:00Z"]).await;
    completeness.trim(&mut page, TimeProp::Observed);
    assert_eq!(page[0].instance_count(), 1, "{:?}", page[0]);
    let reported = completeness.range(&page, TimeProp::Observed).expect("a partial response");
    assert_eq!(reported.observed, Some((at("2020-01-01T12:00:00Z"), at("2020-01-01T12:00:00Z"))));
    assert_eq!(reported.interval, after_2020());
    assert_eq!(reported.direction, PageDirection::Forward);
}

/// [`merged`], the entity also set in a Scope at 00:30 and in another at 01:30,
/// on either side of every speed the tests observe.
async fn merged_in_two_scopes(instants: &[&str]) -> Vec<TemporalHistory> {
    let instances: Vec<Value> = instants.iter().map(|instant| speed(instant)).collect();
    let scope = |value: &str, observed: &str| json!({"type": "Property", "value": value, "observedAt": observed});
    vec![
        held_history(json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "https://example.com/speed": instances,
            "scope": [scope("/a", "2020-01-01T00:30:00Z"), scope("/b", "2020-01-01T01:30:00Z")]
        }))
        .await,
    ]
}

/// Clause 4.18: a Scope holds over a span and has no instant a page could end
/// at, so the page keeps both Scopes and ends, resumes and warns as it does
/// without them, forwards and with `lastN`, whether it holds a speed, has to
/// take the stop inclusively to hold one, or holds none.
#[tokio::test]
async fn a_scope_on_either_side_of_the_stop_moves_neither_the_page_nor_its_range() {
    let forwards = || range("2020-01-01T00:00:00Z", "2020-01-01T01:10:00Z");
    let backwards = || range("2020-01-01T02:00:00Z", "2020-01-01T01:10:00Z");
    let speeds = [
        ["2020-01-01T01:05:00Z", "2020-01-01T01:15:00Z"].as_slice(),
        &["2020-01-01T01:10:00Z"],
        &["2020-01-01T01:05:00Z"],
        &["2020-01-01T01:15:00Z"],
        &[],
    ];
    for (last_n, cut) in [(None, forwards()), (NonZeroU32::new(50), backwards())] {
        for instants in speeds {
            let sources = [source(slice::from_ref(&cut)).await];
            let mut unscoped = HistoryCompleteness::of(&params(last_n), None, &sources).expect("a readable window");
            let mut scoped = HistoryCompleteness::of(&params(last_n), None, &sources).expect("a readable window");
            let mut without = merged(instants).await;
            let mut with = merged_in_two_scopes(instants).await;
            let warned = unscoped.trim(&mut without, TimeProp::Observed);
            assert_eq!(scoped.trim(&mut with, TimeProp::Observed), warned, "{instants:?} under {last_n:?}");
            assert_eq!(with[0].instance_count(), without[0].instance_count() + 2, "{instants:?} under {last_n:?}");
            let expected = unscoped.range(&without, TimeProp::Observed).expect("a partial response");
            let reported = scoped.range(&with, TimeProp::Observed).expect("a partial response");
            assert_eq!(
                (reported.observed, reported.next),
                (expected.observed, expected.next),
                "{instants:?} under {last_n:?}"
            );
        }
    }
}

/// An entity gathered whole holding nothing but a Scope fills no page, as one
/// held here does: the answer is complete and reports no range.
#[tokio::test]
async fn an_entity_holding_a_scope_alone_is_complete() {
    let sources = [source(&[]).await];
    let mut page = merged_in_two_scopes(&[]).await;
    let completeness = HistoryCompleteness::of(&params(None), None, &sources).expect("a readable window");
    let mut completeness = completeness.hold_gathered(&page, &gathered_vehicle(), InstancePage::Forward { size: 1 }, window_after_2020());
    let warnings = completeness.trim(&mut page, TimeProp::Observed);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(page[0].instance_count(), 2);
    assert!(completeness.range(&page, TimeProp::Observed).is_none());
}

/// One hourly period of an aggregate from `hour` 2020-01-01, counting one
/// instance.
fn hourly(hour: i64) -> TemporalAggregationRow {
    let start = at("2020-01-01T00:00:00Z") + Duration::hours(hour);
    TemporalAggregationRow {
        attribute_name: "https://example.com/speed".parse().expect("valid attribute name"),
        attribute_type: AttributeType::Property,
        dataset_id: None,
        period: PeriodBounds {
            start,
            end: start + Duration::hours(1),
        },
        avg: None,
        min: None,
        max: None,
        sum: None,
        sumsq: None,
        stddev: None,
        total_count: Some(1),
        distinct_count: None,
        group_keys: Vec::new(),
        stream_extent: StreamExtent::Whole,
    }
}

/// Six hourly periods of one local entity from midnight.
fn aggregated_page() -> Vec<TemporalHistory> {
    let rows: Vec<TemporalAggregationRow> = (0..6).map(hourly).collect();
    let aggregated = AggregatedTemporalEntity::from_rows(
        "urn:ngsi-ld:Vehicle:local".parse().expect("an identifier"),
        EntityTypeValue::Single("Vehicle".parse().expect("a type")),
        &rows,
        &[AggrMethod::TotalCount],
        0,
        AttributeName::clone,
    );
    vec![TemporalHistory::Aggregates(aggregated)]
}

/// Clause 6.3.10 over an aggregated merge: a source that stopped at 03:00
/// leaves out the periods ending after it, the period ending on it whole, and
/// the range ends at the end of the last period kept, where the continuation
/// opens.
#[tokio::test]
async fn an_aggregated_merge_keeps_the_whole_periods_up_to_the_bound() {
    let sources = [source(&[range("2020-01-01T00:00:00Z", "2020-01-01T03:00:00Z")]).await];
    let mut completeness = HistoryCompleteness::of(&params(None), None, &sources).expect("a readable window");
    let mut page = aggregated_page();
    completeness.trim(&mut page, TimeProp::Observed);
    let reported = completeness.range(&page, TimeProp::Observed).expect("a partial response");
    assert_eq!(reported.observed, Some((at("2020-01-01T00:00:00Z"), at("2020-01-01T03:00:00Z"))));
    assert_eq!(reported.next.map(|next| next.interval), Some(TimeInterval::After(at("2020-01-01T03:00:00Z"))));
}

/// Clause 6.3.10: a source stopping at 03:00 whose methods obtained no value
/// names no period of its page, which is still complete up to the stop, so the
/// range ends there and the continuation opens there.
#[tokio::test]
async fn an_aggregated_merge_naming_no_period_ends_on_the_stop() {
    let sources = [source(&[range("2020-01-01T00:00:00Z", "2020-01-01T03:00:00Z")]).await];
    let mut completeness = HistoryCompleteness::of(&params(None), None, &sources).expect("a readable window");
    let mut page = aggregated_page();
    for history in &mut page {
        let TemporalHistory::Aggregates(entity) = history else {
            panic!("a history of aggregates");
        };
        for attribute in entity.attrs.values_mut().flatten() {
            attribute.periods.clear();
            attribute.aggregates.clear();
        }
    }
    completeness.trim(&mut page, TimeProp::Observed);
    let reported = completeness.range(&page, TimeProp::Observed).expect("a partial response");
    let stop = at("2020-01-01T03:00:00Z");
    assert_eq!(reported.observed, Some((stop, stop)));
    assert_eq!(reported.next.map(|next| next.interval), Some(TimeInterval::After(stop)));
}

/// Backwards the periods from 03:00 on stay, the one starting on the bound
/// whole; what they aggregate per stream is not known after the merge, so the
/// rest of the `lastN` cannot be stated and no continuation is offered.
#[tokio::test]
async fn a_backward_aggregated_merge_keeps_an_inclusive_bound_and_offers_no_continuation() {
    let sources = [source(&[range("2020-01-01T06:00:00Z", "2020-01-01T03:00:00Z")]).await];
    let mut completeness = HistoryCompleteness::of(&params(NonZeroU32::new(50)), None, &sources).expect("a readable window");
    let mut page = aggregated_page();
    completeness.trim(&mut page, TimeProp::Observed);
    let reported = completeness.range(&page, TimeProp::Observed).expect("a partial response");
    assert_eq!(reported.observed, Some((at("2020-01-01T03:00:00Z"), at("2020-01-01T06:00:00Z"))));
    assert_eq!(reported.next, None);
}

/// The entities `Vehicle 1` is gathered whole as, its local part read over
/// the whole window.
fn gathered_vehicle() -> ContributedEntities {
    ContributedEntities::new(["urn:ngsi-ld:Vehicle:1".parse().expect("a valid URI")], ContributedRendering::WholeWindow)
}

fn window_after_2020() -> TemporalWindow {
    TemporalWindow::builder().timeproperty(TimeProp::Observed).interval(after_2020()).build()
}

/// Clause 6.3.10: an entity gathered whole holding three instances of one
/// stream is cut as the local read cuts a page of two, at its second instant,
/// and the merge is held to that inclusive stop.
#[tokio::test]
async fn an_entity_gathered_whole_bounds_the_merge_at_its_page_edge() {
    let sources = [source(&[]).await];
    let completeness = HistoryCompleteness::of(&params(None), None, &sources).expect("a readable window");
    let mut entities = merged(&["2020-01-01T01:00:00Z", "2020-01-01T02:00:00Z", "2020-01-01T03:00:00Z"]).await;
    let mut completeness = completeness.hold_gathered(&entities, &gathered_vehicle(), InstancePage::Forward { size: 2 }, window_after_2020());
    assert_eq!(
        stop_of(&completeness),
        Some(Stop {
            at: at("2020-01-01T02:00:00Z"),
            side: StopSide::Inclusive
        })
    );
    completeness.trim(&mut entities, TimeProp::Observed);
    let reported = completeness.range(&entities, TimeProp::Observed).expect("a partial response");
    assert_eq!(reported.observed, Some((at("2020-01-01T01:00:00Z"), at("2020-01-01T02:00:00Z"))));
}

/// A merge holding an entity gathered whole is bounded by the local read's
/// stop even when no source answered the window, only a Scope probe, so the
/// gathered entity is cut where the local page was.
#[tokio::test]
async fn a_gathered_entity_only_a_probe_answered_for_is_held_to_the_local_stop() {
    let local = local_cut("2020-01-01T01:00:00Z", "2020-01-01T02:00:00Z", PageDirection::Forward);
    let completeness = HistoryCompleteness::of(&params(None), Some(local), &[]).expect("a readable window");
    let mut entities = merged(&["2020-01-01T01:00:00Z", "2020-01-01T02:00:00Z", "2020-01-01T03:00:00Z"]).await;
    let mut completeness = completeness.hold_gathered(&entities, &gathered_vehicle(), InstancePage::Forward { size: 100 }, window_after_2020());
    completeness.trim(&mut entities, TimeProp::Observed);
    let reported = completeness.range(&entities, TimeProp::Observed).expect("a partial response");
    assert_eq!(reported.observed, Some((at("2020-01-01T01:00:00Z"), at("2020-01-01T02:00:00Z"))));
}

/// A merge no entity of which was gathered whole keeps its completeness.
#[tokio::test]
async fn a_merge_gathering_nothing_whole_keeps_its_completeness() {
    let local = local_cut("2020-01-01T01:00:00Z", "2020-01-01T02:00:00Z", PageDirection::Forward);
    let completeness = HistoryCompleteness::of(&params(None), Some(local), &[]).expect("a readable window");
    let entities = merged(&["2020-01-01T01:00:00Z", "2020-01-01T03:00:00Z"]).await;
    let completeness = completeness.hold_gathered(
        &entities,
        &ContributedEntities::default(),
        InstancePage::Forward { size: 1 },
        window_after_2020(),
    );
    assert!(matches!(completeness, HistoryCompleteness::Local(Some(_))));
}

/// A source that stops short under `lastN` need not name an attribute whose
/// instances all lie past its page. The next page asks for as many instances as
/// the sparsest attribute is owed, all of one the page gives nothing of, and there
/// is no next page when nothing asked for is left.
#[tokio::test]
async fn a_page_under_last_n_owes_every_instance_of_an_attribute_it_does_not_name() {
    let last_n = NonZeroU32::new(50);
    let stop = [source(&[range("2020-01-01T02:00:00Z", "2020-01-01T01:00:00Z")]).await];
    let (speed, fuel): (AttributeName, AttributeName) = (
        "https://example.com/speed".parse().expect("a valid name"),
        "https://example.com/fuel".parse().expect("a valid name"),
    );
    let instants = ["2020-01-01T01:05:00Z", "2020-01-01T01:15:00Z"];
    for (page, past, owed) in [
        (merged(&instants).await, Some(vec![&speed]), Some(48)),
        (merged(&instants).await, Some(Vec::new()), Some(48)),
        (merged(&instants).await, Some(vec![&speed, &fuel]), Some(50)),
        (merged(&instants).await, None, Some(50)),
        (
            vec![held_history(json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle"})).await],
            Some(vec![&fuel]),
            Some(50),
        ),
        (
            vec![held_history(json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle"})).await],
            Some(Vec::new()),
            None,
        ),
    ] {
        let mut completeness = HistoryCompleteness::of(&params(last_n), None, &stop).expect("a readable window");
        let mut page = page;
        completeness.trim(&mut page, TimeProp::Observed);
        assert!(completeness.rest_of_last_n(&page, TimeProp::Observed).is_some());
        let past: Option<HashSet<AttributeName>> = past.map(|names| names.into_iter().cloned().collect());
        completeness.count_in(past.as_ref(), &page);
        let next = completeness.range(&page, TimeProp::Observed).and_then(|range| range.next);
        assert_eq!(next.and_then(|next| next.last_n).map(NonZeroU32::get), owed, "{past:?}");
    }
}

/// Clause 6.3.10: a source that answers a part of the window and holds nothing in it
/// has said so of that part alone. The page ends there, and the client reads on.
#[tokio::test]
async fn a_source_that_stops_short_without_an_entity_ends_the_page() {
    let mut empty = source(&[range("2020-01-01T00:00:00Z", "2020-01-01T02:00:00Z")]).await;
    empty.entities.clear();
    let mut completeness = HistoryCompleteness::of(&params(None), None, slice::from_ref(&empty)).expect("a readable window");
    completeness.trim(&mut [], TimeProp::Observed);
    let reported = completeness.range(&[], TimeProp::Observed).expect("a partial page");
    assert_eq!(reported.next.map(|next| next.interval), Some(TimeInterval::After(at("2020-01-01T02:00:00Z"))));
    empty.partial_pages = vec![PartialPage::Unranged];
    let completeness = HistoryCompleteness::of(&params(None), None, &[empty]).expect("a readable window");
    assert!(matches!(completeness, HistoryCompleteness::Local(None)));
}

/// A source that stops where the window opens ends no period, and the next page
/// would open there again. The aggregates of the others stand, and it is named.
#[tokio::test]
async fn a_stop_where_the_window_opens_leaves_the_aggregates_whole() {
    let stop = [source(&[range("2020-01-01T00:00:00Z", "2020-01-01T00:00:00Z")]).await];
    let mut completeness = HistoryCompleteness::of(&params(None), None, &stop).expect("a readable window");
    let mut page = aggregated_page();
    let warnings = completeness.trim(&mut page, TimeProp::Observed);
    assert_eq!(warnings.len(), 1);
    assert!(completeness.range(&page, TimeProp::Observed).is_none());
    assert!(page[0].instant_span(TimeProp::Observed).is_some());
}
