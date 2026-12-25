//! How the page of an entity query is cut from its selection: one plain
//! statement the planner plans, or a gated page whose index the query's
//! terms give it.

use crate::{
    carrier_coverage::CarrierCoverage,
    carrier_coverage_page::carrier_coverage_page,
    carrier_page::{carrier_page, carriers},
    entity::PageAnswer,
    entity_page::{PageOrder, StepColumn, heads_over},
    entity_relations::EntityRelations,
    entity_total::{CarryingRows, TotalCandidates},
    gated_page::{GatedColumns, PageSource},
    gated_page_planning::gated_page_planning,
    geo_page::{GeoCandidates, candidates_of, geo_candidates, geo_page},
    geo_target_planning::geo_target_planning,
    id_pattern_page::{PatternMatches, id_pattern_page, pattern_matches},
    indexed_geo_page::{IndexedGeoCandidates, indexed_geo_candidates, indexed_geo_page},
    keyed_page::{KeyedReads, keyed_page, page_bound, walked_value_order},
    nearest_page::{NearestCut, nearest_cut, nearest_page},
    plain_page::{plain_page, plain_planning},
    value_walk_page::{ValueWalkOrder, value_walk_order, value_walk_page},
};
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    entity::compiled::CompiledEntityQuery,
    filter::compiled_filter::CompiledFilter,
    geo::read_through::ReadThrough,
    page_window::{PageStart, PageWindow},
    read_order::ReadOrder,
};
use andromeda_postgresql_query::{
    entity_row_refs::EntityRowRefs,
    error::RenderError,
    geo_reference::ReferenceReading,
    ordering::ordering_reach::OrderingReach,
    q_predicate::keyed_term::{KeyedCandidates, keyed_candidates},
    query_names::QueryNames,
};
use andromeda_postgresql_seaquery::statement_planning::StatementPlanning;
use sea_query::{Condition, SelectStatement};

/// How a page is cut from its selection.
pub(crate) enum PageShape<'q> {
    /// One statement over the selection, ordered and windowed, the plan left
    /// to the planner.
    Plain,
    /// The plain page of a selection ordered nearest its `orderFrom`
    /// reference first, narrowed to the Entities within the horizon a read of
    /// the nearest matches found.
    Nearest(NearestCut<'q>),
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
    /// The gated page of a type selection filtered by a projection alone that
    /// can leave an Entity no member, walking the types untested while the
    /// carrier census shows every one of their Entities keeping a member.
    CarrierCoverage(CarrierCoverage),
}

/// A page shape, and how PostgreSQL may plan the statement it cuts.
pub(crate) struct PlannedShape<'q> {
    /// How the page is cut from its selection.
    pub(crate) shape: PageShape<'q>,
    /// How PostgreSQL may plan and run the page statement, which decides how
    /// every test of a geo-query's reference in it reads the reference.
    pub(crate) planning: StatementPlanning,
}

/// A page cut from its selection, and what its total reads.
pub(crate) struct CutPage<'q> {
    /// The statement selecting the heads of the page's Entities.
    pub(crate) select: SelectStatement,
    /// The keys `select` orders the heads by.
    pub(crate) order: PageOrder,
    /// The order the page's rows come back in.
    pub(crate) read_order: ReadOrder,
    /// How PostgreSQL may plan and run `select`.
    pub(crate) planning: StatementPlanning,
    /// Whether the page's rows carry the total the query asks for.
    pub(crate) counted_on_page: CountPolicy,
    /// Which of the page's rows carry the total when they carry one.
    pub(crate) carrying: CarryingRows,
    /// How PostgreSQL may plan the statement the total runs.
    pub(crate) total_planning: StatementPlanning,
    /// The candidates the total reads its matches from, `None` when it
    /// counts the selection under the whole filter. A page with candidates
    /// names on its rows the gated step that answered it.
    pub(crate) total_candidates: Option<TotalCandidates<'q>>,
    /// The query's whole filter, which the plain page and the carrier
    /// coverage page hand on to the total they count under; `None` for a
    /// gated page and a value walk page alike, whose total compiles the
    /// filter itself when it counts one.
    pub(crate) whole: Option<Condition>,
    /// Whether the rows `select` reads are the page.
    pub(crate) answer: PageAnswer,
    /// How far the rows `select` reads reach through the matches past where
    /// the page starts.
    pub(crate) read_through: ReadThrough,
}

impl<'q> PageShape<'q> {
    /// How the page of `query` over `window` is cut when `count` asks for its
    /// total, and how its statement is planned: gated when a term of `q`, a
    /// geo-query, the request's `attrs`, an ordering a value walk serves or an
    /// unanchored `idPattern` gives the page an index to read, plain
    /// otherwise. A geo page whose candidates an in-memory index named walks
    /// them instead of reading its own.
    ///
    /// A keyed page's bounded walks visit the selection in the order of the
    /// ordered Attribute's value index as [`walked_value_order`] decides, and
    /// in page order otherwise.
    ///
    /// A plain page takes any plan the plan cache chooses, run without
    /// parallel workers over the several streams of a type walk
    /// ([`StatementPlanning::BoundedStreams`]). A plain page of one stream
    /// whose geo-query reads a named `GeoProperty`'s instance rows is planned
    /// with its bound values ([`geo_target_planning`]). A gated page runs without
    /// parallel workers, since a `Gather` under a branch whose gate fails
    /// still launches them. A keyed page and a geo page, indexed or not, are
    /// planned as the reads of their selection allow
    /// ([`gated_page_planning`]), and every other gated page with its bound
    /// values. So is a page of any shape whose `q` passes over linked entities
    /// ([`passed_over_planning`](crate::passed_over_planning::passed_over_planning)).
    /// The planning is decided before the box hits of a geo-query are
    /// rendered, and every test of the reference the page renders reads it as
    /// [`ReferenceReading::under`] says for that planning, so a statement
    /// planned without its values never spells the reference into a test.
    ///
    /// A page ordered by distance from its reference first, nearest first,
    /// whose `reach` a read of the nearest matches bounded to a horizon,
    /// sorts only the Entities within it ([`nearest_page`]), unless a keyed
    /// page cuts it.
    ///
    /// A type selection that only a projection able to leave an Entity no
    /// member filters, and whose rows carry no total, is cut behind the
    /// carrier census ([`carrier_coverage_page`]) instead of the plain page,
    /// once per connection without its values.
    ///
    /// The statement reads the relations in the branch `rows` qualifies them
    /// with.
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
        reach: OrderingReach,
        relations: &EntityRelations,
        rows: &EntityRowRefs,
    ) -> Result<PlannedShape<'q>, RenderError> {
        let schema = rows.schema();
        if let Some((q, terms)) = keyed_terms(query, names, rows) {
            let planning = gated_page_planning(&query.selection, &terms);
            let reads = KeyedReads {
                q,
                terms,
                geo: candidates_of(query, names, rows, ReferenceReading::under(planning))?,
                order: walked_value_order(query, names, window),
            };
            return Ok(PlannedShape {
                shape: PageShape::Keyed(reads),
                planning,
            });
        }
        let plain = plain_planning(&query.selection, relations);
        if let Some(nearest) = nearest_cut(query, names, window, count, reach, rows, ReferenceReading::under(plain)) {
            let planning = nearest.planning(plain);
            return Ok(PlannedShape {
                shape: PageShape::Nearest(nearest),
                planning,
            });
        }
        let geo_planning = gated_page_planning(&query.selection, &[]);
        if let Some(indexed) = indexed_geo_candidates(query, window, count) {
            return Ok(PlannedShape {
                shape: PageShape::IndexedGeo(indexed),
                planning: geo_planning,
            });
        }
        if let Some(candidates) = geo_candidates(query, names, window, count, rows, ReferenceReading::under(geo_planning))? {
            return Ok(PlannedShape {
                shape: PageShape::Geo(candidates),
                planning: geo_planning,
            });
        }
        let gated = carriers(query, names, schema)
            .map(PageShape::Carriers)
            .or_else(|| value_walk_order(query, names, window).map(PageShape::ValueWalk))
            .or_else(|| pattern_matches(query, relations, schema).map(PageShape::IdPattern));
        Ok(match gated {
            Some(shape) => PlannedShape {
                shape,
                planning: StatementPlanning::GatedBranches,
            },
            None => match CarrierCoverage::of(query, names, window, count, relations) {
                Some(coverage) => PlannedShape {
                    shape: PageShape::CarrierCoverage(coverage),
                    planning: StatementPlanning::GenericSerial,
                },
                None => PlannedShape {
                    shape: PageShape::Plain,
                    planning: geo_target_planning(plain, query, names),
                },
            },
        })
    }
}

impl<'q> PlannedShape<'q> {
    /// How the page statement reads a geo-query's reference, which its
    /// planning decides.
    pub(crate) const fn reading(&self) -> ReferenceReading {
        ReferenceReading::under(self.planning)
    }

    /// The page of `source` cut this way, whether its rows carry the total
    /// `count` asks for, and what a total counted on its own reads.
    ///
    /// A plain page and a gated page carry the total as [`carried_on_rows`]
    /// says. A value walk page cannot, since its branches each read part of
    /// the selection. Nor does a plain page over the several streams of a
    /// type walk that no filter narrows ([`plain_page`]).
    ///
    /// Only the plain page and the carrier coverage page read the query's
    /// whole filter, which they hand on to the total. A gated page reads its
    /// filter a piece at a time, so a total that is omitted compiles no whole
    /// filter for it.
    ///
    /// `source` reads the geo-query's reference as
    /// [`PlannedShape::reading`] says.
    ///
    /// # Errors
    ///
    /// Fails as rendering the page's filter or ordering fails: a reference
    /// geometry with no EWKB spelling, or a query-language rule a renderer
    /// decides first.
    pub(crate) fn cut(self, source: &PageSource<'_>, count: CountPolicy) -> Result<CutPage<'q>, RenderError> {
        let PlannedShape { shape, planning } = self;
        let carried = carried_on_rows(count, source.window);
        let mut read_through = ReadThrough::EveryMatch;
        let (page, read_order, counted_on_page, total_planning, total_candidates) = match shape {
            PageShape::Plain => return plain_page(source, count, planning),
            PageShape::Nearest(nearest) => return nearest_page(source, nearest, planning),
            PageShape::CarrierCoverage(coverage) => return carrier_coverage_page(source, &coverage, planning),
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
                read_through = indexed.read_through();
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
        let (select, order) = heads_over(page, source.rows, counted_on_page, step);
        Ok(CutPage {
            select,
            order,
            read_order,
            planning,
            counted_on_page,
            carrying: CarryingRows::AnsweringBranch,
            total_planning,
            total_candidates,
            whole: None,
            answer: PageAnswer::Final,
            read_through,
        })
    }
}

/// The `q` of `query` and those of its conjuncts an index answers over
/// `rows`, when there are any: the page is then cut by the keyed page.
pub(crate) fn keyed_terms<'q>(
    query: &'q CompiledEntityQuery,
    names: &QueryNames,
    rows: &EntityRowRefs,
) -> Option<(&'q CompiledFilter, Vec<KeyedCandidates<'q>>)> {
    query
        .selection
        .q
        .as_ref()
        .map(|q| (q, keyed_candidates(q.reading(), rows, names, page_bound)))
        .filter(|(_, keyed)| !keyed.is_empty())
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
        geo_page_fixtures::{
            OBSERVATION_SPACE,
            built,
            filtered,
            first_page,
            names,
            ordering_term,
            own_value,
            past_first_sensor,
            reference_reading,
            sensors,
            sensors_within_square,
        },
        keyed_page::KeyedReads,
        page_shape::PageShape,
    };
    use andromeda_ngsi_ld_geometry::geometry::Geometry;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_query::{
        count_policy::CountPolicy,
        entity::compiled::CompiledEntityQuery,
        entity_selection::ConsideredEntities,
        geo::default_location_narrowing::{CandidateExtent, DefaultLocationNarrowing, OrderedCandidates},
        ordering::{
            compiled_ordering_term::CompiledOrderingTerm,
            expanded_ordering_target::ExpandedOrderingTarget,
            ordering_direction::OrderingDirection,
            ordering_geometry::OrderingGeometry,
        },
        page_window::{PageStart, PageWindow},
        scope::scope_query::ScopeQuery,
    };
    use andromeda_ngsi_ld_vocabulary::expanded::properties::LOCATION;
    use andromeda_postgresql_query::{geo_reference::ReferenceReading, ordering::ordering_reach::OrderingReach};
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, statement_planning::StatementPlanning};
    use pretty_assertions::assert_eq;

    /// An equality the value indexes answer.
    const FAILING: &str = "\"https://example.com/status\"==\"fail\"";

    /// A disjunction holding a Linked Entity hop, which yields no keyed
    /// conjunct.
    const IN_A_DISJUNCTION: &str = "(\"https://example.com/hasTrip\"{\"https://example.com/temperature\"}==\"x\"|\"https://example.com/speed\"==1)";

    /// The equality the value indexes answer beside the disjunction.
    const BESIDE_A_HOP: &str = "\"https://example.com/status\"==\"fail\";(\"https://example.com/speed\"==1|\"https://example.com/hasTrip\"{\"https://example.com/temperature\"}==\"x\")";

    /// The expanded `temperature`.
    const TEMPERATURE: &str = "https://example.com/temperature";

    /// How the page of `query` over `window` is cut when `count` asks for its
    /// total, on the live branch.
    fn shape_of<'q>(query: &'q CompiledEntityQuery, window: &PageWindow, count: CountPolicy) -> PageShape<'q> {
        let names = names();
        let relations = EntityRelations::for_query(query, &names.types, None);
        let rows = relations.rows(None, query.selection.standing);
        PageShape::of(query, &names, window, count, OrderingReach::Whole, &relations, &rows)
            .expect("valid entity query")
            .shape
    }

    /// The Sensors within the square, `s001` and `s002` named by an index as
    /// a prefix of the candidates of the first page.
    fn two_named_within_square() -> CompiledEntityQuery {
        let ids: Vec<Identifier> = ["urn:ngsi-ld:Sensor:s001", "urn:ngsi-ld:Sensor:s002"]
            .map(|id| id.parse().expect("a well-formed URI"))
            .into();
        let mut query = sensors_within_square();
        query.selection.default_location = DefaultLocationNarrowing::Candidates(OrderedCandidates::new(ids, &first_page().start, CandidateExtent::Prefix));
        query
    }

    /// Whatever shape cuts a page planned once per connection, every test of
    /// the reference in it reads a scalar subquery: the store's geo page on
    /// `location`, on a named `GeoProperty` and past a cursor, the page
    /// walking an index's candidates, and a keyed page beside a geo-query,
    /// uncounted, counted, or of a selection that considers no Entity and so
    /// filters by the whole set of matches.
    #[test]
    fn every_page_planned_once_per_connection_reads_the_reference_once() {
        let mut custom = sensors_within_square();
        custom.selection.geo.as_mut().expect("a geo-query").geoproperty = OBSERVATION_SPACE.parse().expect("valid attribute name");
        let keyed = filtered(sensors_within_square(), FAILING);
        let mut keyed_of_no_entity = keyed.clone();
        keyed_of_no_entity.selection.considered = ConsideredEntities::NoEntity;
        let pages = [
            ("geo page", sensors_within_square(), first_page(), CountPolicy::Omit),
            ("geo page of a named GeoProperty", custom, first_page(), CountPolicy::Omit),
            (
                "counted geo page past a cursor",
                sensors_within_square(),
                past_first_sensor(),
                CountPolicy::Emit,
            ),
            ("page of an index's candidates", two_named_within_square(), first_page(), CountPolicy::Omit),
            ("keyed page", keyed.clone(), first_page(), CountPolicy::Omit),
            ("counted keyed page", keyed, first_page(), CountPolicy::Emit),
            ("keyed page of no Entity", keyed_of_no_entity, first_page(), CountPolicy::Omit),
        ];
        for (name, query, window, count) in pages {
            let page = built(&query, &window, count);
            assert_eq!(page.planning, StatementPlanning::GenericSerial, "{name}");
            assert_eq!(reference_reading(&page.select), ReferenceReading::Once, "{name}");
        }
    }

    /// A page planned with its bound values, or as the plan cache chooses,
    /// spells the reference into every test: a plain page under an ordering
    /// or carrying its total, and a keyed page beside a geo-query whose other
    /// reads change with their values. The hop sits in a disjunction beside a
    /// B-tree term, so the hop alone decides.
    #[test]
    fn every_page_planned_with_its_values_reads_the_reference_inline() {
        let mut ordered = sensors_within_square();
        ordered.ordering.terms = vec![ordering_term(own_value(TEMPERATURE), OrderingDirection::Asc)];
        let pages = [
            ("ordered plain page", ordered, CountPolicy::Omit, StatementPlanning::Cached),
            ("counted plain page", sensors_within_square(), CountPolicy::Emit, StatementPlanning::Cached),
            (
                "keyed page beside a hop",
                filtered(sensors_within_square(), BESIDE_A_HOP),
                CountPolicy::Omit,
                StatementPlanning::GatedBranches,
            ),
        ];
        for (name, query, count, planning) in pages {
            let page = built(&query, &first_page(), count);
            assert_eq!(page.planning, planning, "{name}");
            assert_eq!(reference_reading(&page.select), ReferenceReading::Inline, "{name}");
        }
    }

    /// A hop the page reads as its one keyed conjunct, whose inner term a
    /// B-tree on the linked entities answers, keeps one generic plan: the
    /// walks test the inner term on each linked entity by its key and the
    /// inward read starts at that B-tree, for one value or several. A pattern
    /// inside the hop, a hop beside another keyed conjunct and a hop in a
    /// disjunction keep the page planned with its values.
    #[test]
    fn a_lone_keyed_hop_read_through_a_b_tree_keeps_one_generic_plan() {
        const HOP: &str = "\"https://example.com/hasTrip\"{\"https://example.com/temperature\"}";
        for (q, planning) in [
            (format!("{HOP}==\"x\""), StatementPlanning::GenericSerial),
            (format!("{HOP}==\"x\",\"y\""), StatementPlanning::GenericSerial),
            (format!("{HOP}~=\"^x.*\""), StatementPlanning::GatedBranches),
            (format!("{FAILING};{HOP}==\"x\""), StatementPlanning::GatedBranches),
            (format!("{HOP}==\"x\";\"https://example.com/temperature\">3"), StatementPlanning::GatedBranches),
            (BESIDE_A_HOP.to_owned(), StatementPlanning::GatedBranches),
        ] {
            let page = built(&filtered(sensors(), &q), &first_page(), CountPolicy::Omit);
            assert_eq!(page.planning, planning, "{q}");
        }
    }

    /// A `scopeQ` lets a probe reject through the scope index only as a
    /// literal, and a hop's inner term is read as the term itself is read, a
    /// pattern through its literal, even inside a disjunction that yields no
    /// keyed conjunct, so a geo page beside either is planned with its values, the indexed
    /// geo page of an in-memory index's candidates as much as the one reading
    /// its own box hits, and reads the reference inline.
    #[test]
    fn a_geo_page_beside_a_scope_query_or_a_hop_keeps_its_bound_values() {
        let scoped = |query: CompiledEntityQuery| {
            let mut query = query;
            query.selection.scope_q = Some("/Madrid/#".parse::<ScopeQuery>().expect("valid scope query"));
            query
        };
        let hopped = |query: CompiledEntityQuery| filtered(query, IN_A_DISJUNCTION);
        let is_geo: fn(&PageShape<'_>) -> bool = |shape| matches!(shape, PageShape::Geo(_));
        let is_indexed: fn(&PageShape<'_>) -> bool = |shape| matches!(shape, PageShape::IndexedGeo(_));
        let pages = [
            ("geo page beside a scope query", scoped(sensors_within_square()), is_geo),
            ("geo page beside a hop", hopped(sensors_within_square()), is_geo),
            ("indexed geo page beside a scope query", scoped(two_named_within_square()), is_indexed),
            ("indexed geo page beside a hop", hopped(two_named_within_square()), is_indexed),
        ];
        for (name, query, cut_this_way) in pages {
            assert!(cut_this_way(&shape_of(&query, &first_page(), CountPolicy::Omit)), "{name}");
            let page = built(&query, &first_page(), CountPolicy::Omit);
            assert_eq!(page.planning, StatementPlanning::GatedBranches, "{name}");
            assert_eq!(reference_reading(&page.select), ReferenceReading::Inline, "{name}");
        }
    }

    /// A distance ordering measures from its `orderFrom` reference in every
    /// sort key, which a keyed page planned without its values reads once, and
    /// a plain page under the plan cache spells in.
    #[test]
    fn a_distance_ordering_reads_its_reference_as_its_page_is_planned() {
        let from = sonic_rs::from_value::<Geometry>(&sonic_rs::json!({ "type": "Point", "coordinates": [13.3986, 52.5547] })).expect("point parses");
        let by_distance = |mut query: CompiledEntityQuery| {
            query.ordering.geometry = Some(OrderingGeometry::new(from.clone()));
            query.ordering.terms = vec![ordering_term(own_value(LOCATION.as_str()), OrderingDirection::DistAsc)];
            query
        };
        let pages = [
            (
                "keyed page beside a geo-query",
                by_distance(filtered(sensors_within_square(), FAILING)),
                StatementPlanning::GenericSerial,
                ReferenceReading::Once,
            ),
            ("plain page", by_distance(sensors()), StatementPlanning::Cached, ReferenceReading::Inline),
        ];
        for (name, query, planning, reading) in pages {
            let page = built(&query, &first_page(), CountPolicy::Omit);
            assert_eq!(page.planning, planning, "{name}");
            assert_eq!(reference_reading(&page.select), reading, "{name}");
        }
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
        let EntityTotal::OnPageRows { uncounted: plain, .. } = built(&query, &first_page(), CountPolicy::Emit).total else {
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
