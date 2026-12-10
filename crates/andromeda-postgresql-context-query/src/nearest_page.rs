//! The page of a selection ordered nearest its `orderFrom` reference first
//! (clause 4.23.1), sorted among the Entities within a horizon alone.
//!
//! The plain page measures every Entity of the selection and sorts them all.
//! A read of the nearest matches
//! ([`horizon_read`](crate::horizon_read::horizon_read)) bounds the distance
//! within which the page's window lies, and this page is the plain page with
//! one more condition: the Entity's `location` box meets the envelope of that
//! horizon around the reference, tested on the location row the page joins
//! for its first sort key, beside the selection's types on that row's copy of
//! them. Its sort keys are the plain page's, ties by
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
//!    box and that envelope share the point. As a match, the Entity carries
//!    the types one selector admits (clause 4.17 has no negation), so the
//!    copy of its types on the same location row passes the type test.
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
//!
//! # The geo-query's default arm reads within the horizon
//!
//! A geo-query on `location` filters the page by a semi-join over two arms,
//! the hoisted default instances and the instances carrying a `datasetId`
//! (clause 5.7.2.4). The hoisted arm reads the default instances through
//! their spatial index within the horizon alone. Where the `orderFrom`
//! reference is one point, and the geo-query's reach and the envelope each
//! take one rectangle and the two meet, it tests the lens where the regions
//! themselves meet, cut into cells
//! (`ReachRegion::within_horizon`), and every instance that meets the
//! geo-query and has a point within `H` has a box meeting one of its
//! rectangles. Elsewhere it tests the envelope beside the reach, on the same
//! box of the same search row, so it reads the default instances in the
//! intersection of the two however many match the geo-query beyond the
//! envelope. Of those it keeps the ones the page's own distance expression
//! measures within `H` plus a millimetre (`MEASURE_SLACK_METRES`), before the
//! relation runs and before any Entity is looked up: a geo-query centred away
//! from the reference fills the envelope's corners with instances that meet
//! it and lie beyond `H`. The arm's measure is an evaluation of its own, which
//! may round one nanometre step away from the page's sort key on the same
//! instance, and the millimetre covers that. The `datasetId` arm reads as on
//! the plain page.
//!
//! The narrowed set is then the matches whose hoisted box meets the envelope
//! and that match through a `datasetId` instance or through a default
//! instance the arm reads and measures within `H` plus the slack. Every row of
//! it is a match read in the same statement, so step 1 holds. In step 3 each
//! of the first `need` Entities is sorted at most `H` on its hoisted default
//! instance, which the hoisted arm measures with the same expression to
//! within the slack and whose box passes the arm's box test whenever the
//! instance meets the geo-query, so it matches through that instance within
//! the arm or through a `datasetId` instance, and stays in the narrowed set,
//! an Entity matching through a `datasetId` instance alone included. Steps 2
//! and 4 read nothing more.
//!
//! # A page whose semi-join reads the lens is planned with its values
//!
//! A plan made without the bound values prices each box test at a couple of
//! rows, the lens's rectangles and the page's own envelope alike. Among
//! 20 000 Vehicles over a 15 km square, for a 2 km circle 9.5 km from the
//! reference and a horizon of 8.2 km, such a plan reads the 13 800 Entities
//! within the envelope as the inner side of a nested loop that filters each
//! against the semi-join's matches, 54 830 buffers, where the plan made with
//! the values reads 2 349. The lens's
//! rectangles change with each request, and its statement's text with them,
//! so a plan the plan cache kept would serve few requests anyway. A page whose
//! semi-join reads the lens is therefore planned with its bound values on
//! every execution.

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
        horizon_envelope::{HorizonBoxes, HorizonEnvelope},
        nearest_location::{distance_within_horizon, location_within_horizon},
        order_geography::joined_location_row,
        ordering_reach::OrderingReach,
    },
    query_names::QueryNames,
    selected_types::SelectedTypes,
};
use andromeda_postgresql_seaquery::statement_planning::StatementPlanning;
use sea_query::{Alias, Condition, SimpleExpr};

/// A page narrowed to a horizon: the condition the selection is narrowed by,
/// the envelope it tests, and whether a row the page holds lies within it.
pub(crate) struct NearestCut<'q> {
    /// The Entities of the selection's types whose `location` may lie within
    /// the horizon, tested on the location row the first sort key joins.
    within: Condition,
    /// The envelope of the horizon around the `orderFrom` reference, which
    /// `within` tests on the hoisted `location` box.
    envelope: HorizonEnvelope<'q>,
    /// Whether the distance the page sorts a head by lies within the
    /// horizon, read off the head statement's page.
    reached: SimpleExpr,
    /// How the semi-join of a geo-query on `location` reads its hoisted
    /// default instances within the envelope, `None` without such a
    /// geo-query.
    boxes: Option<HorizonBoxes>,
}

impl NearestCut<'_> {
    /// How the page is planned, `plain` being how the plain page over the same
    /// streams is: where its semi-join reads the lens, a page the plan cache
    /// would plan is planned with its bound values on every execution, and
    /// reads the reference as such a page does ([`ReferenceReading::under`]),
    /// spelled into every test; as `plain` otherwise.
    pub(crate) const fn planning(&self, plain: StatementPlanning) -> StatementPlanning {
        match (self.boxes, plain) {
            (Some(HorizonBoxes::Lens), StatementPlanning::Cached) => StatementPlanning::BoundValues,
            (
                Some(HorizonBoxes::Lens),
                StatementPlanning::BoundValues
                | StatementPlanning::GatedBranches
                | StatementPlanning::GenericSerial
                | StatementPlanning::BoundedStreams
                | StatementPlanning::Generic,
            )
            | (
                Some(HorizonBoxes::EnvelopeBesideReach) | None,
                StatementPlanning::Cached
                | StatementPlanning::BoundValues
                | StatementPlanning::GatedBranches
                | StatementPlanning::GenericSerial
                | StatementPlanning::BoundedStreams
                | StatementPlanning::Generic,
            ) => plain,
        }
    }
}

/// The narrowing of the page of `query` over `window` whose total `count`
/// asks for, when `reach` bounds it to a horizon and the page is one a read
/// of the nearest matches serves ([`nearest_need`]), its reference read as
/// `reading` says over the rows `rows` names, its types resolved by `names`;
/// `None` otherwise, or for a reference with no coordinates.
///
/// The first term measures the hoisted `location` before any other key, so
/// the page projects that distance as its first sort column, and joins the
/// location row the narrowing tests. The narrowing also tests the types the
/// selection admits on that row's copy of them ([`SelectedTypes`]).
pub(crate) fn nearest_cut<'q>(
    query: &'q CompiledEntityQuery,
    names: &QueryNames,
    window: &PageWindow,
    count: CountPolicy,
    reach: OrderingReach,
    rows: &EntityRowRefs,
    reading: ReferenceReading,
) -> Option<NearestCut<'q>> {
    let horizon = match reach {
        OrderingReach::WithinHorizon(horizon) => horizon,
        OrderingReach::Whole => return None,
    };
    nearest_need(query, window, count)?;
    let origin = query.ordering.geometry.as_ref()?;
    let envelope = HorizonEnvelope::new(GeoReference::new(&origin.geometry, reading), horizon);
    let within = location_within_horizon(
        &joined_location_row(rows, 0),
        &envelope,
        SelectedTypes::of(&query.selection, &names.types).as_ref(),
    )?;
    let boxes = query.selection.location_geo().map(|geo| envelope.boxes(&geo.georel, geo.geometry()));
    Some(NearestCut {
        within,
        envelope,
        reached: distance_within_horizon(page_column(sort_column(0)), horizon),
        boxes,
    })
}

/// The plain page of `source` narrowed as `nearest` says, its geo-query's
/// hoisted default instances read within the same envelope and horizon, planned
/// `planning`, its heads carrying [`WITHIN_HORIZON_COLUMN`].
///
/// # Errors
///
/// Fails as rendering the plain page fails: a reference geometry with no EWKB
/// spelling, or a query-language rule a renderer decides first.
pub(crate) fn nearest_page<'q>(source: &PageSource<'_>, nearest: NearestCut<'_>, planning: StatementPlanning) -> Result<CutPage<'q>, RenderError> {
    let NearestCut { within, envelope, reached, .. } = nearest;
    let condition = source.condition(QFilter::Whole, GeoFilter::MatchedWithin(envelope))?.add(within);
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
        geo_page_fixtures::{
            by_distance,
            filtered,
            head_order,
            names,
            reference_reading,
            sensors,
            sensors_and_gateways,
            sensors_near_point,
            sensors_near_the_reference,
        },
    };
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_ngsi_ld_geometry::{distance_horizon::DistanceHorizon, reach_region::ReachRegion};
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
    /// same window from any set holding its rows. With no geo-query nothing
    /// measures the horizon but the page's own key.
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

    /// The semi-join of a `near` query tests the horizon's envelope on the
    /// box of each hoisted default instance it reads, beside the circle's
    /// reach, and on the page's own search row: one more envelope in each
    /// place than the plain page tests. The semi-join alone also measures
    /// each instance it reads within the horizon, the one distance the plain
    /// page does not take.
    #[test]
    fn a_near_page_within_a_horizon_reads_the_circle_within_its_envelope() {
        let query = by_distance(sensors_near_point(), OrderingDirection::DistAsc);
        let page = built(&query, CountPolicy::Omit, within(812.0));
        let whole = built(&query, CountPolicy::Omit, OrderingReach::Whole);
        let calls = |page: &EntityQuery, function: &str| page.select.to_string(PostgresQueryBuilder).matches(function).count();
        assert_eq!(page.answer, PageAnswer::FinalWithinHorizon { rows: 21 });
        assert_eq!(page.planning, StatementPlanning::Cached);
        assert_eq!(calls(&page, "ST_MakeEnvelope("), calls(&whole, "ST_MakeEnvelope(") + 2);
        assert_eq!(calls(&page, "ST_DistanceSphere("), calls(&whole, "ST_DistanceSphere(") + 1);
        assert_statement_snapshot!("nearest-page-a-near-page-within-a-horizon-reads-the-circle-within-its-envelope", page.select);
    }

    /// A 2 km circle 7 km east of the reference meets the envelope of a
    /// 5.4 km horizon in a band across the circle, so the semi-join reads its
    /// hoisted default instances in one disjunction of the lens's rectangles,
    /// padded to a power of two, in place of the circle's box and the
    /// envelope, and still measures each within the horizon. The page is
    /// planned with its values on every execution.
    #[test]
    fn a_near_page_whose_circle_meets_the_horizon_reads_the_lens() {
        let query = by_distance(sensors_near_the_reference(), OrderingDirection::DistAsc);
        let page = built(&query, CountPolicy::Omit, within(5_400.0));
        let whole = built(&query, CountPolicy::Omit, OrderingReach::Whole);
        let geo = query.selection.geo.as_ref().expect("a geo-query");
        let origin = query.ordering.geometry.as_ref().expect("an orderFrom reference");
        let lens = ReachRegion::within_horizon(
            &geo.georel,
            &geo.geometry().planar(),
            &origin.geometry.planar(),
            DistanceHorizon::try_from(5_400.0).expect("a horizon"),
        )
        .expect("a lens");
        let tested = lens.rects().expect("a bounded region").len().next_power_of_two();
        let calls = |page: &EntityQuery, function: &str| page.select.to_string(PostgresQueryBuilder).matches(function).count();
        assert_eq!(page.answer, PageAnswer::FinalWithinHorizon { rows: 21 });
        assert_eq!((page.planning, whole.planning), (StatementPlanning::BoundValues, StatementPlanning::Cached));
        assert_eq!(reference_reading(&page.select), ReferenceReading::Inline);
        assert_eq!(calls(&page, "ST_MakeEnvelope("), calls(&whole, "ST_MakeEnvelope(") + tested);
        assert_eq!(calls(&page, "ST_DistanceSphere("), calls(&whole, "ST_DistanceSphere(") + 1);
        assert_statement_snapshot!("nearest-page-a-near-page-whose-circle-meets-the-horizon-reads-the-lens", page.select);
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

    /// A geo-query narrows the selection of two types to one stream, so the
    /// page of two types whose semi-join reads the lens is planned with its
    /// values on every execution as the page of one type is.
    #[test]
    fn a_page_of_two_types_whose_circle_meets_the_horizon_is_planned_with_its_values() {
        let mut query = by_distance(sensors_and_gateways(), OrderingDirection::DistAsc);
        query.selection.geo = sensors_near_the_reference().selection.geo;
        let page = built(&query, CountPolicy::Omit, within(5_400.0));
        assert_eq!(page.planning, StatementPlanning::BoundValues);
        assert_statement_snapshot!(
            "nearest-page-a-page-of-two-types-whose-circle-meets-the-horizon-is-planned-with-its-values",
            page.select
        );
    }

    /// The horizon and the types are tested on the location row the distance
    /// term joins, so each stream reads a candidate's location row once.
    #[test]
    fn a_page_within_a_horizon_reads_each_candidates_location_row_once() {
        let reads = |query: CompiledEntityQuery| {
            built(&by_distance(query, OrderingDirection::DistAsc), CountPolicy::Omit, within(812.0))
                .select
                .to_string(PostgresQueryBuilder)
                .matches("\"entity_location\"")
                .count()
        };
        assert_eq!((reads(sensors()), reads(sensors_and_gateways())), (1, 2));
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
