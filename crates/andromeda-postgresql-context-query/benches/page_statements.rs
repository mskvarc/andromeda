//! How long the keyed page statements of three GTFS and Vehicle queries take
//! to build and to render.
//!
//! Each query reads a page of a hundred Entities of one type through a keyed
//! `q`: the stop times of one trip, the stop times of one stop within an hour,
//! and the moving Vehicles above a speed. Building runs the page's whole
//! assembly from the compiled query, and rendering produces the driver query
//! the store sends, its text and every bound argument, without a connection.

use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    entity_type_iri::EntityTypeIri,
    entity_type_name::EntityTypeName,
    reference::NgsiLdReferenceError,
};
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    entity::compiled::CompiledEntityQuery,
    entity_constraint::EntityConstraint,
    entity_selection::EntitySelection,
    filter::{Filter, compiled_filter::CompiledFilter, filter_error::FilterError, language_matching::LanguageMatching},
    name_stage::Written,
    namespace_expander::EXAMPLE_NAMESPACE,
    page_window::PageWindow,
    query_error::QueryError,
    type_selection::TypeSelection,
};
use andromeda_postgresql_context_query::entity::build_query;
use andromeda_postgresql_query::{error::RenderError, ordering::ordering_reach::OrderingReach, query_names::QueryNames};
use andromeda_postgresql_seaquery::{statement::Statement, statement_planning::StatementPlanning};
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey, resolved_names::ResolvedNames};
use criterion::Criterion;
use iri_rs::{IriBuf, iri};
use std::hint::black_box;

/// The name the benchmark reports a page under.
#[derive(Clone, Copy, Debug, strum::Display)]
#[strum(serialize_all = "kebab-case")]
enum PageName {
    /// The stop times of one trip.
    Trip,
    /// The stop times of one stop within an hour.
    StopWindow,
    /// The moving Vehicles above a speed.
    Vehicle,
}

/// One keyed page the benchmark builds and renders.
struct Page {
    /// The name the benchmark reports it under.
    name: PageName,
    /// The expanded type the page selects.
    entity_type: EntityTypeIri,
    /// The page's `q`, its names written as full IRIs.
    q: &'static str,
}

/// Why the benchmark could not be set up.
#[derive(Debug, thiserror::Error)]
enum SetupError {
    /// An attribute or type name of the dictionary is not a valid name.
    #[error("a dictionary name is invalid")]
    Name(#[from] NgsiLdReferenceError),
    /// A `q` does not parse.
    #[error("a q does not parse")]
    Filter(#[from] FilterError),
    /// A `q` does not expand.
    #[error("a q does not expand")]
    Expansion(#[from] QueryError),
    /// A page statement cannot be rendered.
    #[error("a page statement cannot be rendered")]
    Render(#[from] RenderError),
    /// A page is not planned once per connection, so it is not the page the
    /// benchmark measures.
    #[error("the {0} page is not planned once per connection")]
    Planning(PageName),
}

/// The three pages: the stop times of one trip, of one stop within an hour,
/// and the moving Vehicles above a speed.
fn pages() -> [Page; 3] {
    [
        Page {
            name: PageName::Trip,
            entity_type: EntityTypeIri::from(IriBuf::from(iri!("https://example.com/GtfsStopTime"))),
            q: "\"https://example.com/hasTrip\"==\"urn:ngsi-ld:GtfsTrip:36010_01_17_18983\"",
        },
        Page {
            name: PageName::StopWindow,
            entity_type: EntityTypeIri::from(IriBuf::from(iri!("https://example.com/GtfsStopTime"))),
            q: "\"https://example.com/hasStop\"==\"urn:ngsi-ld:GtfsStop:000000055300004\";\"https://example.com/departureTime\">=\"07:00:00\";\"https://example.com/departureTime\"<\"08:00:00\"",
        },
        Page {
            name: PageName::Vehicle,
            entity_type: EntityTypeIri::from(IriBuf::from(iri!("https://example.com/Vehicle"))),
            q: "\"https://example.com/speed\">107;\"https://example.com/status\"==\"moving\"",
        },
    ]
}

/// The dictionary keys of every name the pages read.
fn names() -> Result<QueryNames, SetupError> {
    let attributes = [("hasTrip", 14), ("status", 15), ("speed", 16), ("hasStop", 17), ("departureTime", 18)]
        .into_iter()
        .map(|(name, key)| Ok((format!("https://example.com/{name}").parse::<AttributeName>()?, AttributeNameKey::from(key))))
        .collect::<Result<Vec<_>, NgsiLdReferenceError>>()?;
    let types = [("GtfsStopTime", 3), ("Vehicle", 4)]
        .into_iter()
        .map(|(name, key)| Ok((format!("https://example.com/{name}").parse::<EntityTypeName>()?, EntityTypeNameKey::from(key))))
        .collect::<Result<Vec<_>, NgsiLdReferenceError>>()?;
    Ok(QueryNames {
        attributes: ResolvedNames::from_pairs(attributes),
        types: ResolvedNames::from_pairs(types),
        ..QueryNames::default()
    })
}

/// The compiled query selecting `entity_type` filtered by `q`.
fn query(entity_type: EntityTypeIri, q: &str) -> Result<CompiledEntityQuery, SetupError> {
    let mut query = CompiledEntityQuery::builder().selection(EntitySelection::builder().build()).build();
    query.selection.q = Some(CompiledFilter::new(
        EXAMPLE_NAMESPACE.expanded(q.parse::<Filter<Written>>()?)?,
        LanguageMatching::TagEquality,
    ));
    query.selection.selectors = vec![EntityConstraint::builder().type_selection(Some(TypeSelection::single(entity_type))).build()];
    Ok(query)
}

/// Run every benchmark, or fail with the reason the fixture cannot be built.
fn main() -> Result<(), SetupError> {
    let names = names()?;
    let window = PageWindow::offset(101, 0);
    let mut criterion = Criterion::default().configure_from_args();
    let mut group = criterion.benchmark_group("keyed-page-statements");
    for Page { name, entity_type, q } in pages() {
        let query = query(entity_type, q)?;
        let built = build_query(&ContextTarget::Live, &query, &window, CountPolicy::Omit, &names, OrderingReach::Whole)?;
        if built.planning != StatementPlanning::GenericGatedBranches {
            return Err(SetupError::Planning(name));
        }
        group.bench_function(format!("{name}/build"), |bencher| {
            bencher.iter(|| {
                build_query(
                    &ContextTarget::Live,
                    black_box(&query),
                    &window,
                    CountPolicy::Omit,
                    &names,
                    OrderingReach::Whole,
                )
            });
        });
        group.bench_function(format!("{name}/render"), |bencher| {
            bencher.iter(|| black_box(&built.select).to_query());
        });
    }
    group.finish();
    criterion.final_summary();
    Ok(())
}
