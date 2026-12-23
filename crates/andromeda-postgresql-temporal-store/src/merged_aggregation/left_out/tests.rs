use crate::merged_aggregation::{
    StagedWrites,
    left_out::{followed_rows, unmet_rows_apart},
    staging_of,
};
use andromeda_context_commit::{write_id::WriteId, write_record::WriteRecord};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, temporal_format::TemporalFormat, time_prop::TimeProp};
use andromeda_ngsi_ld_query::{
    entity_selection::EntitySelection,
    filter::{Filter, compiled_filter::CompiledFilter, language_matching::LanguageMatching},
    name_stage::Written,
    namespace_expander::EXAMPLE_NAMESPACE,
    split_filter::LeafTruths,
    temporal::{
        compiled::CompiledTemporalQuery,
        instance_selection::InstanceSelection,
        representation::Representation,
        window::{TemporalWindow, TimeInterval},
    },
};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use andromeda_postgresql_query::query_names::QueryNames;
use andromeda_postgresql_seaquery::assert_statement_snapshot;
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};
use uuid::Uuid;

fn vehicle() -> Identifier {
    "urn:ngsi-ld:Vehicle:1".parse().expect("a valid identifier")
}

/// The answered instances staged by the write 1, and what is not aggregated by
/// the write 2.
fn writes() -> StagedWrites {
    let write = |number| WriteRecord::restored(WriteId::from_uuid(Uuid::from_u128(number)), "2030-01-01T12:00:00Z".parse().expect("an instant"));
    StagedWrites {
        joining: write(1),
        apart: write(2),
    }
}

/// The aggregates of the default instances of an Entity `q` selects, from noon on.
fn aggregated(q: Option<&str>) -> CompiledTemporalQuery {
    let filter = |q: &str| {
        let filter = EXAMPLE_NAMESPACE
            .expanded(q.parse::<Filter<Written>>().expect("q parses"))
            .expect("the names expand");
        CompiledFilter::new(filter, LanguageMatching::TagEquality)
    };
    CompiledTemporalQuery::builder()
        .entities(EntitySelection::builder().q(q.map(filter)).build())
        .window(
            TemporalWindow::builder()
                .timeproperty(TimeProp::Observed)
                .interval(TimeInterval::After("2030-01-01T12:00:00Z".parse().expect("an instant")))
                .build(),
        )
        .instances(
            InstanceSelection::builder()
                .dataset_id_filter(vec!["@none".parse().expect("a dataset selector")])
                .build(),
        )
        .representation(
            Representation::builder()
                .format(TemporalFormat::AggregatedValues)
                .sys_attrs(SysAttrsInclusion::Strip)
                .build(),
        )
        .build()
}

/// Which instances of a Relationship a filter follows meet it is told in memory,
/// so they are read whole, the ones held here among the merged instances of the
/// window alone, whatever their `datasetId`.
#[test]
fn the_instances_of_a_followed_relationship_are_read_whole() {
    assert_statement_snapshot!(
        "left-out-the-instances-of-a-followed-relationship-are-read-whole",
        followed_rows(
            &vehicle(),
            (&aggregated(None), &QueryNames::default()),
            vec![AttributeNameKey::from(4)],
            &writes()
        )
    );
}

/// An answered instance is staged without the members a filter may read, so
/// its row would meet none that names one. It was tested before it was staged.
#[test]
fn a_filter_is_read_over_no_row_a_source_answered() {
    let names = QueryNames {
        attributes: ResolvedNames::from_pairs([("https://example.com/speed".parse().expect("an attribute name"), AttributeNameKey::from(1))]),
        ..QueryNames::default()
    };
    let compiled = aggregated(Some("speed>5"));
    let left_out = unmet_rows_apart(&staging_of(None), &vehicle(), (&compiled, &names), &LeafTruths::from_vec(vec![true]), &writes());
    assert_statement_snapshot!(
        "left-out-a-filter-is-read-over-no-row-a-source-answered",
        left_out.expect("renders").expect("a statement")
    );
}
