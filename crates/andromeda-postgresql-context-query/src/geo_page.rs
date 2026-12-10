//! The page of an entity query filtered by a geo-query (clause 4.10), read in
//! identifier order (clause 5.5.9) with no total on its rows.
//!
//! The plain page narrows the selection to every Entity the spatial index
//! yields, sorted by key, and reads every match before it cuts the first row.
//! Among 500 000 Entities a geo-query nearly all of them meet takes 0.8 to
//! 1.0 s that way, and one a tenth of them meet takes 122 ms. The planner
//! cannot price the geo-query against a walk of the selection, so the page is
//! a [`gated_page`]:
//!
//! 1. the short walk probes the first [`GEO_SHORT_WALK`] Entities of the
//!    selection in identifier order for the geo-query, and for `q` when the
//!    query has one;
//! 2. the continued walk probes the next [`GEO_CONTINUED_WALK`] the same way,
//!    when the short walk's matches project the page full within them;
//! 3. the index reads at most [`GEO_CANDIDATE_BOUND`] + 1 box hits of the
//!    selection's types through the spatial indexes: the instances of
//!    Entities of those types whose indexed box meets the reference's, read
//!    without the relation. The box hits hold every match, so the page walks
//!    the selection narrowed to them in identifier order, each probed as the
//!    walks probe, and stops once the page is full;
//! 4. the full walk probes every Entity of the selection in identifier order,
//!    when the box hits pass the bound.
//!
//! The box hits of a `GeoProperty` other than `location` are its instance
//! rows of every type, each tested for the selection's types after the index
//! yields it, so the bound counts only the hits of those types and never stops
//! a read crowded by others. Among 510 000 located Entities of other types,
//! the 2 000 Entities of one type in a box holding 22 of them read 42 319 box
//! hits, 160 ms, where the full walk takes 5.1 ms. On such a `GeoProperty` the page weighs the census of the
//! selection's types against the members both walks may visit,
//! [`GEO_SHORT_WALK`] + [`GEO_CONTINUED_WALK`], and when the census counts no
//! more it skips the box hits and its full walk probes every member
//! ([`WalkCover`]). The gate sits on the steps rather than the walks, since
//! the short walk visits none on a page needing more than its length and the
//! continued walk runs only on a projection, while the full walk covers the
//! selection whatever the window. The hoisted `location` holds the Entity's
//! types beside its geometry, so its index drops other types as it reads.
//!
//! A broad geo-query fills its page within the short walk, in 0.4 ms. Among
//! 200 000 located Entities of three types (80 000 stations and 80 000
//! vehicles at points, 40 000 buildings as polygons), stations within 500 m of
//! a point have 471 box hits of their type among 1 212 of every type, read in
//! 0.92 ms, and the index branch walks them into a page of 100 in 1.85 ms,
//! where judging and looking up every box hit of every type takes 5.35 ms.
//! Buildings in a block of 0.01° are paged in 1.20 ms the same way. A dense
//! box is left to the continued walk: a page of vehicles in a viewport of
//! 0.05°, one vehicle in eight inside, fills after about 880 members walked in
//! 1.65 ms, where reading its 9 980 box hits costs 9.4 ms and walking them
//! 15.9 ms.
//!
//! The walks probe each Entity they visit by its key, the hoisted default
//! `location` through the location row's primary key and every other instance
//! through the Entity's attribute rows, each box tested without a spatial
//! index. A probe costs about a microsecond beside the type-membership walk
//! and 1.6 to 1.7 µs beside `entities`, so the walks take the membership walk
//! when the selectors are types alone ([`EntityRelations::for_geo_walk`]). The
//! index branch walks the same relations, narrowed to the box hits.
//!
//! Only a page whose rows carry no total is cut this way. Counting the whole
//! selection costs about what the plain page costs, 0.8 to 1.0 s for a
//! geo-query nearly every Entity meets, so a counted page that can carry its
//! total stays plain rather than add a gated page to a count it cannot avoid.
//! On a named `GeoProperty` that plain page, and the total of every page, is
//! planned with its bound values
//! ([`geo_target_planning`](crate::geo_target_planning::geo_target_planning)),
//! since a generic plan reads the box hits of every type.
//! A `q` with a keyed term is cut by the keyed page, which reads the
//! geo-query the same way ahead of its keyed terms: its walks are a
//! [`GeoWalk`] probed by [`geo_probe`], and its first read is [`geo_read`].
//!
//! After the box hits the page reads the filters its walks test on each
//! Entity ([`filter_reads`](crate::filter_reads)): the carriers of an `attrs`
//! the census bounds, else the matches of a `scopeQ`. Within all of 500 000
//! scoped Entities beside a scope none of them holds, the page answers in
//! 4.5 ms where the walk takes 629 ms.
//!
//! Each branch takes one access path whatever is bound: the walks probe each
//! Entity by its key behind fences the planner cannot flatten, the box hits
//! are read through the spatial index under a bound written into the
//! statement, and each gate is a one-time filter decided when the statement
//! runs. Planned with its values, the page spends 0.63 to 0.78 ms planning on
//! every request, 60 to 70 % of what a page of a handful of matches costs, so
//! it is planned once per connection and reads the reference geometry once
//! per execution ([`gated_page_planning`](crate::gated_page_planning::gated_page_planning)). A `scopeQ`, or a Linked Entity
//! hop in `q` (also inside a disjunction), is read through a plan made with
//! its values, which the page then plans with, spelling the reference into
//! every test.

use crate::{
    entity_conditions::{GeoFilter, QFilter},
    entity_page::ProjectedPage,
    entity_relations::EntityRelations,
    filter_reads::filter_read_before,
    gated_page::{GatedColumns, PageSource, gated_page},
    gated_reads::{GatedRead, GatedReads, IndexCut, IndexRead},
    page_shape::carried_on_rows,
    page_walk::{PageWalk, walked_rows},
    walk_cover::WalkCover,
    walk_selection::WalkOrder,
};
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    entity::compiled::CompiledEntityQuery,
    entity_selection::ConsideredEntities,
    filter::compiled_filter::CompiledFilter,
    geo::compiled_geo_query::CompiledGeoQuery,
    page_window::PageWindow,
    read_order::ReadOrder,
};
use andromeda_postgresql_query::{
    entity_row_refs::EntityRowRefs,
    error::RenderError,
    geo_predicate as geo_sql,
    geo_reference::ReferenceReading,
    geo_target::GeoTarget,
    one_time_gate::CandidateBound,
    q_predicate::{instance_scan::InstanceScan, keyed_term::CensusCount, projection::compile},
    query_names::QueryNames,
    selected_types::SelectedTypes,
};
use sea_query::{Condition, SelectStatement};
use std::iter::once;

/// How many Entities the short walk probes before the spatial index is read.
///
/// A geo-query half the Entities meet fills a page of a hundred within it. A
/// probe of one Entity's instances costs about a microsecond, so a walk that
/// falls short costs 0.2 to 0.4 ms before the box hits are read, which a rare
/// geo-query pays beside its read.
pub(crate) const GEO_SHORT_WALK: u32 = 200;

/// How many Entities past the short walk the continued walk probes, when the
/// short walk's matches project the page full within them.
///
/// A page of a hundred walks on from 10 matches in the short walk, one Entity
/// in 20. A dense box fills its page here before its box hits are read: a
/// page of vehicles in a viewport of 0.05°, one vehicle in eight inside, fills
/// after about 880 members walked in 1.65 ms, where reading its 9 980 box hits
/// costs 9.4 ms and walking them 15.9 ms. A walk on that falls short costs
/// about 4 ms.
pub(crate) const GEO_CONTINUED_WALK: u32 = 2_000;

/// The most box hits of the selection's types the index step reads before
/// the selection is walked in full.
///
/// On a `GeoProperty` other than `location` the bound counts the hits of the
/// selection's types among those of every type, so a selection the census
/// counts within both walks is walked in full without the read.
///
/// The box hits are the instances of Entities of the types whose indexed box
/// meets the reference's, read without the relation, so the bound counts them
/// rather than the matches. It trades two placements of the matches, which no count
/// tells apart before the read. Box hits holding the last identifiers of the
/// selection make the full walk probe every Entity, about 0.5 s among 500 000
/// members of a type, where the index branch walks the bound's box hits.
/// Reading them costs about as much as walking a dense box: the 9 980 box
/// hits of a viewport cost 9.4 ms to read and 15.9 ms to walk.
pub(crate) const GEO_CANDIDATE_BOUND: u64 = 10_000;

/// A geo-query and the box hits of the selection's types it is read by.
pub(crate) struct GeoCandidates<'q> {
    /// The geo-query each walked Entity is probed for.
    pub(crate) geo: &'q CompiledGeoQuery,
    /// `SELECT "entity_key" …` of every instance of the geo-query's
    /// `GeoProperty` whose indexed box passes the relation's box test, of an
    /// Entity of the selection's types, read through the spatial indexes, once
    /// per instance and in no order.
    pub(crate) candidates: SelectStatement,
}

/// The box hits of the query's geo-query, read in the branch and at the
/// instant of `rows`, the reference read as `reading` says, when the geo page
/// cuts the page.
///
/// That is when the selection holds a geo-query, considers some Entity and
/// has no `orderBy`, the page's rows carry no total (`count` omitted, or a
/// page past a cursor), and the geo-query has instances to read. A
/// `GeoProperty` the dictionary never recorded, or a `location` with no arm
/// that can hold an instance, leaves the plain page its constant `FALSE`. A
/// `q` with a keyed term is cut by the keyed page, which is tried first.
///
/// # Errors
///
/// Fails as rendering the geo-query fails: a reference geometry with no EWKB
/// spelling, or `georel=near` naming no distance.
pub(crate) fn geo_candidates<'q>(
    query: &'q CompiledEntityQuery,
    names: &QueryNames,
    window: &PageWindow,
    count: CountPolicy,
    rows: &EntityRowRefs,
    reading: ReferenceReading,
) -> Result<Option<GeoCandidates<'q>>, RenderError> {
    match geo_page_query(query, window, count) {
        Some(_) => candidates_of(query, names, rows, reading),
        None => Ok(None),
    }
}

/// The geo-query of `query` when a page over `window` whose total `count`
/// asks for can be a geo page: the selection holds a geo-query and considers
/// some Entity, and the page has no `orderBy` and carries no total on its
/// rows. Whether the geo-query has instances to read is left to
/// [`candidates_of`].
pub(crate) fn geo_page_query<'q>(query: &'q CompiledEntityQuery, window: &PageWindow, count: CountPolicy) -> Option<&'q CompiledGeoQuery> {
    let selection = &query.selection;
    let considered = match selection.considered {
        ConsideredEntities::Selected => true,
        ConsideredEntities::NoEntity => false,
    };
    let uncounted = match carried_on_rows(count, window) {
        CountPolicy::Emit => false,
        CountPolicy::Omit => true,
    };
    selection.geo.as_ref().filter(|_| considered && uncounted && query.ordering.terms.is_empty())
}

/// The box hits of the query's geo-query of the selection's types
/// ([`SelectedTypes`]), read in the branch and at the instant of `rows`, the
/// reference read as `reading` says, when the selection holds a geo-query,
/// considers some Entity, and the geo-query has instances to read: a
/// `GeoProperty` the dictionary never recorded, or a `location` with no arm
/// that can hold an instance, has none.
///
/// # Errors
///
/// Fails as rendering the geo-query fails: a reference geometry with no EWKB
/// spelling, or `georel=near` naming no distance.
pub(crate) fn candidates_of<'q>(
    query: &'q CompiledEntityQuery,
    names: &QueryNames,
    rows: &EntityRowRefs,
    reading: ReferenceReading,
) -> Result<Option<GeoCandidates<'q>>, RenderError> {
    let selection = &query.selection;
    let Some(geo) = &selection.geo else {
        return Ok(None);
    };
    match selection.considered {
        ConsideredEntities::Selected => {}
        ConsideredEntities::NoEntity => return Ok(None),
    }
    let types = SelectedTypes::of(selection, &names.types);
    let candidates = geo_sql::candidates(geo, rows, &selection.default_location, &names.attributes, types.as_ref(), reading)?;
    Ok(candidates.map(|candidates| GeoCandidates { geo, candidates }))
}

/// The relations a walk reads when it probes the geo-query on each Entity it
/// yields ([`EntityRelations::for_geo_walk`]), and how its fragments reach
/// their rows.
pub(crate) struct GeoWalk {
    /// The relations the walk reads.
    relations: EntityRelations,
    /// How the walk's fragments reach the rows of `relations`.
    rows: EntityRowRefs,
}

impl GeoWalk {
    /// The geo walk of the query `source` pages, in its branch and standing at
    /// its instant.
    pub(crate) fn of(source: &PageSource<'_>) -> GeoWalk {
        let relations = EntityRelations::for_geo_walk(source.query, &source.names.types, source.schema);
        let rows = relations.rows(source.schema.cloned(), source.rows.standing());
        GeoWalk { relations, rows }
    }

    /// `source` read through the walk's relations.
    pub(crate) const fn source<'a>(&'a self, source: &PageSource<'a>) -> PageSource<'a> {
        PageSource {
            relations: &self.relations,
            rows: &self.rows,
            ..*source
        }
    }
}

/// The probe of a walk of `source` that leaves `geo` to each Entity it
/// yields, `geo` over [`walked_rows`] beside `q`, the condition a `q`
/// compiles to over them when the query has one, the reference read as the
/// statement reads it.
///
/// # Errors
///
/// Fails as rendering the geo-query fails: a reference geometry with no EWKB
/// spelling, or `georel=near` naming no distance.
pub(crate) fn geo_probe(source: &PageSource<'_>, geo: &CompiledGeoQuery, q: Option<Condition>) -> Result<Condition, RenderError> {
    let walked = walked_rows(source.rows);
    Ok(Condition::all()
        .add_option(q)
        .add(geo_sql::probe(geo, &walked, &source.names.attributes, source.reading)?))
}

/// `q` over [`walked_rows`] of `source`, as a geo page's walks probe it.
pub(crate) fn walked_q(source: &PageSource<'_>, q: &CompiledFilter) -> Condition {
    compile(q.reading(), &InstanceScan::Walked(&walked_rows(source.rows)), source.names)
}

/// The read of a geo-query's `candidates` for a page of `source` whose rows
/// carry the total as `total` says: at most [`GEO_CANDIDATE_BOUND`] box hits,
/// which hold every match of the walks' probe and Entities that fail it
/// besides. A page whose rows carry no total walks the selection narrowed to
/// them ([`IndexCut::Walked`]). One whose rows carry it needs every match, so
/// it sorts them under every filter, the geo-query probed on each
/// ([`IndexCut::Sorted`]).
///
/// # Errors
///
/// Fails as rendering the plain page's filter fails: a reference geometry
/// with no EWKB spelling, or a query-language rule a renderer decides first.
pub(crate) fn geo_read(source: &PageSource<'_>, candidates: GeoCandidates<'_>, total: CountPolicy) -> Result<IndexRead, RenderError> {
    let cut = match total {
        CountPolicy::Emit => IndexCut::Sorted(source.condition(QFilter::Whole, GeoFilter::Probed)?),
        CountPolicy::Omit => IndexCut::Walked,
    };
    Ok(IndexRead {
        candidates: candidates.candidates,
        bound: CandidateBound::AtMost(GEO_CANDIDATE_BOUND),
        cut,
    })
}

/// The projected page of `source`, filtered by a geo-query, cut from the box
/// hits `candidates` names, and the order its rows come back in, its rows
/// carrying what `columns` asks for.
///
/// # Errors
///
/// Fails as rendering the plain page fails: a reference geometry with no EWKB
/// spelling, or a query-language rule a renderer decides first.
pub(crate) fn geo_page(source: &PageSource<'_>, candidates: GeoCandidates<'_>, columns: GatedColumns) -> Result<(ProjectedPage, ReadOrder), RenderError> {
    let geo_walk = GeoWalk::of(source);
    let walked_source = geo_walk.source(source);
    let walk = PageWalk {
        source: walked_source,
        walked: walked_source.conditions(QFilter::Omitted, GeoFilter::Omitted)?,
        probe: geo_probe(source, candidates.geo, source.query.selection.q.as_ref().map(|q| walked_q(source, q)))?,
        short: GEO_SHORT_WALK,
        continued: Some(GEO_CONTINUED_WALK),
        order: WalkOrder::Page,
    };
    let cover = geo_cover(source, candidates.geo, columns.total);
    let reads = once(GatedRead::AfterWalks(geo_read(source, candidates, columns.total)?))
        .chain(filter_read_before(source, GeoFilter::Probed, Vec::new(), CensusCount::Unbounded)?)
        .collect();
    gated_page(source, &walk, GatedReads(reads), columns, cover)
}

/// The census gate of a geo page of `source` on `geo` whose rows carry the
/// total as `total` says: on a `GeoProperty` other than `location`, the
/// census of the selection's types against [`GEO_SHORT_WALK`] +
/// [`GEO_CONTINUED_WALK`] members. `None` on `location`, on a `GeoProperty`
/// never recorded, for a selection the census cannot count, and on a page
/// whose rows carry the total, which only its index branch counts.
fn geo_cover(source: &PageSource<'_>, geo: &CompiledGeoQuery, total: CountPolicy) -> Option<WalkCover> {
    let budget = u64::from(GEO_SHORT_WALK) + u64::from(GEO_CONTINUED_WALK);
    match (GeoTarget::of(geo, &source.names.attributes), total) {
        (GeoTarget::Instances(_), CountPolicy::Omit) => WalkCover::of(source, budget),
        (GeoTarget::Instances(_), CountPolicy::Emit) | (GeoTarget::Location(_) | GeoTarget::Unrecorded, CountPolicy::Emit | CountPolicy::Omit) => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        entity_total::EntityTotal,
        geo_page_fixtures::{
            OBSERVATION_SPACE,
            built,
            envelope_reading,
            filtered,
            first_page,
            iri,
            past_first_sensor,
            reference_reading,
            sensors_near_point,
            sensors_within_square,
        },
    };
    use andromeda_ngsi_ld_query::{count_policy::CountPolicy, entity::compiled::CompiledEntityQuery};
    use andromeda_postgresql_query::geo_reference::ReferenceReading;
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, statement_planning::StatementPlanning};
    use pretty_assertions::assert_eq;

    /// The short walk probes the first 200 Sensors, the continued walk the
    /// next 2 000 once 10 of them match, the index reads the box hits of the
    /// Sensors and walks the Sensors narrowed to them, each probed behind its
    /// fence, and the full walk probes every Sensor. The hoisted `location`
    /// carries the types beside the geometry, so the page reads no census.
    #[test]
    fn a_geo_page_walks_the_type_members_and_probes_each_for_the_relation() {
        assert_statement_snapshot!(
            "geo-page-a-geo-page-walks-the-type-members-and-probes-each-for-the-relation",
            built(&sensors_within_square(), &first_page(), CountPolicy::Omit).select
        );
    }

    /// The walk reads `entities` alone, since the probe reads each Entity's
    /// own instances and no other filter reads the search row, and the index
    /// reads every box hit, of every type, with no fence.
    #[test]
    fn a_geo_page_without_a_type_walks_every_entity_in_identifier_order() {
        let mut query = sensors_within_square();
        query.selection.selectors = Vec::new();
        assert_statement_snapshot!(
            "geo-page-a-geo-page-without-a-type-walks-every-entity-in-identifier-order",
            built(&query, &first_page(), CountPolicy::Omit).select
        );
    }

    #[test]
    fn attrs_beside_a_geo_query_are_read_from_the_search_row_of_each_walked_member() {
        let mut query = sensors_within_square();
        query.selection.attrs = vec![iri("temperature")];
        assert_statement_snapshot!(
            "geo-page-attrs-beside-a-geo-query-are-read-from-the-search-row-of-each-walked-member",
            built(&query, &first_page(), CountPolicy::Omit).select
        );
    }

    /// No index answers `!=`, so the walks probe `q` beside the relation and
    /// the index branch probes it on each box hit it walks.
    #[test]
    fn an_unkeyed_q_is_probed_beside_the_relation_and_filters_the_index_branch() {
        let query = filtered(sensors_within_square(), "\"https://example.com/status\"!=\"fail\"");
        assert_statement_snapshot!(
            "geo-page-an-unkeyed-q-is-probed-beside-the-relation-and-filters-the-index-branch",
            built(&query, &first_page(), CountPolicy::Omit).select
        );
    }

    /// The box hits of `observationSpace` are its instance rows, each tested
    /// for the Sensor type on the search row of its Entity, read only when the
    /// census of the Sensors, key 3, counts more than the 2 200 members both
    /// walks may visit. The full walk opens when the census fits or the box
    /// hits pass their bound.
    #[test]
    fn a_geo_page_of_a_named_geoproperty_walks_a_selection_its_walks_cover() {
        let page = built(&observed(sensors_within_square()), &first_page(), CountPolicy::Omit);
        assert_eq!(page.planning, StatementPlanning::GenericSerial);
        assert_statement_snapshot!("geo-page-a-geo-page-of-a-named-geoproperty-walks-a-selection-its-walks-cover", page.select);
    }

    #[test]
    fn a_continued_cursor_page_walks_past_its_cursor() {
        assert_statement_snapshot!(
            "geo-page-a-continued-cursor-page-walks-past-its-cursor",
            built(&sensors_within_square(), &past_first_sensor(), CountPolicy::Omit).select
        );
    }

    /// The page's branches each take one access path whatever is bound, so it
    /// runs on the sessions opened with the generic plan and without parallel
    /// workers in force, and every test of the reference reads it from a
    /// scalar subquery, evaluated once per execution. Clause 6.3.13: past a
    /// cursor the total is a count of its own, over the whole filter, planned
    /// like any other.
    #[test]
    fn a_geo_page_is_planned_once_per_connection() {
        let uncounted = built(&sensors_within_square(), &first_page(), CountPolicy::Omit);
        assert_eq!(uncounted.planning, StatementPlanning::GenericSerial);
        assert_eq!(reference_reading(&uncounted.select), ReferenceReading::Once);
        assert!(matches!(uncounted.total, EntityTotal::Omitted));
        let counted = built(&sensors_within_square(), &past_first_sensor(), CountPolicy::Emit);
        assert_eq!(counted.planning, StatementPlanning::GenericSerial);
        assert_eq!(reference_reading(&counted.select), ReferenceReading::Once);
        assert_eq!(counted.total_planning, StatementPlanning::Cached);
        let EntityTotal::Counted(total) = counted.total else {
            panic!("past a cursor the total is a count of its own");
        };
        assert_eq!(reference_reading(&total.count), ReferenceReading::Inline);
    }

    /// The box hits and the probes of a named `GeoProperty` read its
    /// instance rows, and every test of the reference among them reads it
    /// once.
    #[test]
    fn a_geo_page_of_a_custom_geoproperty_is_planned_once_per_connection() {
        let mut query = sensors_within_square();
        query.selection.geo.as_mut().expect("a geo-query").geoproperty = OBSERVATION_SPACE.parse().expect("valid attribute name");
        let page = built(&query, &first_page(), CountPolicy::Omit);
        assert_eq!(page.planning, StatementPlanning::GenericSerial);
        assert_eq!(reference_reading(&page.select), ReferenceReading::Once);
    }

    /// The page reads the census of the Sensors, key 3, against the 2 200
    /// members both walks may visit before it reads the box hits, and opens
    /// its full walk when the census fits or the box hits pass their bound.
    #[test]
    fn a_continued_geo_page_of_a_named_geoproperty_keeps_its_census_gate() {
        let page = built(&observed(sensors_within_square()), &past_first_sensor(), CountPolicy::Omit);
        assert_eq!(page.planning, StatementPlanning::GenericSerial);
        assert_statement_snapshot!("geo-page-a-continued-geo-page-of-a-named-geoproperty-keeps-its-census-gate", page.select);
    }

    /// A selection of every type has no census to weigh, so its box hits are
    /// read as on `location`.
    #[test]
    fn a_geo_page_of_a_named_geoproperty_without_a_type_reads_its_box_hits() {
        let mut query = observed(sensors_within_square());
        query.selection.selectors = Vec::new();
        assert_statement_snapshot!(
            "geo-page-a-geo-page-of-a-named-geoproperty-without-a-type-reads-its-box-hits",
            built(&query, &first_page(), CountPolicy::Omit).select
        );
    }

    /// `query` with its geo-query on `observationSpace`.
    fn observed(mut query: CompiledEntityQuery) -> CompiledEntityQuery {
        query.selection.geo.as_mut().expect("a geo-query").geoproperty = OBSERVATION_SPACE.parse().expect("valid attribute name");
        query
    }

    /// The box a `near` relation tests is an envelope around the reference,
    /// which a page planned once per connection builds once per execution and
    /// a page planned with its values spells into its test.
    #[test]
    fn the_envelope_of_a_near_page_is_read_as_its_reference_is() {
        let generic = built(&sensors_near_point(), &first_page(), CountPolicy::Omit);
        assert_eq!(generic.planning, StatementPlanning::GenericSerial);
        assert_eq!(envelope_reading(&generic.select), ReferenceReading::Once);
        assert_eq!(reference_reading(&generic.select), ReferenceReading::Once);
        let counted = built(&sensors_near_point(), &first_page(), CountPolicy::Emit);
        assert_eq!(counted.planning, StatementPlanning::Cached);
        assert_eq!(envelope_reading(&counted.select), ReferenceReading::Inline);
        assert_eq!(reference_reading(&counted.select), ReferenceReading::Inline);
    }
}
