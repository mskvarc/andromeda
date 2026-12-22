//! What an Entity whose instances mix units within a period makes of the
//! aggregated reads that meet it.

use crate::{
    aggregation_conflict::AggregationConflict,
    error::TemporalError,
    query_reading::QueryReading,
    service::TemporalQueryResult,
    streamed_page::TemporalQueryPage,
    stub_broker::{StubBroker, admitted, live_target, service, uri},
    temporal_validation_reason::TemporalValidationReason,
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::{
    aggr_method::AggrMethod,
    attribute_type::AttributeType,
    identifier::Identifier,
    temporal_format::TemporalFormat,
    time_rel::TimeRel,
};
use andromeda_ngsi_ld_model::temporal::{
    StreamExtent,
    aggregation_row::{AggregationAverage, TemporalAggregationRow},
    period_bounds::PeriodBounds,
    temporal_history::TemporalHistory,
};
use andromeda_ngsi_ld_number::JsonNumber;
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    filter::language_targeting::LanguageTargeting,
    page_window::PageWindow,
    temporal::{contributed_entities::ContributedEntities, source_answers::SourceAnswers},
};
use andromeda_ngsi_ld_request::{
    query::temporal::{TemporalQueryParameters, admitted::AdmittedTemporalRequest},
    representation_parameter::WrittenValue,
};
use cefact_units::UnitCode;

fn silo(number: u32) -> Identifier {
    uri(&format!("urn:ngsi-ld:Silo:{number}"))
}

/// The average `temperature` of one Silo over the whole window.
fn average() -> TemporalAggregationRow {
    TemporalAggregationRow {
        attribute_name: "https://example.com/temperature".parse().expect("a valid attribute name"),
        attribute_type: AttributeType::Property,
        dataset_id: None,
        period: PeriodBounds {
            start: "2024-01-01T00:00:00Z".parse().expect("a valid instant"),
            end: "2024-01-02T00:00:00Z".parse().expect("a valid instant"),
        },
        avg: Some(AggregationAverage::Number(JsonNumber::from(21))),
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

/// A broker listing three Silos, the second of which mixes units.
fn silos() -> StubBroker {
    StubBroker::new([(silo(1), Vec::new()), (silo(3), Vec::new())])
        .mixing(silo(2))
        .aggregating(vec![average()])
        .listing((1..=3).map(silo))
}

/// `avg` over every instance after 2024, naming no Attribute.
fn averages() -> AdmittedTemporalRequest {
    admitted(TemporalQueryParameters {
        timerel: Some(TimeRel::After),
        time_at: Some("2024-01-01T00:00:00Z".parse().expect("a valid instant")),
        format: Some(WrittenValue::Supported(TemporalFormat::AggregatedValues)),
        aggr_methods: Some(vec![AggrMethod::Avg]),
        ..TemporalQueryParameters::default()
    })
}

const fn reading(context: &ContextSpec) -> QueryReading<'_> {
    QueryReading {
        context,
        language_targeting: LanguageTargeting::Specification,
    }
}

async fn queried(broker: StubBroker, contributed: ContributedEntities) -> Result<TemporalQueryResult, TemporalError> {
    service(broker)
        .query(
            &live_target(),
            &averages(),
            &PageWindow::offset(20, 0),
            CountPolicy::Omit,
            reading(&ContextSpec::core_only()),
            contributed,
        )
        .await
}

/// Whether the error names `load` and the two units its instances mix.
fn names_the_mixed_units(error: &TemporalError) -> bool {
    matches!(
        error,
        TemporalError::Validation(TemporalValidationReason::MixedAggregation {
            attribute,
            conflict: AggregationConflict::Units {
                first: UnitCode::Kgm,
                second: UnitCode::Grm,
            },
        }) if attribute.as_str() == "https://example.com/load"
    )
}

/// Clause 5.7.4.4 raises the refusal for the request, so an Entity among
/// others that can be aggregated is not left out of the answer.
#[tokio::test]
async fn a_query_reaching_an_entity_of_mixed_units_is_refused_as_its_retrieval_is() {
    let Err(refused) = queried(silos(), ContributedEntities::default()).await else {
        panic!("the query is refused");
    };
    assert!(names_the_mixed_units(&refused), "{refused:?}");
    let Err(retrieved) = service(silos())
        .get(&live_target(), &silo(2), &averages(), &ContextSpec::core_only(), SourceAnswers::Absent)
        .await
    else {
        panic!("the retrieval is refused");
    };
    assert!(names_the_mixed_units(&retrieved), "{retrieved:?}");
}

/// Clause 5.7.4.4 aggregates the merged Entity, so once a Context Source
/// answered, the refusal of the part held here is the merge's to settle, and
/// the other Entities stand beside it.
#[tokio::test]
async fn a_page_beside_a_source_hands_the_refused_entity_to_the_merge() {
    let opened = service(silos())
        .query_page(
            &live_target(),
            &averages(),
            &PageWindow::offset(20, 0),
            CountPolicy::Omit,
            reading(&ContextSpec::core_only()),
            ContributedEntities::none_beside(SourceAnswers::Held),
        )
        .await
        .expect("the page is read");
    let TemporalQueryPage::Assembled(page) = opened else {
        panic!("an aggregated page is assembled");
    };
    let answered: Vec<&Identifier> = page.entities.iter().filter_map(TemporalHistory::id).collect();
    pretty_assertions::assert_eq!(answered, vec![&silo(1), &silo(3)]);
    let [refused] = page.refused.as_slice() else {
        panic!("one refused entity: {:?}", page.refused);
    };
    pretty_assertions::assert_eq!(refused.entity_id, silo(2));
    assert!(names_the_mixed_units(&refused.error), "{refused:?}");
    assert!(page.warnings.is_empty(), "{:?}", page.warnings);
}

/// A caller that merges nothing decides on this broker's part, whatever a
/// source answered.
#[tokio::test]
async fn a_query_whose_caller_merges_nothing_is_refused_beside_a_source_too() {
    let Err(refused) = queried(silos(), ContributedEntities::none_beside(SourceAnswers::Held)).await else {
        panic!("the query is refused");
    };
    assert!(names_the_mixed_units(&refused), "{refused:?}");
}
