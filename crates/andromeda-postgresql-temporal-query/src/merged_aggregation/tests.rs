use crate::{
    alias::Ah,
    merged_aggregation::{build_merged_aggregation_query, set_filtered_apart, set_unmet_apart},
};
use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, identifier::Identifier, temporal_format::TemporalFormat, time_prop::TimeProp};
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
use andromeda_postgresql_query::{history_source::HistoryBranch, query_names::QueryNames};
use andromeda_postgresql_schema::temporal::AttributeHistory;
use andromeda_postgresql_seaquery::{assert_statement_snapshot, statement_snapshot::statement_snapshot};
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};
use sea_query::{Alias, Expr, ExprTrait, IntoIden, SimpleExpr};

fn vehicle() -> Identifier {
    "urn:ngsi-ld:Vehicle:1".parse().expect("a valid identifier")
}

/// Copies of the history of the vehicle, whose Relationships lead into the live
/// branch.
fn staging() -> HistoryBranch {
    HistoryBranch::recorded_in(Alias::new("pg_temp").into_iden()).linking_to(HistoryBranch::live_in(Alias::new("public").into_iden()))
}

/// The rows staged under another write than 7.
fn joined() -> SimpleExpr {
    Expr::col((Ah, AttributeHistory::WriteId)).ne(7)
}

/// The count of the default instances of an Entity `q` selects, from noon on.
fn counted(q: Option<&str>) -> CompiledTemporalQuery {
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
                .aggr_methods(vec![AggrMethod::TotalCount])
                .sys_attrs(SysAttrsInclusion::Strip)
                .build(),
        )
        .build()
}

/// `speed` is keyed 1, `brand` 2 and `parkedIn` 4.
fn names() -> QueryNames {
    QueryNames {
        attributes: ResolvedNames::from_pairs([("speed", 1), ("brand", 2), ("parkedIn", 4)].map(|(name, key)| {
            (
                format!("https://example.com/{name}").parse().expect("an attribute name"),
                AttributeNameKey::from(key),
            )
        })),
        ..QueryNames::default()
    }
}

/// The rows the filters leave out of a part narrowed on its own are read over
/// the copies alone. One of a dataset the request does not name stays whatever it
/// holds, since a version answered of a named dataset is settled by it.
#[test]
fn the_rows_a_filter_leaves_out_are_set_apart() {
    let apart = |q| set_filtered_apart(&staging(), &vehicle(), &counted(q), &names(), joined(), Expr::val(7)).expect("renders");
    assert_statement_snapshot!(
        "merged-aggregation-the-rows-a-filter-leaves-out-are-set-apart",
        apart(Some("speed==1|brand==\"x\"")).expect("a statement")
    );
    assert!(apart(None).is_none());
    assert!(apart(Some("neverRecorded==1")).is_none());
}

/// A request that names no dataset has none apart from the filters.
#[test]
fn the_filters_alone_set_rows_of_every_dataset_apart() {
    let mut of_every_dataset = counted(Some("speed==1"));
    of_every_dataset.instances.dataset_id_filter.clear();
    let apart = set_filtered_apart(&staging(), &vehicle(), &of_every_dataset, &names(), joined(), Expr::val(7)).expect("renders");
    assert_statement_snapshot!(
        "merged-aggregation-the-filters-alone-set-rows-of-every-dataset-apart",
        apart.expect("a statement")
    );
}

/// The copies hold none of the Entities a Relationship names, so a filter
/// follows it into the branch they were made of.
#[test]
fn a_filter_follows_a_relationship_out_of_the_copies() {
    let left_out = set_filtered_apart(
        &staging(),
        &vehicle(),
        &counted(Some("parkedIn{brand}==\"x\"")),
        &names(),
        joined(),
        Expr::val(7),
    );
    assert_statement_snapshot!(
        "merged-aggregation-a-filter-follows-a-relationship-out-of-the-copies",
        left_out.expect("renders").expect("a statement")
    );
}

/// Clause 5.7.4.4 applies the filters of a split query once the parts are
/// aggregated. Whether a leaf holds over the merged Entity is known by then, so a
/// row is probed by the leaves that read its own Attribute, and the other
/// Attribute is not searched again.
#[test]
fn a_row_of_a_merged_entity_is_tested_by_the_leaves_of_its_own_attribute() {
    let unmet = |q, truths: &[bool]| {
        set_unmet_apart(
            &staging(),
            &vehicle(),
            (&counted(q), &names()),
            &LeafTruths::from_vec(truths.to_vec()),
            joined(),
            Expr::val(7),
        )
        .expect("renders")
    };
    assert_statement_snapshot!(
        "merged-aggregation-a-row-of-a-merged-entity-is-tested-by-the-leaves-of-its-own-attribute",
        unmet(Some("speed==1|brand==\"x\""), &[true, false]).expect("a statement")
    );
    assert!(unmet(None, &[]).is_none());
}

/// What a Relationship links to may be held elsewhere, so no statement tells
/// whether an instance of one a filter follows meets it, by whatever leaf.
#[test]
fn a_relationship_a_filter_follows_is_left_to_the_reader() {
    let unmet = |q| {
        set_unmet_apart(
            &staging(),
            &vehicle(),
            (&counted(Some(q)), &names()),
            &LeafTruths::none(2),
            joined(),
            Expr::val(7),
        )
        .expect("renders")
    };
    assert!(unmet("parkedIn==\"urn:x:1\"|parkedIn{brand}==\"x\"").is_none());
    assert_statement_snapshot!(
        "merged-aggregation-a-relationship-a-filter-follows-is-left-to-the-reader",
        unmet("speed==1|parkedIn{brand}==\"x\"").expect("a statement")
    );
}

/// The rows the filters leave out are apart by the time the rest is
/// aggregated, so the statement reads no filter.
#[test]
fn the_filters_are_not_read_again_over_the_rows_that_are_left() {
    let aggregated = |q| build_merged_aggregation_query(&staging(), &vehicle(), &counted(q), &names(), joined());
    assert_statement_snapshot!(
        "merged-aggregation-the-filters-are-not-read-again-over-the-rows-that-are-left",
        aggregated(Some("speed==1"))
    );
    pretty_assertions::assert_eq!(statement_snapshot(&aggregated(Some("speed==1"))), statement_snapshot(&aggregated(None)));
}
