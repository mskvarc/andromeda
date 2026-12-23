//! A page whose instance page has a direction, answered one Entity at a time
//! at the common cut its streams' edges settle (clause 6.3.10), against the
//! page read whole.

use crate::{
    error::TemporalError,
    instance_limits::TemporalInstanceLimits,
    port::history_reader::TemporalHistoryReader,
    query_reading::QueryReading,
    read::{
        rendered_entity::{EntityHistoryPage, render_history_page},
        tests::{after_2020, minute, observed, recording_reader::RecordingReader},
    },
    result_bound::ResultBound,
    service::{TemporalRange, TemporalService},
    service_limits::TemporalServiceLimits,
    streamed_page::{StreamedTemporalPage, TemporalQueryPage},
    stub_broker::{StubBroker, limits, live_target, service_reading_under, uri},
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    attribute_type::AttributeType,
    entity_type_name::EntityTypeName,
    identifier::Identifier,
    time_prop::TimeProp,
};
use andromeda_ngsi_ld_model::temporal::{StreamExtent, TemporalHistoryRow, temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    filter::language_targeting::LanguageTargeting,
    page_window::PageWindow,
    projection::attrs_selection::AttrsAdmission,
    temporal::{
        continuation::TemporalContinuation,
        contributed_entities::{ContributedEntities, ContributedRendering},
        window::TimeInterval,
    },
};
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use chrono::Duration;
use std::{iter, num::NonZeroU32, sync::Arc};

fn vehicle(number: u32) -> Identifier {
    uri(&format!("urn:ngsi-ld:Vehicle:{number}"))
}

/// A service reading through `reader`, paging at 19 instances, answering a
/// `lastN` of up to 19 whole, and carrying edge groups of up to `edge_group`.
fn paging_service(reader: &Arc<RecordingReader>, edge_group: u32) -> TemporalService {
    let limits = limits();
    service_reading_under(
        Arc::clone(reader) as Arc<dyn TemporalHistoryReader>,
        TemporalServiceLimits {
            instance_limits: TemporalInstanceLimits {
                default_page: 19,
                maximum: 19,
                edge_group,
                ..limits.instance_limits
            },
            ..limits
        },
    )
}

async fn page_of(service: &TemporalService, params: &AdmittedTemporalRequest, contributed: ContributedEntities) -> Result<TemporalQueryPage, TemporalError> {
    service
        .query_page(
            &live_target(),
            params,
            &PageWindow::offset(20, 0),
            CountPolicy::Omit,
            QueryReading {
                context: &ContextSpec::core_only(),
                language_targeting: LanguageTargeting::Specification,
            },
            contributed,
        )
        .await
}

async fn streamed(service: &TemporalService, params: &AdmittedTemporalRequest) -> Box<StreamedTemporalPage> {
    let TemporalQueryPage::Streamed(page) = page_of(service, params, ContributedEntities::default()).await.expect("a readable page") else {
        panic!("an instance page holding no whole window is answered one Entity at a time");
    };
    page
}

async fn every_entity(page: &mut StreamedTemporalPage) -> Vec<TemporalHistory> {
    let mut histories = Vec::new();
    while let Some(history) = page.next_entity().await.expect("a readable entity") {
        histories.push(history);
    }
    histories
}

fn read_page(entity_id: Identifier, rows: Vec<TemporalHistoryRow>) -> EntityHistoryPage {
    EntityHistoryPage {
        entity_id,
        rows,
        unread: Vec::new(),
    }
}

/// The range `pages` report read whole: the cut their rows settle and the
/// instants the cut keeps of them.
async fn assembled_range(service: &TemporalService, params: &AdmittedTemporalRequest, pages: &[EntityHistoryPage]) -> Option<TemporalRange> {
    let compiled = service
        .compile_temporal_query(
            params,
            QueryReading {
                context: &ContextSpec::core_only(),
                language_targeting: LanguageTargeting::Specification,
            },
            AttrsAdmission::ReifiedScopeAdmitted,
        )
        .await
        .expect("a query that compiles");
    let settled = service.common_page_cut(&compiled, pages).expect("every group within the bound")?;
    let kept: Vec<_> = pages
        .iter()
        .flat_map(|page| &page.rows)
        .filter(|row| settled.cut.keeps(row, TimeProp::Observed))
        .filter_map(|row| row.observed_at)
        .collect();
    let observed = kept.iter().min().copied().zip(kept.iter().max().copied());
    Some(settled.range(compiled.window.interval, observed))
}

fn document(history: &TemporalHistory) -> &TemporalDocument {
    match history {
        TemporalHistory::Instances(document) => document,
        TemporalHistory::Aggregates(_) => panic!("an instance page renders instances"),
    }
}

/// Clause 6.3.10: vehicle 1's `speed` was cut at 01:19 and vehicle 2's at
/// 01:23, so both stream at 01:19, and the range and continuation the page
/// read whole reports are known before either Entity is read.
#[tokio::test]
async fn a_forward_page_with_a_cut_streams_its_entities_at_the_common_cut() {
    let first = observed("speed", 1..=19, StreamExtent::Cut);
    let second = observed("speed", 5..=23, StreamExtent::Cut);
    let broker = StubBroker::new([])
        .paging(vehicle(1), first.clone())
        .paging(vehicle(2), second.clone())
        .listing([vehicle(1), vehicle(2)]);
    let reader = Arc::new(RecordingReader::over(broker));
    let service = paging_service(&reader, 100);
    let params = after_2020(None);
    let mut page = streamed(&service, &params).await;
    let assembled = assembled_range(&service, &params, &[read_page(vehicle(1), first), read_page(vehicle(2), second)]).await;
    pretty_assertions::assert_eq!(page.range(), assembled);
    pretty_assertions::assert_eq!(
        page.range().and_then(|range| range.next),
        Some(TemporalContinuation {
            interval: TimeInterval::After(minute(19) + Duration::microseconds(1)),
            last_n: None,
        })
    );
    pretty_assertions::assert_eq!(reader.history_pulls(), 0);
    let latest: Vec<_> = every_entity(&mut page)
        .await
        .iter()
        .map(|history| history.instant_span(TimeProp::Observed))
        .collect();
    pretty_assertions::assert_eq!(latest, vec![Some((minute(1), minute(19))), Some((minute(5), minute(19)))]);
    pretty_assertions::assert_eq!(reader.history_reads(), vec![vec![vehicle(1), vehicle(2)]]);
    pretty_assertions::assert_eq!(reader.finished_reads(), 0);
}

/// A `lastN` of 50 over a maximum of 19 pages backwards: vehicle 1's `speed`
/// was cut at 01:02 and vehicle 2's `temperature` at 01:08, so both are cut
/// back to 01:08, where vehicle 1's `fuelLevel` received its 6 instances, the
/// fewest of any stream. The continuation asks for the 44 it is still owed,
/// before 01:08, as the page read whole does.
#[tokio::test]
async fn a_backward_page_continues_with_the_last_n_its_sparsest_stream_is_owed() {
    let mut first = observed("speed", 2..=20, StreamExtent::Cut);
    first.extend(observed("fuelLevel", 15..=20, StreamExtent::Whole));
    let second = observed("temperature", 8..=26, StreamExtent::Cut);
    let broker = StubBroker::new([])
        .paging(vehicle(1), first.clone())
        .paging(vehicle(2), second.clone())
        .listing([vehicle(1), vehicle(2)]);
    let reader = Arc::new(RecordingReader::over(broker));
    let service = paging_service(&reader, 100);
    let params = after_2020(Some(50));
    let page = streamed(&service, &params).await;
    let assembled = assembled_range(&service, &params, &[read_page(vehicle(1), first), read_page(vehicle(2), second)]).await;
    pretty_assertions::assert_eq!(page.range(), assembled);
    pretty_assertions::assert_eq!(
        page.range().and_then(|range| range.next),
        Some(TemporalContinuation {
            interval: TimeInterval::Between {
                from: "2020-01-01T00:00:00Z".parse().expect("a valid instant"),
                to: minute(8),
            },
            last_n: NonZeroU32::new(44),
        })
    );
}

/// Clause 5.5.6 leaves the threshold of `TooManyResults` to the
/// implementation: vehicle 1's page ends on 25 instances sharing one instant,
/// counted up to 21 against a bound of 20 and then counted whole, so the page
/// is refused naming 25 before any Entity's history is read, and its read is
/// finished rather than dropped.
#[tokio::test]
async fn an_edge_group_above_the_bound_refuses_the_page_before_any_entity_is_read() {
    let broker = StubBroker::new([])
        .paging(vehicle(1), observed("speed", iter::repeat_n(3, 25), StreamExtent::Cut))
        .paging(vehicle(2), observed("speed", 1..=3, StreamExtent::Cut))
        .listing([vehicle(1), vehicle(2)]);
    let reader = Arc::new(RecordingReader::over(broker));
    let service = paging_service(&reader, 20);
    let Err(refusal) = page_of(&service, &after_2020(None), ContributedEntities::default()).await else {
        panic!("a group above the bound refuses the page");
    };
    assert!(
        matches!(
            refusal,
            TemporalError::TooManyResults {
                matched: 25,
                maximum: 20,
                bound: ResultBound::EdgeGroup,
            }
        ),
        "{refusal:?}"
    );
    pretty_assertions::assert_eq!(reader.history_pulls(), 0);
    pretty_assertions::assert_eq!(reader.finished_reads(), 1);
}

/// No stream holds an instance beyond its page, so the page is complete: it
/// reports no range and answers every instance of its window, one Entity at a
/// time.
#[tokio::test]
async fn a_page_without_a_cut_streams_every_instance_of_its_window() {
    let broker = StubBroker::new([])
        .paging(vehicle(1), observed("speed", 1..=5, StreamExtent::Whole))
        .paging(vehicle(2), observed("speed", 3..=9, StreamExtent::Whole))
        .listing([vehicle(1), vehicle(2)]);
    let reader = Arc::new(RecordingReader::over(broker));
    let service = paging_service(&reader, 100);
    let mut page = streamed(&service, &after_2020(None)).await;
    pretty_assertions::assert_eq!(page.range(), None);
    let instances: Vec<usize> = every_entity(&mut page)
        .await
        .iter()
        .map(|history| document(history).instances().count())
        .collect();
    pretty_assertions::assert_eq!(instances, vec![5, 7]);
}

/// Clause 5.7.4.4 narrows and pages a contributed Entity's merged instances
/// once every part is merged, so a page holding one read over its whole
/// window is read whole before it is cut.
#[tokio::test]
async fn a_page_holding_a_contributed_whole_window_is_still_assembled() {
    let broker = StubBroker::new([])
        .paging(vehicle(1), observed("speed", 1..=19, StreamExtent::Cut))
        .paging(vehicle(2), observed("speed", 1..=40, StreamExtent::Whole))
        .listing([vehicle(1), vehicle(2)]);
    let reader = Arc::new(RecordingReader::over(broker));
    let service = paging_service(&reader, 100);
    let contributed = ContributedEntities::new([vehicle(2)], ContributedRendering::WholeWindow);
    let page = page_of(&service, &after_2020(None), contributed).await.expect("a readable page");
    assert!(matches!(page, TemporalQueryPage::Assembled(_)));
}

/// Vehicle 2's stored history does not read back, but its edges did, so its
/// instants from 01:00 count in the range the head reported before it was
/// read, while it is answered as a warning and vehicle 1 streams.
#[tokio::test]
async fn an_entity_that_fails_to_decode_is_a_warning_and_its_instants_stay_in_the_range() {
    let broker = StubBroker::new([])
        .paging(vehicle(1), observed("speed", 1..=19, StreamExtent::Cut))
        .paging(vehicle(2), observed("speed", 0..=30, StreamExtent::Cut))
        .unreadable(vehicle(2))
        .listing([vehicle(1), vehicle(2)]);
    let reader = Arc::new(RecordingReader::over(broker));
    let service = paging_service(&reader, 100);
    let mut page = streamed(&service, &after_2020(None)).await;
    pretty_assertions::assert_eq!(page.range().and_then(|range| range.observed), Some((minute(0), minute(19))));
    let answered: Vec<Identifier> = every_entity(&mut page).await.iter().filter_map(TemporalHistory::id).cloned().collect();
    pretty_assertions::assert_eq!(answered, vec![vehicle(1)]);
    let warned: Vec<&Identifier> = page.warnings().iter().map(|warning| &warning.entity_id).collect();
    pretty_assertions::assert_eq!(warned, vec![&vehicle(2)]);
}

/// Neither vehicle's stored history reads back, but both edges did, so the
/// page reports the range they settled, from 01:00 to the cut at 01:19, and
/// answers no Entity, each a warning; the same page read whole reports no
/// range.
#[tokio::test]
async fn a_page_every_entity_of_which_fails_to_decode_still_reports_its_range() {
    let first = observed("speed", 1..=19, StreamExtent::Cut);
    let second = observed("speed", 0..=30, StreamExtent::Cut);
    let broker = StubBroker::new([])
        .paging(vehicle(1), first)
        .paging(vehicle(2), second)
        .unreadable(vehicle(1))
        .unreadable(vehicle(2))
        .listing([vehicle(1), vehicle(2)]);
    let reader = Arc::new(RecordingReader::over(broker));
    let service = paging_service(&reader, 100);
    let params = after_2020(None);
    let mut page = streamed(&service, &params).await;
    pretty_assertions::assert_eq!(page.range().and_then(|range| range.observed), Some((minute(0), minute(19))));
    assert!(every_entity(&mut page).await.is_empty());
    let warned: Vec<&Identifier> = page.warnings().iter().map(|warning| &warning.entity_id).collect();
    pretty_assertions::assert_eq!(warned, vec![&vehicle(1), &vehicle(2)]);
    pretty_assertions::assert_eq!(assembled_range(&service, &params, &[]).await, None);
}

/// Vehicle 2's edges do not read back, so it takes no part in what they
/// settle: the page is cut at 01:19, where vehicle 1 was, not at the 01:10
/// vehicle 2's stream was cut at, and the range opens at vehicle 1's 01:01,
/// not at its 01:00. Its history is not read and it is answered as a warning.
#[tokio::test]
async fn an_entity_whose_edges_fail_to_decode_is_a_warning_beside_a_cut() {
    let broker = StubBroker::new([])
        .paging(vehicle(1), observed("speed", 1..=19, StreamExtent::Cut))
        .paging(vehicle(2), observed("speed", 0..=10, StreamExtent::Cut))
        .paging(vehicle(3), observed("speed", 5..=23, StreamExtent::Cut))
        .unreadable_edges(vehicle(2))
        .listing([vehicle(1), vehicle(2), vehicle(3)]);
    let reader = Arc::new(RecordingReader::over(broker));
    let service = paging_service(&reader, 100);
    let mut page = streamed(&service, &after_2020(None)).await;
    pretty_assertions::assert_eq!(page.range().and_then(|range| range.observed), Some((minute(1), minute(19))));
    let answered: Vec<(Option<Identifier>, Option<_>)> = every_entity(&mut page)
        .await
        .iter()
        .map(|history| (history.id().cloned(), history.instant_span(TimeProp::Observed)))
        .collect();
    pretty_assertions::assert_eq!(
        answered,
        vec![
            (Some(vehicle(1)), Some((minute(1), minute(19)))),
            (Some(vehicle(3)), Some((minute(5), minute(19)))),
        ]
    );
    let warned: Vec<&Identifier> = page.warnings().iter().map(|warning| &warning.entity_id).collect();
    pretty_assertions::assert_eq!(warned, vec![&vehicle(2)]);
    pretty_assertions::assert_eq!(reader.history_pulls(), 2);
}

/// Vehicle 2's edges do not read back on a page no other stream of which is
/// cut: the page is complete, vehicle 1 answers every instance of its
/// window, and vehicle 2 is answered as a warning, its history not read.
#[tokio::test]
async fn an_entity_whose_edges_fail_to_decode_is_a_warning_on_a_page_without_a_cut() {
    let broker = StubBroker::new([])
        .paging(vehicle(1), observed("speed", 1..=5, StreamExtent::Whole))
        .paging(vehicle(2), observed("speed", 3..=9, StreamExtent::Whole))
        .unreadable_edges(vehicle(2))
        .listing([vehicle(1), vehicle(2)]);
    let reader = Arc::new(RecordingReader::over(broker));
    let service = paging_service(&reader, 100);
    let mut page = streamed(&service, &after_2020(None)).await;
    pretty_assertions::assert_eq!(page.range(), None);
    let answered: Vec<(Option<Identifier>, usize)> = every_entity(&mut page)
        .await
        .iter()
        .map(|history| (history.id().cloned(), document(history).instances().count()))
        .collect();
    pretty_assertions::assert_eq!(answered, vec![(Some(vehicle(1)), 5)]);
    let warned: Vec<&Identifier> = page.warnings().iter().map(|warning| &warning.entity_id).collect();
    pretty_assertions::assert_eq!(warned, vec![&vehicle(2)]);
    pretty_assertions::assert_eq!(reader.history_pulls(), 1);
}

/// A `lastN` of 50 over a maximum of 19 pages backwards: both vehicles are cut
/// back to 01:08, and vehicle 2's kept counts do not read back. It takes no
/// part in the continuation, which asks for the 31 vehicle 1's `speed`, its
/// sparsest stream of 19, is still owed rather than the 43 vehicle 2's
/// `fuelLevel` of 7 would ask for; its history is not read and it is answered
/// as a warning while vehicle 1 answers at the cut.
#[tokio::test]
async fn an_entity_whose_kept_counts_fail_to_decode_is_a_warning_and_leaves_the_continuation() {
    let mut second = observed("temperature", 8..=26, StreamExtent::Cut);
    second.extend(observed("fuelLevel", 20..=26, StreamExtent::Whole));
    let broker = StubBroker::new([])
        .paging(vehicle(1), observed("speed", 8..=26, StreamExtent::Cut))
        .paging(vehicle(2), second)
        .unreadable_counts(vehicle(2))
        .listing([vehicle(1), vehicle(2)]);
    let reader = Arc::new(RecordingReader::over(broker));
    let service = paging_service(&reader, 100);
    let mut page = streamed(&service, &after_2020(Some(50))).await;
    pretty_assertions::assert_eq!(
        page.range().and_then(|range| range.next),
        Some(TemporalContinuation {
            interval: TimeInterval::Between {
                from: "2020-01-01T00:00:00Z".parse().expect("a valid instant"),
                to: minute(8),
            },
            last_n: NonZeroU32::new(31),
        })
    );
    let answered: Vec<(Option<Identifier>, Option<_>)> = every_entity(&mut page)
        .await
        .iter()
        .map(|history| (history.id().cloned(), history.instant_span(TimeProp::Observed)))
        .collect();
    pretty_assertions::assert_eq!(answered, vec![(Some(vehicle(1)), Some((minute(8), minute(26))))]);
    let warned: Vec<&Identifier> = page.warnings().iter().map(|warning| &warning.entity_id).collect();
    pretty_assertions::assert_eq!(warned, vec![&vehicle(2)]);
    pretty_assertions::assert_eq!(reader.history_pulls(), 1);
}

/// Vehicle 2's `isParkedIn` lies wholly beyond the cut vehicle 1's `speed`
/// makes at 01:19, so it is read no further than its edge; it still renders
/// as the page read whole renders it, an attribute with no instance in the
/// family its first instance records (clause 4.5.9).
#[tokio::test]
async fn an_attribute_the_cut_empties_renders_as_the_page_read_whole_renders_it() {
    let first = observed("speed", 1..=19, StreamExtent::Cut);
    let second: Vec<TemporalHistoryRow> = observed("isParkedIn", 30..=35, StreamExtent::Whole)
        .into_iter()
        .map(|row| TemporalHistoryRow {
            attribute_type: AttributeType::Relationship,
            ..row
        })
        .collect();
    let broker = StubBroker::new([])
        .paging(vehicle(1), first.clone())
        .paging(vehicle(2), second.clone())
        .listing([vehicle(1), vehicle(2)]);
    let reader = Arc::new(RecordingReader::over(broker));
    let service = paging_service(&reader, 100);
    let params = after_2020(None);
    let mut page = streamed(&service, &params).await;
    let streamed_histories = every_entity(&mut page).await;
    let compiled = service
        .compile_temporal_query(
            &params,
            QueryReading {
                context: &ContextSpec::core_only(),
                language_targeting: LanguageTargeting::Specification,
            },
            AttrsAdmission::ReifiedScopeAdmitted,
        )
        .await
        .expect("a query that compiles");
    let pages = [read_page(vehicle(1), first), read_page(vehicle(2), second)];
    let cut = service.common_page_cut(&compiled, &pages).expect("every group within the bound");
    let [_, emptied] = pages;
    let types = vec!["https://example.com/Thing".parse::<EntityTypeName>().expect("a valid type")];
    let assembled = render_history_page(emptied, &types, &compiled, cut).expect("a rendered page");
    let [_, second_streamed] = streamed_histories.as_slice() else {
        panic!("both vehicles answer: {streamed_histories:?}");
    };
    pretty_assertions::assert_eq!(document(second_streamed), document(&assembled.history));
    pretty_assertions::assert_eq!(
        document(second_streamed)
            .emptied()
            .get(&"https://example.com/isParkedIn".parse::<AttributeName>().expect("a valid attribute name")),
        Some(&Some(AttributeType::Relationship))
    );
}
