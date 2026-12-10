//! The reads a temporal query's page makes of its history, and how the page
//! settles an Entity whose history fails.

use crate::{
    error::TemporalError,
    instance_limits::TemporalInstanceLimits,
    port::history_reader::TemporalHistoryReader,
    query_reading::QueryReading,
    query_warning_reason::TemporalQueryWarningReason,
    read::tests::{after_2020, recording_reader::RecordingReader},
    result_bound::ResultBound,
    service::{TemporalQueryResult, TemporalService},
    service_limits::TemporalServiceLimits,
    stub_broker::{StubBroker, limits, live_target, service_reading, service_under, uri},
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::{attribute_type::AttributeType, identifier::Identifier, instance_identity::InstanceIdentity, time::date_time::NgsiLdDateTime};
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
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use std::sync::Arc;

/// The `lastN` of a page answered one Entity at a time, whose streams are never
/// cut (clause 6.3.10).
const STREAMED_LAST_N: u32 = 5;

fn vehicle(number: u32) -> Identifier {
    uri(&format!("urn:ngsi-ld:Vehicle:{number}"))
}

/// `count` instances of `speed` of `entity`, all observed at one instant, in a
/// stream read to `extent`.
fn speeds(entity: u32, count: i64, extent: StreamExtent) -> Vec<TemporalHistoryRow> {
    let instant = "2024-01-01T00:00:00Z".parse::<NgsiLdDateTime>().expect("a valid instant").get();
    (1..=count)
        .map(|value| TemporalHistoryRow {
            attribute_name: "https://example.com/speed".parse().expect("a valid attribute name"),
            attribute_type: AttributeType::Property,
            dataset_id: None,
            value: TemporalValue::Number {
                number: JsonNumber::from(value),
                datatype: None,
            },
            observed_at: Some(instant),
            recorded_at: instant,
            created_at: Some(instant),
            modified_at: Some(instant),
            instance: EvolutionInstance::Attribute(InstanceIdentity::Verbatim(uri(&format!("urn:ngsi-ld:Instance:{entity}:{value}")))),
            metadata: None,
            stream_extent: extent,
        })
        .collect()
}

/// A broker listing `size` Entities, each holding one instance of `speed`.
fn broker_of(size: u32) -> StubBroker {
    let numbers = 1..=size;
    numbers
        .clone()
        .fold(StubBroker::new([]), |broker, number| {
            broker.paging(vehicle(number), speeds(number, 1, StreamExtent::Whole))
        })
        .listing(numbers.map(vehicle))
}

async fn query(service: &TemporalService, params: &AdmittedTemporalRequest) -> Result<TemporalQueryResult, TemporalError> {
    service
        .query(
            &live_target(),
            params,
            &PageWindow::offset(1000, 0),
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

/// A page of 1, 3 or 100 Entities reads its history in one read naming every
/// identifier, on the page cut at a common instant and on the page answered
/// one Entity at a time, so the statements a store makes of the read do not
/// grow with the page.
#[tokio::test]
async fn a_page_reads_every_entity_s_history_in_one_read_whatever_its_size() {
    for last_n in [None, Some(STREAMED_LAST_N)] {
        for size in [1, 3, 100] {
            let reader = Arc::new(RecordingReader::over(broker_of(size)));
            let service = service_reading(Arc::clone(&reader) as Arc<dyn TemporalHistoryReader>);
            let result = query(&service, &after_2020(last_n)).await.expect("a readable page");
            let expected: Vec<Identifier> = (1..=size).map(vehicle).collect();
            pretty_assertions::assert_eq!(ids_of(&result.entities), expected, "lastN {last_n:?}, {size} Entities");
            pretty_assertions::assert_eq!(reader.history_reads(), vec![expected], "lastN {last_n:?}, {size} Entities");
        }
    }
}

/// Clause 6.3.17: one Entity whose stored history does not read back is left
/// out with a warning, and the others of the page are served from the same
/// read. The page answered one Entity at a time settles it alike, which
/// `streamed_page_tests` pins.
#[tokio::test]
async fn an_entity_whose_history_does_not_read_back_settles_alone_with_a_warning() {
    let broker = StubBroker::new([])
        .paging(vehicle(1), speeds(1, 1, StreamExtent::Whole))
        .unreadable(vehicle(2))
        .paging(vehicle(3), speeds(3, 1, StreamExtent::Whole))
        .listing((1..=3).map(vehicle));
    let reader = Arc::new(RecordingReader::over(broker));
    let service = service_reading(Arc::clone(&reader) as Arc<dyn TemporalHistoryReader>);
    let result = query(&service, &after_2020(None)).await.expect("a readable page");
    pretty_assertions::assert_eq!(ids_of(&result.entities), vec![vehicle(1), vehicle(3)]);
    let [warning] = result.warnings.as_slice() else {
        panic!("one warning for the one unreadable entity: {:?}", result.warnings);
    };
    pretty_assertions::assert_eq!(warning.entity_id, vehicle(2));
    assert!(
        matches!(warning.reason, TemporalQueryWarningReason::Unrenderable(TemporalError::Persistence(_))),
        "{:?}",
        warning.reason
    );
    pretty_assertions::assert_eq!(reader.history_reads(), vec![vec![vehicle(1), vehicle(2), vehicle(3)]]);
}

/// Clause 5.5.6 makes `TooManyResults` a refusal of the request, and clause
/// 6.3.10 gives one response one `Content-Range`, so an edge group above
/// `temporal.query.max_edge_group` refuses the whole page, the Entity within
/// the bound included, and none is served with a warning.
#[tokio::test]
async fn an_edge_group_above_the_bound_refuses_the_whole_page() {
    let broker = StubBroker::new([])
        .paging(vehicle(1), speeds(1, 25, StreamExtent::Cut))
        .paging(vehicle(2), speeds(2, 3, StreamExtent::Cut))
        .listing([vehicle(1), vehicle(2)]);
    let limits = limits();
    let service = service_under(
        Arc::new(broker),
        None,
        TemporalServiceLimits {
            instance_limits: TemporalInstanceLimits {
                default_page: 19,
                maximum: 19,
                edge_group: 20,
                ..limits.instance_limits
            },
            ..limits
        },
    );
    let Err(refusal) = query(&service, &after_2020(None)).await else {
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
}
