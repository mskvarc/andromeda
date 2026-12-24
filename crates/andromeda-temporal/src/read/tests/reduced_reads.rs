//! The history a retrieval reads again to tell an Entity `datasetId` or the
//! projection reduced to no Attribute from one the window selects no history
//! of (clauses 5.7.3.4 and 5.7.3.5).

use crate::{
    error::TemporalError,
    read::tests::{observed, recording_reader::RecordingReader},
    service::TemporalReadResult,
    stub_broker::{StubBroker, admitted, live_target, service_reading, uri},
    temporal_not_found_reason::TemporalNotFoundReason,
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, temporal_format::TemporalFormat, time_rel::TimeRel};
use andromeda_ngsi_ld_model::temporal::{StreamExtent, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::{
    dataset_selector::DatasetSelector,
    projection::{expanded_projection::ExpandedProjection, expanded_projection_term::ExpandedProjectionTerm, written_projection_term::WrittenProjectionTerm},
    temporal::{instance_page::InstancePage, source_answers::SourceAnswers},
};
use andromeda_ngsi_ld_request::{query::temporal::TemporalQueryParameters, representation_parameter::WrittenValue};
use pretty_assertions::assert_eq;
use std::{num::NonZeroU32, sync::Arc};

fn terms(names: &[&str]) -> Vec<WrittenProjectionTerm> {
    names
        .iter()
        .map(|name| WrittenProjectionTerm {
            name: name.parse().expect("a valid name"),
            linked: Vec::new(),
        })
        .collect()
}

/// `totalCount` over every instance after 2020.
fn counted() -> TemporalQueryParameters {
    TemporalQueryParameters {
        timerel: Some(TimeRel::After),
        time_at: Some("2020-01-01T00:00:00Z".parse().expect("a valid instant")),
        format: Some(WrittenValue::Supported(TemporalFormat::AggregatedValues)),
        aggr_methods: Some(vec![AggrMethod::TotalCount]),
        ..TemporalQueryParameters::default()
    }
}

/// The retrieval of a Vehicle holding `speed` inside the window, none of
/// which the aggregation reads, and the reader it ran over.
async fn retrieved(params: TemporalQueryParameters) -> (Result<TemporalReadResult, TemporalError>, Arc<RecordingReader>) {
    let vehicle = uri("urn:ngsi-ld:Vehicle:1");
    let reader = Arc::new(RecordingReader::over(
        StubBroker::new([]).paging(vehicle.clone(), observed("speed", 1..=2, StreamExtent::Whole)),
    ));
    let result = service_reading(Arc::clone(&reader) as Arc<_>)
        .get(&live_target(), &vehicle, &admitted(params), &ContextSpec::core_only(), SourceAnswers::Absent)
        .await;
    (result, reader)
}

/// The window is read again without what reduced the Entity, as instances and
/// no further than one of each stream, whatever representation is asked for. No
/// aggregate is of a Scope.
#[tokio::test]
async fn an_entity_a_step_reduced_stands_on_one_instance_of_the_window() {
    let picking = TemporalQueryParameters {
        pick: Some(terms(&["id", "type", "https://example.com/fuelLevel"])),
        ..counted()
    };
    let narrowing = TemporalQueryParameters {
        dataset_id: Some(vec!["urn:ngsi-ld:Dataset:one".parse().expect("a valid dataset selector")]),
        ..counted()
    };
    for params in [picking, narrowing] {
        let (result, reader) = retrieved(params).await;
        let TemporalHistory::Aggregates(entity) = result.expect("the entity stands").history else {
            panic!("an aggregated representation is asked for");
        };
        assert!(entity.is_empty());
        let [query] = reader.history_queries().try_into().expect("one read settles it");
        assert_eq!(query.representation.format, TemporalFormat::Normalized);
        assert_eq!(query.instances.page, InstancePage::LastN { n: NonZeroU32::MIN });
        let all_but_the_scope = ExpandedProjection::builder().omit(vec![ExpandedProjectionTerm::Scope]).build();
        assert_eq!(query.projection, all_but_the_scope);
        assert_eq!(query.instances.dataset_id_filter, Vec::<DatasetSelector>::new());
        assert!(query.window.interval.is_bounded());
    }
}

/// Neither an Entity nothing reduces nor one its projection leaves neither
/// `id` nor `type` can stand on the window alone, so nothing is read again.
#[tokio::test]
async fn an_entity_left_no_member_is_not_found_without_a_second_read() {
    let picking = TemporalQueryParameters {
        pick: Some(terms(&["https://example.com/fuelLevel"])),
        ..counted()
    };
    for params in [counted(), picking] {
        let (result, reader) = retrieved(params).await;
        let result = result.map(drop);
        assert!(
            matches!(result, Err(TemporalError::NotFound(TemporalNotFoundReason::NoInstanceSelected { .. }))),
            "{result:?}"
        );
        assert!(reader.history_queries().is_empty());
    }
}
