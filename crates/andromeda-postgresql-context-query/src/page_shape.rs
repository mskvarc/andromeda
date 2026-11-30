//! How the page of an entity query is cut from its selection: one plain
//! statement the planner plans, or a gated page whose index the query's
//! terms give it.

use crate::{
    carrier_page::{carrier_page, carriers},
    entity::PageAnswer,
    entity_conditions::{Filtering, GeoFilter, QFilter, entity_conditions},
    entity_page::{PageTotal, StepColumn, heads_over},
    entity_relations::{EntityRelations, StreamCount},
    entity_total::{TotalCandidates, TotalSource, selection_count},
    gated_page::{GatedColumns, PageSource},
    geo_page::{GeoCandidates, candidates_of, geo_candidates, geo_page},
    id_pattern_page::{PatternMatches, id_pattern_page, pattern_matches},
    indexed_geo_page::{IndexedGeoCandidates, indexed_geo_candidates, indexed_geo_page},
    keyed_page::{KeyedReads, keyed_page, page_bound, walked_value_order},
    value_walk_page::{ValueWalkOrder, value_walk_order, value_walk_page},
    walk_streams::streamed_page,
};
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    entity::compiled::CompiledEntityQuery,
    page_window::{PageStart, PageWindow},
    read_order::ReadOrder,
};
use andromeda_postgresql_query::{entity_row_refs::EntityRowRefs, error::RenderError, q_predicate::keyed_term::keyed_candidates, query_names::QueryNames};
use andromeda_postgresql_seaquery::statement_planning::StatementPlanning;
use sea_query::{Condition, DynIden, SelectStatement};

/// How a page is cut from its selection.
pub(crate) enum PageShape<'q> {
    /// One statement over the selection, ordered and windowed, the plan left
    /// to the planner.
    Plain,
    /// The gated page of a `q` whose conjuncts an index answers, read in the
    /// order listed after the box hits of a geo-query beside them.
    Keyed(KeyedReads<'q>),
    /// The gated page of a selection filtered by a geo-query, the statement
    /// reading the box hits of the selection's types.
    Geo(GeoCandidates<'q>),
    /// The page of a selection filtered by a geo-query whose candidates an
    /// in-memory index named, the statement walking them in page order.
    IndexedGeo(IndexedGeoCandidates<'q>),
    /// The gated page of a selection by `attrs` alone, the statement reading
    /// the Entities that carry one of the Attributes.
    Carriers(SelectStatement),
    /// The gated page of a selection ordered by one Attribute, walked in the
    /// order of its value index while every instance of it holds a number, or
    /// while every instance holds a `DateTime`.
    ValueWalk(ValueWalkOrder),
    /// The gated page of a type selection filtered by an unanchored
    /// `idPattern` alone, the statement reading the pattern's trigram matches.
    IdPattern(PatternMatches<'q>),
}

/// A page cut from its selection, and what its total reads.
pub(crate) struct CutPage<'q> {
    /// The statement selecting the heads of the page's Entities.
    pub(crate) select: SelectStatement,
    /// The order the page's rows come back in.
    pub(crate) read_order: ReadOrder,
    /// How PostgreSQL may plan and run `select`.
    pub(crate) planning: StatementPlanning,
    /// Whether the page's rows carry the total the query asks for.
    pub(crate) counted_on_page: CountPolicy,
    /// How PostgreSQL may plan the statement the total runs.
    pub(crate) total_planning: StatementPlanning,
    /// The candidates the total reads its matches from, `None` when it
    /// counts the selection under the whole filter. A page with candidates
    /// names on its rows the gated step that answered it.
    pub(crate) total_candidates: Option<TotalCandidates<'q>>,
    /// The query's whole filter, which the plain page reads and its total
    /// counts under; `None` for a gated page and a value walk page alike,
    /// whose total compiles the filter itself when it counts one.
    pub(crate) whole: Option<Condition>,
    /// Whether the rows `select` reads are the page.
    pub(crate) answer: PageAnswer,
}

impl<'q> PageShape<'q> {
    /// How the page of `query` over `window` is cut when `count` asks for its
    /// total: gated when a term of `q`, a geo-query, the request's `attrs`, an
    /// ordering a value walk serves or an unanchored `idPattern` gives the
    /// page an index to read, plain otherwise. A geo page whose candidates an
    /// in-memory index named walks them instead of reading its own.
    ///
    /// A keyed page's bounded walks visit the selection in the order of the
    /// ordered Attribute's value index as [`walked_value_order`] decides, and
    /// in page order otherwise.
    ///
    /// # Errors
    ///
    /// Fails as rendering the box hits of a geo-query fails: a reference
    /// geometry with no EWKB spelling, or `georel=near` naming no distance.
    pub(crate) fn of(
        query: &'q CompiledEntityQuery,
        names: &QueryNames,
        window: &PageWindow,
        count: CountPolicy,
        relations: &EntityRelations,
        rows: &EntityRowRefs,
        schema: Option<&DynIden>,
    ) -> Result<PageShape<'q>, RenderError> {
        let keyed = query
            .selection
            .q
            .as_ref()
            .map(|q| (q, keyed_candidates(q.reading(), rows, names, page_bound)))
            .filter(|(_, keyed)| !keyed.is_empty());
        if let Some((q, terms)) = keyed {
            return Ok(PageShape::Keyed(KeyedReads {
                q,
                terms,
                geo: candidates_of(query, names, rows)?,
                order: walked_value_order(query, names, window),
            }));
        }
        if let Some(indexed) = indexed_geo_candidates(query, window, count) {
            return Ok(PageShape::IndexedGeo(indexed));
        }
        if let Some(candidates) = geo_candidates(query, names, window, count, rows)? {
            return Ok(PageShape::Geo(candidates));
        }
        Ok(carriers(query, names, schema)
            .map(PageShape::Carriers)
            .or_else(|| value_walk_order(query, names, window).map(PageShape::ValueWalk))
            .or_else(|| pattern_matches(query, relations, schema).map(PageShape::IdPattern))
            .unwrap_or(PageShape::Plain))
    }

    /// The page of `source` cut this way, whether its rows carry the total
    /// `count` asks for, and what a total counted on its own reads.
    ///
    /// A plain page and a gated page carry the total as [`carried_on_rows`]
    /// says. A value walk page cannot, since its branches each read part of
    /// the selection. Nor does a plain page over the several streams of a
    /// type walk that no filter narrows ([`plain_page`]).
    ///
    /// Only the plain page reads the query's whole filter, which it hands on
    /// to the total. A gated page reads its filter a piece at a time, so a
    /// total that is omitted compiles no whole filter for it.
    ///
    /// # Errors
    ///
    /// Fails as rendering the page's filter or ordering fails: a reference
    /// geometry with no EWKB spelling, or a query-language rule a renderer
    /// decides first.
    pub(crate) fn cut(self, source: &PageSource<'_>, count: CountPolicy) -> Result<CutPage<'q>, RenderError> {
        let planning = self.planning(source);
        let carried = carried_on_rows(count, source.window);
        let answer = match &self {
            PageShape::IndexedGeo(indexed) => indexed.answer(source.window),
            PageShape::Plain | PageShape::Keyed(_) | PageShape::Geo(_) | PageShape::Carriers(_) | PageShape::ValueWalk(_) | PageShape::IdPattern(_) => {
                PageAnswer::Final
            }
        };
        let (page, read_order, counted_on_page, total_planning, total_candidates) = match self {
            PageShape::Plain => return plain_page(source, count, planning),
            PageShape::Keyed(reads) => {
                let keyed_total = match count {
                    CountPolicy::Emit => Some(TotalCandidates::Terms(reads.terms.clone())),
                    CountPolicy::Omit => None,
                };
                let (page, read_order) = keyed_page(source, reads, gated_columns(count, carried))?;
                (page, read_order, carried, StatementPlanning::BoundValues, keyed_total)
            }
            PageShape::Geo(candidates) => {
                // The total is the plain count of the whole filter whichever
                // step answers, so the rows name none.
                let columns = GatedColumns {
                    total: carried,
                    step: StepColumn::Unnamed,
                };
                let (page, read_order) = geo_page(source, candidates, columns)?;
                (page, read_order, carried, StatementPlanning::Cached, None)
            }
            PageShape::IndexedGeo(indexed) => {
                let (page, read_order) = indexed_geo_page(source, &indexed)?;
                (page, read_order, carried, StatementPlanning::Cached, None)
            }
            PageShape::Carriers(carriers) => {
                let (page, read_order) = carrier_page(source, carriers, carried)?;
                (page, read_order, carried, StatementPlanning::Cached, None)
            }
            PageShape::ValueWalk(order) => {
                let (page, read_order) = value_walk_page(source, &order)?;
                (page, read_order, CountPolicy::Omit, StatementPlanning::Cached, None)
            }
            PageShape::IdPattern(matches) => {
                let matches_total = match count {
                    CountPolicy::Emit => Some(TotalCandidates::IdPattern(Box::new(matches.select.clone()))),
                    CountPolicy::Omit => None,
                };
                let (page, read_order) = id_pattern_page(source, matches, gated_columns(count, carried))?;
                (page, read_order, carried, StatementPlanning::BoundValues, matches_total)
            }
        };
        let step = match total_candidates {
            Some(_) => StepColumn::Named,
            None => StepColumn::Unnamed,
        };
        Ok(CutPage {
            select: heads_over(page, source.rows, counted_on_page, step),
            read_order,
            planning,
            counted_on_page,
            total_planning,
            total_candidates,
            whole: None,
            answer,
        })
    }

    /// How PostgreSQL may plan the page statement cut this way from `source`.
    ///
    /// A plain page takes any plan the plan cache chooses, run without
    /// parallel workers over the several streams of a type walk
    /// ([`StatementPlanning::BoundedStreams`]). A gated page runs without
    /// parallel workers, since a `Gather` under a branch whose gate fails
    /// still launches them. A keyed page is planned as its reads allow
    /// ([`KeyedReads::planning`]), and every other gated page with its bound
    /// values. The walk of an index's candidates takes one access path
    /// whatever is bound, so it is planned once per connection and run
    /// without parallel workers, as a keyed page planned that way is, on the
    /// sessions opened with that planning in force.
    fn planning(&self, source: &PageSource<'_>) -> StatementPlanning {
        match self {
            PageShape::Plain => match source.relations.stream_count() {
                StreamCount::One => StatementPlanning::Cached,
                StreamCount::Several => StatementPlanning::BoundedStreams,
            },
            PageShape::IndexedGeo(_) => StatementPlanning::GenericGatedBranches,
            PageShape::Keyed(reads) => reads.planning(source.query),
            PageShape::Geo(_) | PageShape::Carriers(_) | PageShape::ValueWalk(_) | PageShape::IdPattern(_) => StatementPlanning::GatedBranches,
        }
    }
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
fn plain_page<'q>(source: &PageSource<'_>, count: CountPolicy, planning: StatementPlanning) -> Result<CutPage<'q>, RenderError> {
    let conditions = entity_conditions(
        source.query,
        source.names,
        source.rows,
        &source.relations.source,
        QFilter::Whole,
        GeoFilter::Matched,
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
    Ok(CutPage {
        select: heads_over(page, source.rows, carried, StepColumn::Unnamed),
        read_order,
        planning,
        counted_on_page,
        total_planning: StatementPlanning::Cached,
        total_candidates: None,
        whole: Some(condition),
        answer: PageAnswer::Final,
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
            };
            let relations = EntityRelations::for_count(source.query, &source.names.types, source.schema);
            PageTotal::Counted(Box::new(selection_count(&total_source, relations, condition.clone())))
        }
    }
}

/// The total `count` asks for, when a page that reads every match before it
/// cuts its window can carry it on its rows.
///
/// An offset page and the first page of a cursor walk carry it, on every row
/// of a plain page and on the rows of a gated page whose index branch
/// answered, since that branch read every candidate. A continued cursor page
/// cannot, since its rows are only those past the cursor.
pub(crate) const fn carried_on_rows(count: CountPolicy, window: &PageWindow) -> CountPolicy {
    match (count, &window.start) {
        (CountPolicy::Emit, PageStart::Offset(_) | PageStart::Cursor(None)) => CountPolicy::Emit,
        (CountPolicy::Emit, PageStart::Cursor(Some(_))) | (CountPolicy::Omit, PageStart::Offset(_) | PageStart::Cursor(_)) => CountPolicy::Omit,
    }
}

/// What the rows of a gated page whose total reads candidates carry: the
/// total when `counted_on_page` says the page can, and the step that answered
/// it whenever `count` asks for a total, so a count run on its own skips the
/// candidates of a page the short walk filled.
const fn gated_columns(count: CountPolicy, counted_on_page: CountPolicy) -> GatedColumns {
    GatedColumns {
        total: counted_on_page,
        step: match count {
            CountPolicy::Emit => StepColumn::Named,
            CountPolicy::Omit => StepColumn::Unnamed,
        },
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        entity_relations::EntityRelations,
        entity_total::EntityTotal,
        geo_page_fixtures::{built, filtered, first_page, names, ordering_term, own_value, past_first_sensor, sensors, sensors_within_square},
        keyed_page::KeyedReads,
        page_shape::PageShape,
    };
    use andromeda_ngsi_ld_query::{
        count_policy::CountPolicy,
        entity::compiled::CompiledEntityQuery,
        entity_selection::ConsideredEntities,
        ordering::{compiled_ordering_term::CompiledOrderingTerm, expanded_ordering_target::ExpandedOrderingTarget, ordering_direction::OrderingDirection},
        page_window::{PageStart, PageWindow},
    };
    use andromeda_ngsi_ld_vocabulary::expanded::properties::LOCATION;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use pretty_assertions::assert_eq;

    /// An equality the value indexes answer.
    const FAILING: &str = "\"https://example.com/status\"==\"fail\"";

    /// The expanded `temperature`.
    const TEMPERATURE: &str = "https://example.com/temperature";

    /// How the page of `query` over `window` is cut when `count` asks for its
    /// total, on the live branch.
    fn shape_of<'q>(query: &'q CompiledEntityQuery, window: &PageWindow, count: CountPolicy) -> PageShape<'q> {
        let names = names();
        let relations = EntityRelations::for_query(query, &names.types, None);
        let rows = relations.rows(None, query.selection.standing);
        PageShape::of(query, &names, window, count, &relations, &rows, None).expect("valid entity query")
    }

    #[test]
    fn a_geo_query_alone_is_cut_by_the_geo_page() {
        assert!(matches!(
            shape_of(&sensors_within_square(), &first_page(), CountPolicy::Omit),
            PageShape::Geo(_)
        ));
    }

    #[test]
    fn a_geo_query_beside_a_keyed_term_keeps_the_keyed_page() {
        let query = filtered(sensors_within_square(), FAILING);
        assert!(matches!(
            shape_of(&query, &first_page(), CountPolicy::Omit),
            PageShape::Keyed(KeyedReads { geo: Some(_), .. })
        ));
    }

    #[test]
    fn a_keyed_term_beside_an_unrecorded_geoproperty_reads_no_geo_candidates() {
        let mut query = filtered(sensors_within_square(), FAILING);
        query.selection.geo.as_mut().expect("a geo-query").geoproperty = "https://example.com/neverRecorded".parse().expect("valid attribute name");
        assert!(matches!(
            shape_of(&query, &first_page(), CountPolicy::Omit),
            PageShape::Keyed(KeyedReads { geo: None, .. })
        ));
    }

    #[test]
    fn a_keyed_term_beside_a_geo_query_of_no_entity_reads_no_geo_candidates() {
        let mut query = filtered(sensors_within_square(), FAILING);
        query.selection.considered = ConsideredEntities::NoEntity;
        assert!(matches!(
            shape_of(&query, &first_page(), CountPolicy::Omit),
            PageShape::Keyed(KeyedReads { geo: None, .. })
        ));
    }

    #[test]
    fn a_geo_query_under_an_ordering_keeps_the_plain_page() {
        let mut query = sensors_within_square();
        query.ordering.terms = vec![ordering_term(own_value(TEMPERATURE), OrderingDirection::Asc)];
        assert!(matches!(shape_of(&query, &first_page(), CountPolicy::Omit), PageShape::Plain));
    }

    /// Counting the whole selection costs what the plain page costs, so an
    /// offset page or the first page of a cursor walk, whose rows can carry
    /// the total, stays plain.
    #[test]
    fn a_counted_geo_page_that_carries_its_total_keeps_the_plain_page() {
        let first_cursor_page = PageWindow {
            limit: 100,
            start: PageStart::Cursor(None),
        };
        for window in [first_page(), first_cursor_page] {
            assert!(matches!(shape_of(&sensors_within_square(), &window, CountPolicy::Emit), PageShape::Plain));
        }
    }

    /// Clause 6.3.13: past a cursor the total is a count of its own whatever
    /// cuts the page, the count of the whole filter the plain page carries.
    #[test]
    fn a_counted_continued_cursor_page_of_a_geo_query_is_gated() {
        let query = sensors_within_square();
        assert!(matches!(shape_of(&query, &past_first_sensor(), CountPolicy::Emit), PageShape::Geo(_)));
        let EntityTotal::Counted(continued) = built(&query, &past_first_sensor(), CountPolicy::Emit).total else {
            panic!("past a cursor the total is a count of its own");
        };
        let EntityTotal::OnPageRows { uncounted: plain } = built(&query, &first_page(), CountPolicy::Emit).total else {
            panic!("a counted first page carries its total");
        };
        assert!(continued.walked.is_none());
        assert_eq!(continued.count, plain.count);
        assert_statement_snapshot!("page-shape-a-counted-continued-cursor-page-of-a-geo-query-is-gated", continued.count);
    }

    #[test]
    fn a_geo_query_on_an_unrecorded_geoproperty_keeps_the_plain_page() {
        let mut query = sensors_within_square();
        query.selection.geo.as_mut().expect("a geo-query").geoproperty = "https://example.com/neverRecorded".parse().expect("valid attribute name");
        assert!(matches!(shape_of(&query, &first_page(), CountPolicy::Omit), PageShape::Plain));
    }

    #[test]
    fn a_selection_of_no_entity_keeps_the_plain_page() {
        let mut query = sensors_within_square();
        query.selection.considered = ConsideredEntities::NoEntity;
        assert!(matches!(shape_of(&query, &first_page(), CountPolicy::Omit), PageShape::Plain));
    }

    /// `status=="fail"` over the Sensors, ordered by `terms`.
    fn failing_ordered_by(terms: Vec<CompiledOrderingTerm>) -> CompiledEntityQuery {
        let mut query = filtered(sensors(), FAILING);
        query.ordering.terms = terms;
        query
    }

    /// Whether the keyed page of `query` over `window` walks the selection in
    /// the order of an Attribute's value index.
    fn walks_in_value_order(query: &CompiledEntityQuery, window: &PageWindow) -> bool {
        matches!(shape_of(query, window, CountPolicy::Omit), PageShape::Keyed(KeyedReads { order: Some(_), .. }))
    }

    /// The kind an Attribute's instances hold is read from the columns they
    /// occupy when the statement runs, so an Attribute of numbers
    /// (`temperature`), of `DateTime` values (`calibration`), of Strings
    /// (`status`) or of several kinds (`inspection`) gets the value order
    /// alike.
    #[test]
    fn an_attribute_ordering_over_an_offset_window_walks_the_keyed_page_in_value_order() {
        for attribute in ["temperature", "calibration", "status", "inspection"] {
            for direction in [OrderingDirection::Asc, OrderingDirection::Desc] {
                let query = failing_ordered_by(vec![ordering_term(own_value(&format!("https://example.com/{attribute}")), direction)]);
                assert!(walks_in_value_order(&query, &first_page()), "{attribute} {direction:?}");
            }
        }
    }

    /// A window needing 1 000 matches, the short walk's length, walks it; one
    /// needing 1 001 cannot fill within it, so its short walk visits none and
    /// nothing walks on. A cursor's position is an identifier no value order
    /// walks from.
    #[test]
    fn a_cursor_window_or_one_past_the_short_walk_walks_the_keyed_page_in_page_order() {
        let query = failing_ordered_by(vec![ordering_term(own_value(TEMPERATURE), OrderingDirection::Asc)]);
        assert!(walks_in_value_order(&query, &PageWindow::offset(101, 899)));
        assert!(!walks_in_value_order(&query, &PageWindow::offset(101, 900)));
        assert!(!walks_in_value_order(&query, &past_first_sensor()));
    }

    #[test]
    fn an_ordering_no_value_index_serves_walks_the_keyed_page_in_page_order() {
        let mut sub_attribute = own_value(TEMPERATURE);
        if let ExpandedOrderingTarget::Attribute(path) = &mut sub_attribute {
            path.sub_attributes = vec!["https://example.com/source".parse().expect("valid attribute name")];
        }
        let orderings = [
            (
                "two terms",
                vec![
                    ordering_term(own_value(TEMPERATURE), OrderingDirection::Asc),
                    ordering_term(own_value("https://example.com/status"), OrderingDirection::Asc),
                ],
            ),
            ("sub-attribute", vec![ordering_term(sub_attribute, OrderingDirection::Asc)]),
            ("distance", vec![ordering_term(own_value(LOCATION.as_str()), OrderingDirection::DistAsc)]),
            (
                "unrecorded",
                vec![ordering_term(own_value("https://example.com/neverWritten"), OrderingDirection::Asc)],
            ),
            ("identifier", vec![ordering_term(ExpandedOrderingTarget::Id, OrderingDirection::Asc)]),
            (
                "system attribute",
                vec![ordering_term(ExpandedOrderingTarget::CreatedAt, OrderingDirection::Desc)],
            ),
        ];
        for (ordering, terms) in orderings {
            let query = failing_ordered_by(terms);
            assert!(matches!(shape_of(&query, &first_page(), CountPolicy::Omit), PageShape::Keyed(_)), "{ordering}");
            assert!(!walks_in_value_order(&query, &first_page()), "{ordering}");
        }
    }
}
