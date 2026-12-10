//! The page of a type selection under a projection that can leave an Entity
//! no member, cut behind the carrier coverage ([`CarrierCoverage`]).
//!
//! The statement holds two branches joined by `UNION ALL`, each cutting the
//! same window in the same order. The `covered` branch walks the selection as
//! a page without the projection walks it, joining no search row and testing
//! no Entity; the `tested` branch is the plain page, the projection tested on
//! every Entity it walks. Each gate is an uncorrelated read of the stored
//! coverage row, so a one-time filter: only the branch whose gate holds reads
//! anything. The `covered` branch runs only when every Entity the walk can
//! yield keeps a member, so it returns the rows the `tested` branch would, in
//! the same order. A page at offset 40 000 then walks the members' index alone,
//! as the page without the projection does, where the test costs 3 to 5 µs on
//! every member the offset skips.
//!
//! The page runs without parallel workers, since a `Gather` under the branch
//! whose gate fails still launches them, and on one generic plan per
//! connection: each branch takes one access path whatever is bound.

use crate::{
    carrier_coverage::CarrierCoverage,
    entity::PageAnswer,
    entity_conditions::{GeoFilter, QFilter, all_of, selection_conditions},
    entity_page::{PageTotal, ProjectedPage, StepColumn, heads_over},
    entity_relations::{Demand, EntityRelations},
    entity_total::CarryingRows,
    gated_page::PageSource,
    page_shape::CutPage,
    walk_streams::streamed_page,
};
use andromeda_ngsi_ld_query::{count_policy::CountPolicy, geo::read_through::ReadThrough};
use andromeda_postgresql_query::{error::RenderError, one_time_gate::wrapped};
use andromeda_postgresql_seaquery::statement_planning::StatementPlanning;
use sea_query::{UnionType, WithClause};

/// The page of `source` cut behind `coverage`, planned `planning`.
///
/// Its rows carry no total. A total counted on its own counts the whole
/// filter, the projection's test included, as the plain page's does.
///
/// # Errors
///
/// Fails as rendering the plain page fails: a query-language rule a renderer
/// decides first.
pub(crate) fn carrier_coverage_page<'q>(source: &PageSource<'_>, coverage: &CarrierCoverage, planning: StatementPlanning) -> Result<CutPage<'q>, RenderError> {
    let whole = source.condition(QFilter::Whole, GeoFilter::Matched)?;
    let selection = all_of(selection_conditions(source.query, source.names, source.rows, &source.relations.source));
    let walked = EntityRelations {
        source: source.relations.source.clone(),
        search: Demand::NotJoined,
    };
    let (covered, read_order) = streamed_page(source, walked, selection.add(CarrierCoverage::covered()), source.window, 0, PageTotal::Omitted)?;
    // clone: a total counted on its own reads the same whole filter
    let tested = whole.clone().add(CarrierCoverage::uncovered());
    let (tested, _) = streamed_page(source, source.relations.clone(), tested, source.window, 0, PageTotal::Omitted)?;
    let ProjectedPage { select: covered, order } = covered;
    let mut branches = wrapped(covered, "covered");
    branches
        .union(UnionType::All, wrapped(tested.select, "tested"))
        .with_cte(WithClause::new().cte(coverage.stored(source.schema, source.rows.standing())).to_owned());
    let page = ProjectedPage {
        select: branches.take(),
        order,
    };
    let (select, order) = heads_over(page, source.rows, CountPolicy::Omit, StepColumn::Unnamed);
    Ok(CutPage {
        select,
        order,
        read_order,
        planning,
        counted_on_page: CountPolicy::Omit,
        carrying: CarryingRows::Every,
        total_planning: StatementPlanning::Cached,
        total_candidates: None,
        whole: Some(whole),
        answer: PageAnswer::Final,
        read_through: ReadThrough::EveryMatch,
    })
}

#[cfg(test)]
mod tests {
    use crate::{
        carrier_coverage_fixtures::names,
        entity::{EntityQuery, build_query},
        geo_page_fixtures::iri,
    };
    use andromeda_context_space::{context_target::ContextTarget, snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
    use andromeda_ngsi_ld_query::{
        count_policy::CountPolicy,
        entity::compiled::CompiledEntityQuery,
        entity_constraint::EntityConstraint,
        entity_selection::EntitySelection,
        name_stage::Expanded,
        page_window::PageWindow,
        projection::{expanded_projection::ExpandedProjection, expanded_projection_term::ExpandedProjectionTerm, projected_members::ProjectedMembers},
        type_selection::TypeSelection,
    };
    use andromeda_postgresql_query::ordering::ordering_reach::OrderingReach;
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, statement_planning::StatementPlanning};
    use pretty_assertions::assert_eq;

    fn selector(entity_type: &str) -> EntityConstraint<Expanded> {
        EntityConstraint::builder()
            .type_selection(Some(TypeSelection::single(iri(entity_type).into())))
            .build()
    }

    /// The Entities of `types` under `pick=speed,status`.
    fn picked(types: &[&str]) -> CompiledEntityQuery {
        let projection = ExpandedProjection::builder()
            .pick(vec![
                ExpandedProjectionTerm::Attribute {
                    iri: iri("speed"),
                    linked: Vec::new(),
                },
                ExpandedProjectionTerm::Attribute {
                    iri: iri("status"),
                    linked: Vec::new(),
                },
            ])
            .build();
        let selection = EntitySelection::builder()
            .selectors(types.iter().map(|entity_type| selector(entity_type)).collect())
            .projected_members(ProjectedMembers::of(&projection))
            .build();
        CompiledEntityQuery::builder().selection(selection).build()
    }

    fn built(target: &ContextTarget, query: &CompiledEntityQuery, window: &PageWindow) -> EntityQuery {
        build_query(target, query, window, CountPolicy::Omit, &names(), OrderingReach::Whole).expect("valid entity query")
    }

    /// The page of the picked Vehicles over `window`, on the live branch.
    fn vehicles_page(window: &PageWindow) -> EntityQuery {
        built(&ContextTarget::Live, &picked(&["Vehicle"]), window)
    }

    /// The covered branch walks the Vehicles' memberships alone, the tested
    /// branch joins each search row and probes the picked instances, and both
    /// cut the first 100 in identifier order behind the one coverage row.
    #[test]
    fn a_pick_page_of_one_type_walks_the_members_untested_when_the_census_covers_them() {
        let page = vehicles_page(&PageWindow::offset(100, 0));
        assert_eq!(page.planning, StatementPlanning::GenericSerial);
        assert_statement_snapshot!(
            "carrier-coverage-page-a-pick-page-of-one-type-walks-the-members-untested-when-the-census-covers-them",
            page.select
        );
    }

    /// Clause 5.5.9: both branches skip the offset in the same order, so a
    /// deep page differs from the first in its window alone.
    #[test]
    fn a_deep_pick_page_cuts_both_branches_at_its_offset() {
        let page = vehicles_page(&PageWindow::offset(100, 40_000));
        assert_statement_snapshot!("carrier-coverage-page-a-deep-pick-page-cuts-both-branches-at-its-offset", page.select);
    }

    /// A selection of two types reads each type's stream in both branches, as
    /// the plain page does, and its coverage tests both types.
    #[test]
    fn a_pick_page_of_two_types_reads_each_stream_in_both_branches() {
        let page = built(&ContextTarget::Live, &picked(&["Vehicle", "Bus"]), &PageWindow::offset(100, 1_000));
        assert_eq!(page.planning, StatementPlanning::GenericSerial);
        assert_statement_snapshot!("carrier-coverage-page-a-pick-page-of-two-types-reads-each-stream-in-both-branches", page.select);
    }

    /// A Snapshot's page reads its own membership, search rows, instances,
    /// census and expiries.
    #[test]
    fn a_snapshot_page_reads_the_census_of_its_branch() {
        let key = SnapshotKey::try_from(5).expect("positive key");
        let target = ContextTarget::Snapshot(SnapshotTarget::published(key, "urn:ngsi-ld:Snapshot:s".parse().expect("valid snapshot uri")));
        let page = built(&target, &picked(&["Vehicle"]), &PageWindow::offset(100, 0));
        assert_statement_snapshot!("carrier-coverage-page-a-snapshot-page-reads-the-census-of-its-branch", page.select);
    }
}
