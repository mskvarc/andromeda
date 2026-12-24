use crate::{
    read::owed_streams::{owed_apart, owed_past_instances, owed_past_periods, owed_rows},
    stub_broker::uri,
};
use andromeda_ngsi_ld_lexicon::{
    attribute_type::AttributeType,
    instance_identity::InstanceIdentity,
    temporal_format::TemporalFormat,
    time::date_time::NgsiLdDateTime,
    time_prop::TimeProp,
};
use andromeda_ngsi_ld_model::temporal::{
    StreamExtent,
    TemporalHistoryRow,
    TemporalValue,
    aggregation_row::TemporalAggregationRow,
    evolution_instance::EvolutionInstance,
    period_bounds::PeriodBounds,
};
use andromeda_ngsi_ld_number::JsonNumber;
use andromeda_ngsi_ld_query::{
    dataset_selector::DatasetSelector,
    entity_selection::EntitySelection,
    temporal::{
        compiled::CompiledTemporalQuery,
        instance_page::{InstancePage, PageDirection},
        instance_selection::InstanceSelection,
        owed_instances::OwedInstances,
        representation::Representation,
        window::{TemporalWindow, TimeInterval},
    },
};
use andromeda_ngsi_ld_render::temporal::page_cut::PageCut;
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use chrono::{DateTime, Duration, Utc};
use pretty_assertions::assert_eq;
use std::num::NonZeroU32;

fn minute(offset: i64) -> DateTime<Utc> {
    "2020-01-01T01:00:00Z".parse::<NgsiLdDateTime>().expect("a valid instant").get() + Duration::minutes(offset)
}

/// The instances of `attribute` in the dataset `dataset` observed at each of `minutes`,
/// oldest first, of a stream read to `extent`.
fn stream(attribute: &str, dataset: Option<&str>, minutes: impl IntoIterator<Item = i64>, extent: StreamExtent) -> Vec<TemporalHistoryRow> {
    minutes
        .into_iter()
        .map(|offset| TemporalHistoryRow {
            attribute_name: attribute.parse().expect("a valid attribute name"),
            attribute_type: AttributeType::Property,
            dataset_id: dataset.map(uri),
            value: TemporalValue::Number {
                number: JsonNumber::from(offset),
                datatype: None,
            },
            observed_at: Some(minute(offset)),
            recorded_at: minute(offset),
            created_at: Some(minute(offset)),
            modified_at: Some(minute(offset)),
            instance: EvolutionInstance::Attribute(InstanceIdentity::Verbatim(uri(&format!("urn:ngsi-ld:Instance:{attribute}:{offset}")))),
            metadata: None,
            stream_extent: extent,
        })
        .collect()
}

const SPEED: &str = "https://example.com/speed";
const FUEL: &str = "https://example.com/fuel";
const SCOPE: &str = "https://uri.etsi.org/ngsi-ld/scope";
const DATASET: &str = "urn:ngsi-ld:Dataset:a";

/// A `lastN` of 50 read 19 instances a page.
const PAGE: InstancePage = InstancePage::Backward {
    size: 19,
    requested: NonZeroU32::new(50).unwrap(),
};

fn owing(written: &str) -> OwedInstances {
    written.parse().expect("a list of owed instances")
}

fn compiled(owed: Option<&str>) -> CompiledTemporalQuery {
    CompiledTemporalQuery::builder()
        .entities(EntitySelection::builder().build())
        .window(
            TemporalWindow::builder()
                .interval(TimeInterval::Unbounded)
                .timeproperty(TimeProp::Observed)
                .build(),
        )
        .instances(InstanceSelection::builder().page(PAGE).owed(owed.map(owing)).build())
        .representation(
            Representation::builder()
                .format(TemporalFormat::Normalized)
                .sys_attrs(SysAttrsInclusion::Strip)
                .build(),
        )
        .build()
}

fn cut_at(offset: i64) -> PageCut {
    PageCut {
        direction: PageDirection::Backward {
            requested: NonZeroU32::new(50).expect("a positive lastN"),
        },
        boundary: minute(offset),
    }
}

/// How many rows of each attribute stream `rows` hold, and whether it runs on.
fn held(rows: &[TemporalHistoryRow]) -> Vec<(&str, Option<&str>, usize, StreamExtent)> {
    let mut held: Vec<(&str, Option<&str>, usize, StreamExtent)> = Vec::new();
    for row in rows {
        let (name, dataset) = (row.attribute_name.as_str(), row.dataset_id.as_ref().map(AsRef::as_ref));
        match held
            .iter_mut()
            .find(|(held_name, held_dataset, ..)| (*held_name, *held_dataset) == (name, dataset))
        {
            Some((_, _, count, _)) => *count += 1,
            None => held.push((name, dataset, 1, row.stream_extent)),
        }
    }
    held
}

/// A stream with as many instances as it is owed is whole however long its history,
/// one owed more than the page runs on, and one nothing is owed of leaves the page.
#[test]
fn a_followed_page_keeps_of_each_stream_what_it_is_owed() {
    let mut rows = stream(FUEL, None, 0..19, StreamExtent::Cut);
    rows.extend(stream(SCOPE, None, 5..7, StreamExtent::Whole));
    rows.extend(stream(SPEED, None, 100..119, StreamExtent::Cut));
    rows.extend(stream(SPEED, Some(DATASET), 100..119, StreamExtent::Cut));
    let kept = owed_rows(rows, &owing(&format!("12 {SPEED} @none|50 {FUEL}")));
    assert_eq!(
        held(&kept),
        [
            (FUEL, None, 19, StreamExtent::Cut),
            (SCOPE, None, 2, StreamExtent::Whole),
            (SPEED, None, 12, StreamExtent::Whole),
        ]
    );
    let speed: Vec<_> = kept
        .iter()
        .filter(|row| row.attribute_name.as_str() == SPEED)
        .map(|row| row.observed_at)
        .collect();
    assert_eq!((speed[0], speed[11]), (Some(minute(107)), Some(minute(118))));
}

/// Clause 6.3.10 has the page end at the latest edge of its streams. Each stream that
/// goes on before it is owed the rest of its own, whatever the others received.
#[test]
fn the_next_page_owes_each_stream_what_this_one_left_of_it() {
    let mut rows = stream(SPEED, None, 81..100, StreamExtent::Cut);
    rows.extend(stream(SPEED, Some(DATASET), 90..95, StreamExtent::Whole));
    rows.extend(stream(FUEL, None, 70..89, StreamExtent::Cut));
    rows.extend(stream(SCOPE, None, 5..7, StreamExtent::Whole));
    let owed = |request: Option<&str>| owed_past_instances(&rows, cut_at(81), &compiled(request)).map(|owed| owed.to_string());
    assert_eq!(owed(None), Some(format!("31 {SPEED} @none|42 {FUEL} @none")));
    let request = format!("19 {SPEED}|10 {FUEL}");
    assert_eq!(owed(Some(&request)), Some(format!("2 {FUEL} @none")));
    assert_eq!(owed(Some(&format!("19 {SPEED}|8 {FUEL}"))), None);
}

/// A period of `attribute` of an hour that aggregates `count` instances.
fn period(attribute: &str, hour: i64, count: Option<i64>, extent: StreamExtent) -> TemporalAggregationRow {
    TemporalAggregationRow {
        attribute_name: attribute.parse().expect("a valid attribute name"),
        attribute_type: AttributeType::Property,
        dataset_id: None,
        period: PeriodBounds {
            start: minute(hour * 60),
            end: minute(hour * 60 + 60),
        },
        avg: None,
        min: None,
        max: None,
        sum: None,
        sumsq: None,
        stddev: None,
        total_count: count,
        distinct_count: None,
        group_keys: Vec::new(),
        stream_extent: extent,
    }
}

#[test]
fn a_page_of_periods_owes_the_instances_they_do_not_aggregate() {
    let rows = |count| {
        vec![
            period(FUEL, 1, Some(4), StreamExtent::Whole),
            period(FUEL, 3, Some(1), StreamExtent::Whole),
            period(SPEED, 2, count, StreamExtent::Cut),
            period(SPEED, 3, Some(20), StreamExtent::Cut),
        ]
    };
    let owed = |count| owed_past_periods(&rows(count), cut_at(120), &compiled(None)).map(|owed| owed.to_string());
    assert_eq!(owed(Some(20)), Some(format!("49 {FUEL} @none|10 {SPEED} @none")));
    assert_eq!(owed(None), None);
}

/// An aggregate over too many instances can't be shortened, so each count is read on
/// its own.
#[test]
fn the_streams_owed_alike_are_read_together() {
    let selection = InstanceSelection::builder()
        .page(PAGE)
        .owed(Some(owing(&format!(
            "5 {SPEED}|15 {FUEL} @none|5 https://example.com/load|15 {FUEL} {DATASET}"
        ))))
        .build();
    let apart = owed_apart(&selection).expect("the names are IRIs");
    let read: Vec<(u32, Vec<String>, Vec<DatasetSelector>)> = apart
        .into_iter()
        .map(|(owed, part)| {
            let names = part.attr_filter.iter().map(ToString::to_string).collect();
            (owed.get(), names, part.dataset_id_filter)
        })
        .collect();
    assert_eq!(
        read,
        [
            (5, vec![SPEED.to_owned(), "https://example.com/load".to_owned()], Vec::new()),
            (15, vec![FUEL.to_owned()], vec![DatasetSelector::Default]),
            (15, vec![FUEL.to_owned()], vec![DatasetSelector::Id(uri(DATASET))]),
        ]
    );
}
