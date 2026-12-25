//! The plain page: one statement over the selection under the query's whole
//! filter, ordered and windowed, the plan left to the planner.

use crate::{
    count_walk::CountWalk,
    entity::PageAnswer,
    entity_conditions::{Filtering, GeoFilter, QFilter, entity_conditions},
    entity_page::{PageTotal, StepColumn, heads_over},
    entity_relations::{EntityRelations, StreamCount},
    entity_total::{CarryingRows, TotalSource, selection_count},
    gated_page::PageSource,
    page_shape::{CutPage, carried_on_rows},
    passed_over_planning::passed_over_planning,
    walk_streams::streamed_page,
};
use andromeda_ngsi_ld_query::{count_policy::CountPolicy, entity_selection::EntitySelection, geo::read_through::ReadThrough};
use andromeda_postgresql_query::error::RenderError;
use andromeda_postgresql_seaquery::statement_planning::StatementPlanning;
use sea_query::Condition;

/// How the plain page of `selection` over `relations` is planned before its
/// geo-query is weighed
/// ([`geo_target_planning`](crate::geo_target_planning::geo_target_planning)):
/// any plan the plan cache chooses, run without parallel workers over the
/// several streams of a type walk ([`StatementPlanning::BoundedStreams`]),
/// and with its bound values where its `q` passes over linked entities
/// ([`passed_over_planning`]).
pub(crate) fn plain_planning(selection: &EntitySelection, relations: &EntityRelations) -> StatementPlanning {
    let planning = match relations.stream_count() {
        StreamCount::One => StatementPlanning::Cached,
        StreamCount::Several => StatementPlanning::BoundedStreams,
    };
    passed_over_planning(planning, selection)
}

/// The plain page of `source` under the query's whole filter, planned
/// `planning`, its rows carrying the total `count` asks for as
/// [`carried_on_rows`] says.
///
/// A page over the several streams of a type walk that no filter narrows
/// carries none: it runs without parallel workers
/// ([`StatementPlanning::BoundedStreams`]), and its total counts every member
/// of the types, which a statement of its own counts with them. Among the
/// 757 134 members of two GTFS types the page of one takes 92 to 94 ms
/// carrying its count, and 41 ms with the count on its own.
///
/// # Errors
///
/// Fails as rendering the page's filter or ordering fails: a reference
/// geometry with no EWKB spelling, or a query-language rule a renderer
/// decides first.
pub(crate) fn plain_page<'q>(source: &PageSource<'_>, count: CountPolicy, planning: StatementPlanning) -> Result<CutPage<'q>, RenderError> {
    let conditions = entity_conditions(
        source.query,
        source.names,
        source.rows,
        &source.relations.source,
        QFilter::Whole,
        GeoFilter::Matched,
        source.reading,
    )?;
    let filtering = conditions.filtering();
    let condition = conditions.whole();
    let counted_on_page = match (source.relations.stream_count(), filtering) {
        (StreamCount::Several, Filtering::Unfiltered) => CountPolicy::Omit,
        (StreamCount::One, Filtering::Unfiltered | Filtering::Filtered) | (StreamCount::Several, Filtering::Filtered) => carried_on_rows(count, source.window),
    };
    let total = plain_total(source, &condition, filtering, counted_on_page);
    let carried = total.carried();
    // clone: the total counts the matches under the filter the page reads
    let (page, read_order) = streamed_page(source, source.relations.clone(), condition.clone(), source.window, 0, total)?;
    let (select, order) = heads_over(page, source.rows, carried, StepColumn::Unnamed);
    Ok(CutPage {
        select,
        order,
        read_order,
        planning,
        counted_on_page,
        carrying: CarryingRows::Every,
        total_planning: StatementPlanning::Cached,
        total_candidates: None,
        whole: Some(condition),
        answer: PageAnswer::Final,
        read_through: ReadThrough::EveryMatch,
    })
}

/// What the rows of the plain page of `source`, filtered by `condition`,
/// carry as its total when `counted_on_page` says they carry one.
///
/// A selection no filter narrows is counted on its own, once, beside the
/// page, which then reads no more of it than its window. The census counts a
/// selection by one type alone without reading its members at all. The
/// window would buffer every member before the page's first row: over the
/// 719 663 stop times of a GTFS feed it spills a 44.9 MB tuplestore and takes
/// 225 to 280 ms, where counting the members alone takes 35 ms. A filtered
/// selection keeps the window, which buffers only the matches: counted apart,
/// its filters would be tested on every Entity once for the count and again
/// for the page wherever the matches are sparse.
fn plain_total(source: &PageSource<'_>, condition: &Condition, filtering: Filtering, counted_on_page: CountPolicy) -> PageTotal {
    match (counted_on_page, filtering) {
        (CountPolicy::Omit, Filtering::Unfiltered | Filtering::Filtered) => PageTotal::Omitted,
        (CountPolicy::Emit, Filtering::Filtered) => PageTotal::Windowed,
        (CountPolicy::Emit, Filtering::Unfiltered) => {
            let total_source = TotalSource {
                query: source.query,
                names: source.names,
                rows: source.rows,
                schema: source.schema,
                filtered: &source.relations.source,
                reading: source.reading,
            };
            let relations = EntityRelations::for_count(source.query, &source.names.types, source.schema);
            let walk = CountWalk::plain(&total_source, relations, condition.clone());
            PageTotal::Counted(Box::new(selection_count(&total_source, walk)))
        }
    }
}
