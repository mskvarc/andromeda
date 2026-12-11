//! The statements that read the history of a page of Entities: one statement
//! per kind of read, the identifiers of the page bound as one array.

use crate::{entity_reads::ENTITY_READ_PLANNING, history::build_temporal_history_query, scope_history::build_scope_history_query, stream_bound::StreamBound};
use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, identifier::Identifier, temporal_format::TemporalFormat, time_prop::TimeProp};
use andromeda_ngsi_ld_query::{
    entity_selection::EntitySelection,
    temporal::{
        aggregation_period::AggregationPeriod,
        compiled::CompiledTemporalQuery,
        instance_page::InstancePage,
        instance_selection::InstanceSelection,
        representation::Representation,
        window::{TemporalWindow, TimeInterval},
    },
};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use andromeda_postgresql_query::{history_source::HistoryBranch, query_names::QueryNames};
use andromeda_postgresql_seaquery::{assert_statement_snapshot, statement_planning::StatementPlanning};

/// The three Entities of the page every test reads.
fn page() -> Vec<Identifier> {
    (1..=3)
        .map(|number| format!("urn:ngsi-ld:Bin:{number}").parse().expect("a valid identifier"))
        .collect()
}

/// The instances created after 2026-01-01, 100 to a page, in `format`.
fn compiled(format: TemporalFormat) -> CompiledTemporalQuery {
    CompiledTemporalQuery::builder()
        .entities(EntitySelection::builder().build())
        .window(
            TemporalWindow::builder()
                .timeproperty(TimeProp::Created)
                .interval(TimeInterval::After("2026-01-01T00:00:00Z".parse().expect("a valid instant")))
                .build(),
        )
        .instances(InstanceSelection::builder().page(InstancePage::Forward { size: 100 }).build())
        .representation(Representation::builder().format(format).sys_attrs(SysAttrsInclusion::Strip).build())
        .build()
}

/// Clause 5.7.4: the history of every Entity of a page is one statement, the
/// three identifiers one array parameter read by one `UNNEST`, so neither the
/// statements nor their parameters grow with the page. The page is planned
/// generically, which is what lets the plan cache keep one plan for every
/// page of that shape.
#[test]
fn a_page_of_three_entities_reads_its_history_in_one_statement_over_one_array() {
    let entity_ids = page();
    let statement = build_temporal_history_query(
        &HistoryBranch::live_recorded(),
        &entity_ids,
        &compiled(TemporalFormat::Normalized),
        &QueryNames::default(),
        StreamBound::OwnEdge,
    )
    .expect("a renderable history read");
    assert_statement_snapshot!(
        "page-statements-a-page-of-three-entities-reads-its-history-in-one-statement-over-one-array",
        statement
    );
    pretty_assertions::assert_eq!(ENTITY_READ_PLANNING, StatementPlanning::Cached);
}

/// Clause 4.18: the reified Scope of the three Entities is one statement over
/// the same one array, apart from the attribute history.
#[test]
fn a_page_of_three_entities_reads_its_scope_history_in_one_statement_over_one_array() {
    let entity_ids = page();
    let statement = build_scope_history_query(&HistoryBranch::live_recorded(), &entity_ids, &compiled(TemporalFormat::Normalized));
    assert_statement_snapshot!(
        "page-statements-a-page-of-three-entities-reads-its-scope-history-in-one-statement-over-one-array",
        statement
    );
}

/// Clause 4.5.19: the aggregates of the three Entities are one statement over
/// one array, as the instances of a page are.
#[test]
fn a_page_of_three_entities_reads_its_aggregates_in_one_statement_over_one_array() {
    let entity_ids = page();
    let mut compiled = compiled(TemporalFormat::AggregatedValues);
    compiled.representation.aggr_methods = vec![AggrMethod::Max];
    compiled.representation.aggr_period_duration = AggregationPeriod::of_parameter("P1D").expect("a valid period");
    let statement = build_temporal_history_query(
        &HistoryBranch::live_recorded(),
        &entity_ids,
        &compiled,
        &QueryNames::default(),
        StreamBound::OwnEdge,
    )
    .expect("a renderable history read");
    assert_statement_snapshot!(
        "page-statements-a-page-of-three-entities-reads-its-aggregates-in-one-statement-over-one-array",
        statement
    );
    pretty_assertions::assert_eq!(ENTITY_READ_PLANNING, StatementPlanning::Cached);
}
