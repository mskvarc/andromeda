//! The page of a selection ordered nearest its `orderFrom` reference first
//! (clause 4.23.1), sorted among the Entities within a horizon alone.
//!
//! The plain page measures every Entity of the selection and sorts them all.
//! A read of the nearest matches
//! ([`horizon_read`](crate::horizon_read::horizon_read)) bounds the distance
//! within which the page's window lies, and this page is the plain page with
//! one more condition: the Entity's `location` box meets the envelope of that
//! horizon around the reference. Its sort keys are the plain page's, ties by
//! the clause 4.23.2 value keys and then by `id`.
//!
//! # Invariant: the page is the plain page's
//!
//! Let the window need `need` rows (its offset and its limit) and the horizon
//! be `H` metres. The page's rows carry, beside the heads, whether the
//! distance of each lies within `H`, and the store takes the page as the
//! answer only when it holds `limit` rows and its last one is within `H`,
//! reading the plain page otherwise. When it does:
//!
//! 1. The narrowed set holds `need` matches measured at most `H`: the last
//!    row is the `need`-th of the narrowed set in the full order, which sorts
//!    the measured distance first with no distance last, so each row before
//!    it is measured at most `H` too. Every row of the narrowed set is a match
//!    of the whole filter, read in the same statement.
//! 2. So the selection holds `need` matches measured at most `H`, and each of
//!    its first `need` Entities in the full order is measured at most `H`:
//!    one measured farther, or not at all, sorts after all `need` of them.
//! 3. Each of those Entities passes the narrowing. A point of its `location`
//!    lies within `H` of a point of the reference on the sphere of the
//!    measure (`ST_DistanceSphere`'s, whose radius is at least the WGS 84
//!    semi-minor axis). The reference's point lies on one of the pieces its
//!    region within `H` is built around, and every point within `H` of a
//!    piece on that sphere lies in the envelope around it
//!    (`ReachRegion::near`), across the antimeridian and up to a pole alike.
//!    The Entity's point, on a great-circle edge, inside a polygon or a
//!    vertex, lies in its stored box, the geometry's great-circle reach
//!    widened by no less than the tolerance the envelope is padded by. The
//!    box and that envelope share the point.
//! 4. The narrowed set is a subset of the matches that holds the first `need`
//!    of them, sorted by the same keys, so its first `need` rows are those,
//!    and the window cut from it is the plain page's, ties at `H` included.
//!
//! The argument reads the page's own statement and the horizon's value
//! alone. How the horizon was found (the planar order of the index, which
//! does not wrap across the antimeridian and stretches near the poles, or a
//! read taken in another snapshot than the page) changes how many Entities
//! the page sorts, never which it returns. The `location` ordering measures
//! the hoisted default instance, whatever `datasetId` instances the
//! Entity holds, here as in the plain page.

use crate::{
    entity::PageAnswer,
    entity_conditions::{GeoFilter, QFilter},
    entity_page::{PageTotal, StepColumn, WITHIN_HORIZON_COLUMN, heads_over, page_column, sort_column},
    gated_page::PageSource,
    horizon_read::nearest_need,
    page_shape::CutPage,
    walk_streams::streamed_page,
};
use andromeda_ngsi_ld_query::{count_policy::CountPolicy, entity::compiled::CompiledEntityQuery, geo::read_through::ReadThrough, page_window::PageWindow};
use andromeda_postgresql_query::{
    entity_row_refs::EntityRowRefs,
    error::RenderError,
    geo_reference::{GeoReference, ReferenceReading},
    ordering::{
        nearest_location::{distance_within_horizon, location_within_horizon},
        ordering_reach::OrderingReach,
    },
};
use andromeda_postgresql_seaquery::statement_planning::StatementPlanning;
use sea_query::{Alias, Condition, SimpleExpr};

/// A page narrowed to a horizon: the condition the selection is narrowed by,
/// and whether a row the page holds lies within it.
pub(crate) struct NearestCut {
    /// The Entities whose `location` may lie within the horizon.
    within: Condition,
    /// Whether the distance the page sorts a head by lies within the
    /// horizon, read off the head statement's page.
    reached: SimpleExpr,
}

/// The narrowing of the page of `query` over `window` whose total `count`
/// asks for, when `reach` bounds it to a horizon and the page is one a read
/// of the nearest matches serves ([`nearest_need`]), its reference read as
/// `reading` says over the rows `rows` names; `None` otherwise, or for a
/// reference with no coordinates.
///
/// The first term measures the hoisted `location` before any other key, so
/// the page projects that distance as its first sort column.
pub(crate) fn nearest_cut(
    query: &CompiledEntityQuery,
    window: &PageWindow,
    count: CountPolicy,
    reach: OrderingReach,
    rows: &EntityRowRefs,
    reading: ReferenceReading,
) -> Option<NearestCut> {
    let horizon = match reach {
        OrderingReach::WithinHorizon(horizon) => horizon,
        OrderingReach::Whole => return None,
    };
    nearest_need(query, window, count)?;
    let origin = query.ordering.geometry.as_ref()?;
    let within = location_within_horizon(rows, &GeoReference::new(&origin.geometry, reading), horizon)?;
    Some(NearestCut {
        within,
        reached: distance_within_horizon(page_column(sort_column(0)), horizon),
    })
}

/// The plain page of `source` narrowed as `nearest` says, planned
/// `planning`, its heads carrying [`WITHIN_HORIZON_COLUMN`].
///
/// # Errors
///
/// Fails as rendering the plain page fails: a reference geometry with no EWKB
/// spelling, or a query-language rule a renderer decides first.
pub(crate) fn nearest_page<'q>(source: &PageSource<'_>, nearest: NearestCut, planning: StatementPlanning) -> Result<CutPage<'q>, RenderError> {
    let NearestCut { within, reached } = nearest;
    let condition = source.condition(QFilter::Whole, GeoFilter::Matched)?.add(within);
    let (page, read_order) = streamed_page(source, source.relations.clone(), condition, source.window, 0, PageTotal::Omitted)?;
    let mut select = heads_over(page, source.rows, CountPolicy::Omit, StepColumn::Unnamed);
    select.expr_as(reached, Alias::new(WITHIN_HORIZON_COLUMN));
    Ok(CutPage {
        select,
        read_order,
        planning,
        counted_on_page: CountPolicy::Omit,
        total_planning: StatementPlanning::Cached,
        total_candidates: None,
        whole: None,
        answer: PageAnswer::FinalWithinHorizon { rows: source.window.limit },
        read_through: ReadThrough::EveryMatch,
    })
}

#[cfg(test)]
mod tests {
    use crate::{
        entity::{EntityQuery, PageAnswer, build_query},
        geo_page_fixtures::{by_distance, filtered, head_order, names, reference_reading, sensors, sensors_and_gateways},
    };
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_ngsi_ld_geometry::distance_horizon::DistanceHorizon;
    use andromeda_ngsi_ld_query::{
        count_policy::CountPolicy,
        entity::compiled::CompiledEntityQuery,
        ordering::ordering_direction::OrderingDirection,
        page_window::PageWindow,
    };
    use andromeda_postgresql_query::{geo_reference::ReferenceReading, ordering::ordering_reach::OrderingReach};
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, statement_planning::StatementPlanning};
    use pretty_assertions::assert_eq;
    use sea_query::PostgresQueryBuilder;

    /// The reach of a horizon of `metres`.
    fn within(metres: f64) -> OrderingReach {
        OrderingReach::WithinHorizon(DistanceHorizon::try_from(metres).expect("a horizon"))
    }

    /// The page of 21 of `query`, its total as `count` asks, sorting what
    /// `reach` names.
    fn built(query: &CompiledEntityQuery, count: CountPolicy, reach: OrderingReach) -> EntityQuery {
        build_query(&ContextTarget::Live, query, &PageWindow::offset(21, 0), count, &names(), reach).expect("valid entity query")
    }

    /// The narrowed page sorts by the plain page's keys, so the two cut the
    /// same window from any set holding its rows.
    #[test]
    fn a_page_within_a_horizon_reads_its_near_region() {
        let query = by_distance(sensors(), OrderingDirection::DistAsc);
        let page = built(&query, CountPolicy::Omit, within(1234.5));
        assert_eq!(page.answer, PageAnswer::FinalWithinHorizon { rows: 21 });
        assert_eq!(page.planning, StatementPlanning::Cached);
        assert_eq!(reference_reading(&page.select), ReferenceReading::Inline);
        assert_eq!(
            head_order(&page.select),
            head_order(&built(&query, CountPolicy::Omit, OrderingReach::Whole).select)
        );
        assert_statement_snapshot!("nearest-page-a-page-within-a-horizon-reads-its-near-region", page.select);
    }

    /// Each stream of a type walk of two alternatives is read within the
    /// horizon up to the window's end, and their union merged.
    #[test]
    fn a_page_of_two_types_within_a_horizon_reads_each_stream_within_it() {
        let page = built(
            &by_distance(sensors_and_gateways(), OrderingDirection::DistAsc),
            CountPolicy::Omit,
            within(812.0),
        );
        assert_eq!(page.planning, StatementPlanning::BoundedStreams);
        assert_statement_snapshot!("nearest-page-a-page-of-two-types-within-a-horizon-reads-each-stream-within-it", page.select);
    }

    /// A horizon handed to a page no nearest read serves, farthest first,
    /// counted or cut by its keyed term, narrows nothing.
    #[test]
    fn a_horizon_on_a_farthest_first_counted_or_keyed_page_narrows_nothing() {
        let keyed = filtered(sensors(), "\"https://example.com/status\"==\"fail\"");
        let pages = [
            ("farthest first", by_distance(sensors(), OrderingDirection::DistDesc), CountPolicy::Omit),
            ("counted", by_distance(sensors(), OrderingDirection::DistAsc), CountPolicy::Emit),
            ("keyed", by_distance(keyed, OrderingDirection::DistAsc), CountPolicy::Omit),
        ];
        for (name, query, count) in pages {
            let narrowed = built(&query, count, within(812.0));
            let whole = built(&query, count, OrderingReach::Whole);
            assert_eq!(narrowed.answer, PageAnswer::Final, "{name}");
            assert_eq!(
                narrowed.select.to_string(PostgresQueryBuilder),
                whole.select.to_string(PostgresQueryBuilder),
                "{name}"
            );
        }
    }
}
