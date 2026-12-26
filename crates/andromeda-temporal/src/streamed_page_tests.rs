//! Answering a temporal query's page one Entity at a time.

use crate::{
    error::TemporalError,
    query_reading::QueryReading,
    service::TemporalService,
    service_limits::TemporalServiceLimits,
    streamed_page::{StreamedPageFailure, TemporalQueryPage},
    stub_broker::{StubBroker, admitted, limits, live_target, service_under, uri},
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::{
    attribute_type::AttributeType,
    identifier::Identifier,
    instance_identity::InstanceIdentity,
    time::date_time::NgsiLdDateTime,
    time_rel::TimeRel,
};
use andromeda_ngsi_ld_model::temporal::{
    StreamExtent,
    TemporalHistoryRow,
    TemporalValue,
    evolution_instance::EvolutionInstance,
    temporal_history::TemporalHistory,
};
use andromeda_ngsi_ld_number::JsonNumber;
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    filter::language_targeting::LanguageTargeting,
    page_window::PageWindow,
    temporal::contributed_entities::ContributedEntities,
};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use andromeda_ngsi_ld_request::query::temporal::{TemporalQueryParameters, admitted::AdmittedTemporalRequest};
use pct::form;
use std::{num::NonZeroU32, sync::Arc};

fn vehicle(number: u32) -> Identifier {
    uri(&format!("urn:ngsi-ld:Vehicle:{number}"))
}

/// Three instances of `speed`, the whole stream in the window.
fn three_speeds(entity: u32) -> Vec<TemporalHistoryRow> {
    (1..=3)
        .map(|minute| {
            let instant = format!("2020-01-01T01:0{minute}:00Z").parse::<NgsiLdDateTime>().expect("a valid instant").get();
            TemporalHistoryRow {
                attribute_name: "https://example.com/speed".parse().expect("a valid attribute name"),
                attribute_type: AttributeType::Property,
                dataset_id: None,
                value: TemporalValue::Number {
                    number: JsonNumber::from(minute),
                    datatype: None,
                },
                observed_at: Some(instant),
                recorded_at: instant,
                created_at: Some(instant),
                modified_at: Some(instant),
                instance: EvolutionInstance::Attribute(InstanceIdentity::Verbatim(uri(&format!("urn:ngsi-ld:Instance:{entity}:{minute}")))),
                metadata: None,
                stream_extent: StreamExtent::Whole,
            }
        })
        .collect()
}

/// A service paging at 19 instances and answering a `lastN` of up to 19 in
/// full over `broker`.
fn service(broker: StubBroker) -> TemporalService {
    service_over_shared(Arc::new(broker))
}

fn service_over_shared(broker: Arc<StubBroker>) -> TemporalService {
    let limits = limits();
    let mut instance_limits = limits.instance_limits;
    instance_limits.default_page = 19;
    instance_limits.maximum = 19;
    service_under(broker, None, TemporalServiceLimits { instance_limits, ..limits })
}

fn after_2020(last_n: Option<u32>) -> AdmittedTemporalRequest {
    admitted(TemporalQueryParameters {
        timerel: Some(TimeRel::After),
        time_at: Some("2020-01-01T00:00:00Z".parse().expect("a valid instant")),
        last_n: last_n.and_then(NonZeroU32::new),
        ..TemporalQueryParameters::default()
    })
}

async fn page_of(service: &TemporalService, params: &AdmittedTemporalRequest) -> Result<TemporalQueryPage, TemporalError> {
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
            ContributedEntities::default(),
        )
        .await
}

fn ids_of(histories: &[TemporalHistory]) -> Vec<Identifier> {
    histories.iter().filter_map(TemporalHistory::id).cloned().collect()
}

/// Clause 6.3.10: a `lastN` the page answers whole cuts no stream, so no
/// Entity waits for the others.
#[tokio::test]
async fn a_page_no_stream_of_which_can_be_cut_is_answered_one_entity_at_a_time_in_page_order() {
    let broker = StubBroker::new([])
        .paging(vehicle(1), three_speeds(1))
        .paging(vehicle(2), three_speeds(2))
        .paging(vehicle(3), three_speeds(3))
        .listing([vehicle(3), vehicle(1), vehicle(2)]);
    let service = service(broker);
    let TemporalQueryPage::Streamed(mut page) = page_of(&service, &after_2020(Some(5))).await.expect("a readable page") else {
        panic!("a page without a cut is answered one entity at a time");
    };
    let mut histories = Vec::new();
    while let Some(history) = page.next_entity().await.expect("a readable entity") {
        histories.push(history);
    }
    pretty_assertions::assert_eq!(ids_of(&histories), vec![vehicle(3), vehicle(1), vehicle(2)]);
    assert!(page.warnings().is_empty());
}

/// Clause 6.3.10: a forward page can cut its streams at one instant common to
/// every Entity, which the edges of its streams settle before any value is
/// read, so its Entities are answered one at a time too.
#[tokio::test]
async fn a_page_whose_streams_can_be_cut_is_answered_one_entity_at_a_time() {
    let broker = StubBroker::new([]).paging(vehicle(1), three_speeds(1)).listing([vehicle(1)]);
    let service = service(broker);
    let page = page_of(&service, &after_2020(None)).await.expect("a readable page");
    assert!(matches!(page, TemporalQueryPage::Streamed(_)));
}

#[tokio::test]
async fn an_entity_without_history_in_the_window_is_left_out_of_a_streamed_page() {
    let broker = StubBroker::new([])
        .paging(vehicle(1), three_speeds(1))
        .paging(vehicle(2), Vec::new())
        .paging(vehicle(3), three_speeds(3))
        .listing([vehicle(1), vehicle(2), vehicle(3)]);
    let service = service(broker);
    let result = page_of(&service, &after_2020(Some(5)))
        .await
        .expect("a readable page")
        .collected()
        .await
        .expect("a readable page");
    pretty_assertions::assert_eq!(ids_of(&result.entities), vec![vehicle(1), vehicle(3)]);
    assert!(result.warnings.is_empty());
}

/// Clause 5.7.4.4: a filter selects an Entity over all its instances, and the
/// last step decides what its representation includes, so one left without an
/// instance is answered in its place, whether the page is streamed whole, cut or
/// assembled. One the catalogue names no type of was deleted since.
#[tokio::test]
async fn an_entity_a_filter_leaves_no_instance_is_answered_in_its_place() {
    let q = "q=speed%3E2%3Bspeed%3C2";
    let geo = "georel=near%3BmaxDistance%3D%3D10&geometry=Point&coordinates=%5B1%2C2%5D";
    let aggregated = "format=aggregatedValues&aggrMethods=avg";
    for (query, answered) in [
        (format!("{q}&lastN=5"), vec![1, 2, 3]),
        (q.to_owned(), vec![1, 2, 3]),
        (geo.to_owned(), vec![1, 2, 3]),
        (format!("{q}&{geo}"), vec![1, 2, 3]),
        (format!("{q}&{aggregated}"), vec![1, 2, 3]),
        (format!("{q}&omit=id,type"), vec![1, 3]),
        ("scopeQ=/Madrid".to_owned(), vec![1, 3]),
        (aggregated.to_owned(), vec![]),
    ] {
        let params = form::from_str(&format!("{query}&timerel=after&timeAt=2020-01-01T00:00:00Z")).expect("a valid temporal query");
        let broker = StubBroker::new([])
            .paging(vehicle(1), three_speeds(1))
            .paging(vehicle(2), Vec::new())
            .paging(vehicle(3), three_speeds(3))
            .listing([vehicle(1), vehicle(2), vehicle(3), vehicle(4)]);
        let page = page_of(&service(broker), &admitted(params)).await.expect("a readable page");
        let result = page.collected().await.expect("a readable page");
        pretty_assertions::assert_eq!(ids_of(&result.entities), answered.into_iter().map(vehicle).collect::<Vec<_>>(), "{query}");
        assert!(result.warnings.is_empty(), "{query}");
    }
}

#[tokio::test]
async fn an_entity_whose_history_does_not_read_back_is_left_out_of_a_streamed_page_with_a_warning() {
    let broker = StubBroker::new([])
        .paging(vehicle(1), three_speeds(1))
        .unreadable(vehicle(2))
        .paging(vehicle(3), three_speeds(3))
        .listing([vehicle(1), vehicle(2), vehicle(3)]);
    let service = service(broker);
    let result = page_of(&service, &after_2020(Some(5)))
        .await
        .expect("a readable page")
        .collected()
        .await
        .expect("a readable page");
    pretty_assertions::assert_eq!(ids_of(&result.entities), vec![vehicle(1), vehicle(3)]);
    let warned: Vec<&Identifier> = result.warnings.iter().map(|warning| &warning.entity_id).collect();
    pretty_assertions::assert_eq!(warned, vec![&vehicle(2)]);
}

/// Clause 6.3.10: a page that cuts no stream is complete, so it carries no
/// range.
#[tokio::test]
async fn a_streamed_page_collected_is_the_complete_result_of_the_query() {
    let broker = StubBroker::new([])
        .paging(vehicle(2), three_speeds(2))
        .paging(vehicle(1), three_speeds(1))
        .listing([vehicle(2), vehicle(1)]);
    let service = service(broker);
    let result = service
        .query(
            &live_target(),
            &after_2020(Some(5)),
            &PageWindow::offset(20, 0),
            CountPolicy::Omit,
            QueryReading {
                context: &ContextSpec::core_only(),
                language_targeting: LanguageTargeting::Specification,
            },
            ContributedEntities::default(),
        )
        .await
        .expect("a readable page");
    pretty_assertions::assert_eq!(ids_of(&result.entities), vec![vehicle(2), vehicle(1)]);
    assert!(result.range.is_none());
    assert!(!result.any_truncated);
    assert!(result.warnings.is_empty());
}

/// The writer refuses the second Entity, as the page writer refuses the one
/// that passes the byte ceiling: the three Entities after it are never pulled
/// from the read.
#[tokio::test]
async fn a_refused_entity_ends_the_read_before_the_entities_after_it_are_pulled() {
    let broker = Arc::new(
        (1..=5)
            .fold(StubBroker::new([]), |broker, number| broker.paging(vehicle(number), three_speeds(number)))
            .listing((1..=5).map(vehicle)),
    );
    let service = service_over_shared(Arc::clone(&broker));
    let TemporalQueryPage::Streamed(mut page) = page_of(&service, &after_2020(Some(5))).await.expect("a readable page") else {
        panic!("a page without a cut is answered one entity at a time");
    };
    let mut written = 0;
    let outcome = service
        .write_streamed_page(&mut page, &ContextSpec::core_only(), SysAttrsInclusion::Strip, |_, _| {
            written += 1;
            if written == 2 { Err("the page passed its ceiling") } else { Ok(()) }
        })
        .await;
    assert!(matches!(outcome, Err(StreamedPageFailure::Write("the page passed its ceiling"))));
    pretty_assertions::assert_eq!(broker.history_pulls(), 2);
}
