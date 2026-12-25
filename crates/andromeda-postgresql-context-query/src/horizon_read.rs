//! The read of the matches nearest an `orderFrom` reference, which bounds the
//! distance within which the window of a page ordered by distance from it
//! lies (clause 4.23.1).
//!
//! The read walks the location rows of located Entities in the order of the
//! hoisted `location`'s spatial index, nearest the reference first. The walk
//! keeps only the rows that pass what the selection tests there: a standing
//! `location`, the box test of the reach of a geo-query on `location`, the
//! selectors' types on the location row's copy of them, and the carriers of
//! `attrs` and the `scopeQ` on the search row, joined only for them. It probes
//! each kept row for the page's whole filter, the Entity
//! looked up by its key behind `OFFSET 0`, measures each match with the page's
//! own distance key, and stops at the `need` matches the window has. Beside a
//! geo-query on `location` it probes the first rows the relation passes
//! nearest first by that measure.
//! It answers how many it kept and the farthest distance among them. When it
//! kept `need`, that distance is the horizon the page is narrowed to
//! ([`OrderingReach`](andromeda_postgresql_query::ordering::ordering_reach::OrderingReach));
//! otherwise the page sorts the whole selection, as it must when the window
//! reaches past every measured match.
//!
//! Two bounds keep the read from costing more than the sort it spares:
//!
//! 1. The walk visits at most [`WALK_PER_NEED`] rows per needed match, and
//!    never more than [`NEAREST_SCAN_BOUND`] ([`walk_bound`]). A selection
//!    holding fewer of the rows nearest the reference than that leaves the
//!    walk short, and the page sorts the whole selection.
//! 2. A selection whose selectors each name a type is read only when the
//!    census counts more Entities of those types than [`whole_sort_bound`]:
//!    ten times the window, and never fewer than 2 000. At or below it the
//!    whole selection sorts in about the rows a read and its narrowed page
//!    would read together (the walk at least `need`, the page two to three
//!    times `need`), and a walk that misses would add itself to that sort.
//!    The census count is the gate of a one-time filter, so a small
//!    selection's read walks no row.
//!
//! The reach of the geo-query keeps the walk off the rows nearest the
//! reference that no match can lie on, which a geo-query centred away from
//! the `orderFrom` reference would otherwise fill the walk with until it
//! stops short. It is the box test every page narrows the geo-query's hoisted
//! instances by ([`location_in_reach`]). One rectangle, a `near` around a
//! point, is a condition the spatial index serves beside its distance order;
//! several, such as the strips around a `disjoint` exclusion, filter the rows
//! the index yields. The test reads the hoisted default instance alone, so a
//! match carried by a `datasetId` instance of `location` alone is passed
//! over: the walk keeps fewer matches, never a row that does not match. Each
//! row the walk yields is judged by the geo-query's relation on that hoisted
//! instance before the probe looks its Entity up ([`location_meets`]), so a
//! row in a corner of the reach's box that the relation excludes costs no
//! lookup. The walk's bound still counts every row the box test passes.
//!
//! The index order is a planar distance in degrees between boxes. It decides
//! how soon `need` matches are found and which, and nothing else: any `need`
//! measured matches bound the window, whichever they are, and the page is the
//! plain page's however the horizon was found
//! ([`nearest_page`](crate::nearest_page)). Neither bound nor the reach
//! changes that: each only decides whether the read answers a horizon at all.
//!
//! The read takes one access path whatever the reference: the spatial index
//! ordered by the distance to it, which a parameter or a value read once per
//! execution orders as well as a constant. It is planned once per connection
//! without its values and run without parallel workers, as a statement gated
//! by a one-time filter is, and reads the reference once per execution
//! ([`ReferenceReading::under`]).

use crate::{
    carried_names::attrs_carriers,
    census_total::{census_count, covering_type_keys},
    entity_conditions::{GeoFilter, QFilter, all_of, build_entity_conditions, scope_paths_condition},
    entity_relations::EntityRelations,
    nearest_matches::{NearestWalk, nearest_matches},
    page_shape::{carried_on_rows, keyed_terms},
    passed_over_planning::passed_over_planning,
    selector_predicate::search_row_types,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    entity::compiled::CompiledEntityQuery,
    entity_selection::{ConsideredEntities, EntitySelection},
    ordering::{expanded_ordering_target::ExpandedOrderingTarget, ordering_direction::OrderingDirection},
    page_window::{PageStart, PageWindow},
    standing_instant::StandingInstant,
};
use andromeda_ngsi_ld_vocabulary::expanded::properties::LOCATION;
use andromeda_postgresql_branch::schema_iden;
use andromeda_postgresql_query::{
    entity_row_refs::EntityRowRefs,
    error::RenderError,
    geo_reference::{GeoReference, ReferenceReading},
    ordering::nearest_location::{location_in_reach, location_meets, nearest_location_distance, nearest_location_order, standing_location},
    query_names::QueryNames,
};
use andromeda_postgresql_schema::current::{EntityLocation, EntitySearch};
use andromeda_postgresql_seaquery::{literal::int_literal, scalar_subquery::scalar_subquery, statement_planning::StatementPlanning};
use sea_query::{Condition, DynIden, Expr, ExprTrait, Iden, JoinType, Order, Query, SelectStatement, SimpleExpr};
use std::iter::once;

/// The most location rows the read walks nearest first, whatever the window.
pub const NEAREST_SCAN_BOUND: u64 = 10_000;

/// The most location rows the read walks per match the window needs.
pub const WALK_PER_NEED: u64 = 50;

/// The selection, in rows per match the window needs, that the page sorts
/// whole rather than first reading its nearest matches.
pub const WHOLE_SORT_PER_NEED: u64 = 10;

/// The selection the page sorts whole whatever the window.
pub const WHOLE_SORT_FLOOR: u64 = 2_000;

/// Column name the read answers how many measured matches it kept under.
pub const MATCHED_COLUMN: &str = "matched";

/// Column name the read answers the farthest distance among them under, in
/// metres; `NULL` when it kept none.
pub const FARTHEST_COLUMN: &str = "farthest";

/// How the read is planned where its `q` passes over no linked entity
/// ([`passed_over_planning`]).
const HORIZON_PLANNING: StatementPlanning = StatementPlanning::GenericSerial;

/// The location rows the read walks nearest first.
#[derive(Iden, Clone, Copy)]
#[iden = "nearest"]
pub(crate) struct Nearest;

/// The search row of each walked location row, joined for the carriers of
/// `attrs` and the `scopeQ`.
#[derive(Iden, Clone, Copy)]
#[iden = "nearest_search"]
struct NearestSearch;

/// The read of a page's nearest matches, and how many the window needs.
pub struct HorizonRead {
    /// The statement, answering [`MATCHED_COLUMN`] and [`FARTHEST_COLUMN`]
    /// in one row.
    pub select: SelectStatement,
    /// How PostgreSQL may plan and run `select`.
    pub planning: StatementPlanning,
    /// The rows the window needs: its offset and its limit.
    pub need: u64,
}

/// The most search rows the read walks for a window needing `need` matches:
/// [`WALK_PER_NEED`] per match, at most [`NEAREST_SCAN_BOUND`].
#[must_use]
pub const fn walk_bound(need: u64) -> u64 {
    let per_need = need.saturating_mul(WALK_PER_NEED);
    if per_need < NEAREST_SCAN_BOUND { per_need } else { NEAREST_SCAN_BOUND }
}

/// The census count at or below which a selection by type is sorted whole for
/// a window needing `need` matches: [`WHOLE_SORT_PER_NEED`] per match, at
/// least [`WHOLE_SORT_FLOOR`].
#[must_use]
pub const fn whole_sort_bound(need: u64) -> u64 {
    let per_need = need.saturating_mul(WHOLE_SORT_PER_NEED);
    if per_need > WHOLE_SORT_FLOOR { per_need } else { WHOLE_SORT_FLOOR }
}

/// The rows the window of a page of `query` over `window`, whose total
/// `count` asks for, needs when a read of its nearest matches serves it: an
/// offset window of at least one row ending within [`NEAREST_SCAN_BOUND`]
/// that carries no total, over a selection that considers some Entity,
/// ordered first by distance from an `orderFrom` reference to the default
/// `location`, nearest first.
///
/// Farthest first has no index order, and a custom `GeoProperty` is measured
/// to the nearest of its instance rows, which the search row's index does not
/// hold, so both keep the plain page.
pub(crate) fn nearest_need(query: &CompiledEntityQuery, window: &PageWindow, count: CountPolicy) -> Option<u64> {
    let need = match window.start {
        PageStart::Offset(_) => window.need(),
        PageStart::Cursor(_) => return None,
    };
    let bounded = window.limit > 0 && need <= NEAREST_SCAN_BOUND;
    let uncounted = match carried_on_rows(count, window) {
        CountPolicy::Emit => false,
        CountPolicy::Omit => true,
    };
    let considered = match query.selection.considered {
        ConsideredEntities::Selected => true,
        ConsideredEntities::NoEntity => false,
    };
    let first = query.ordering.terms.first()?;
    let nearest_location = matches!(first.direction, OrderingDirection::DistAsc)
        && match &first.target {
            ExpandedOrderingTarget::Attribute(path) => path.is_simple() && path.attribute.as_str() == LOCATION.as_str(),
            ExpandedOrderingTarget::Id
            | ExpandedOrderingTarget::Type
            | ExpandedOrderingTarget::Scope
            | ExpandedOrderingTarget::CreatedAt
            | ExpandedOrderingTarget::ModifiedAt => false,
        };
    (bounded && uncounted && considered && nearest_location && query.ordering.geometry.is_some()).then_some(need)
}

/// The read of the nearest matches of the page of `query` over `window`,
/// whose total `count` asks for, in the branch `target` names, when the page
/// is one it serves ([`nearest_need`]), no keyed page cuts it, and its
/// selection may hold an Entity.
///
/// # Errors
///
/// Returns [`RenderError::ReferenceGeometryEncoding`] when the `orderFrom`
/// reference or the geo-query's has no EWKB spelling the store can bind, and
/// fails as rendering the page's filter fails.
pub fn horizon_read(
    target: &ContextTarget,
    query: &CompiledEntityQuery,
    window: &PageWindow,
    count: CountPolicy,
    names: &QueryNames,
) -> Result<Option<HorizonRead>, RenderError> {
    let (Some(need), Some(origin)) = (nearest_need(query, window, count), query.ordering.geometry.as_ref()) else {
        return Ok(None);
    };
    let schema = schema_iden(target);
    let standing = query.selection.standing;
    let relations = EntityRelations::for_query(query, &names.types, schema.as_ref());
    if keyed_terms(query, names, &relations.rows(schema.clone(), standing)).is_some() {
        return Ok(None);
    }
    let gate = match covering_type_keys(query, names) {
        Some(keys) if keys.is_empty() => return Ok(None),
        Some(keys) => Some(scalar_subquery(census_count(&keys, schema.as_ref())).gt(whole_sort_bound(need))),
        None => None,
    };
    let planning = passed_over_planning(HORIZON_PLANNING, &query.selection);
    let reading = ReferenceReading::under(planning);
    let nearest = EntityRowRefs::aliased(schema.clone(), Nearest, NearestSearch)
        .located_by(Nearest)
        .standing_at(standing);
    let reference = GeoReference::new(&origin.geometry, reading);
    let mut scan = Query::select();
    scan.columns([EntityLocation::EntityKey, EntityLocation::Location, EntityLocation::LocationExpiresAt].map(|column| (Nearest, column)))
        .from_as(nearest.table(EntityLocation::Table), Nearest);
    if reads_search_row(&query.selection) {
        scan.join_as(
            JoinType::Join,
            nearest.table(EntitySearch::Table),
            NearestSearch,
            Expr::col((NearestSearch, EntitySearch::EntityKey)).equals((Nearest, EntityLocation::EntityKey)),
        );
    }
    scan.cond_where(walked(query, names, &nearest, reading))
        .order_by_expr(nearest_location_order(&nearest, &reference)?, Order::Asc)
        .limit(walk_bound(need));
    if let Some(gate) = gate {
        scan.and_where(gate);
    }
    let walk = NearestWalk {
        walk: scan.take(),
        measure: nearest_location_distance(&nearest, &reference)?,
        relation: geo_relation(&query.selection, &nearest, reading)?,
        probe: probe(query, names, schema.as_ref(), standing, reading)?,
    };
    Ok(Some(HorizonRead {
        select: nearest_matches(walk, need),
        planning,
        need,
    }))
}

/// Whether the walk of `selection` joins the search row of each location
/// row: for the carriers of `attrs` or a `scopeQ`, which the location row does
/// not hold. The types are read from the location row's copy.
const fn reads_search_row(selection: &EntitySelection) -> bool {
    !selection.attrs.is_empty() || selection.scope_q.is_some()
}

/// The location rows `nearest` names that the walk keeps: a standing
/// `location` in the reach of a geo-query on it ([`geo_reach`]), the
/// selectors' types as the location row's copy holds them, and the carriers
/// of `attrs` and the `scopeQ` of `query` as the joined search row holds them.
/// The probe decides each row it keeps.
fn walked(query: &CompiledEntityQuery, names: &QueryNames, nearest: &EntityRowRefs, reading: ReferenceReading) -> Condition {
    let selection = &query.selection;
    all_of(
        once(Condition::all().add(standing_location(nearest)))
            .chain(geo_reach(selection, nearest, reading))
            .chain(search_row_types(selection, nearest, &names.types))
            .chain(attrs_carriers(selection, names, nearest))
            .chain(selection.scope_q.as_ref().map(|scope_q| scope_paths_condition(scope_q, NearestSearch))),
    )
}

/// The box test of the reach of `selection`'s geo-query on the hoisted
/// `location` of the location row `nearest` names, its reference read as
/// `reading` says, or `None` when the selection has no geo-query, the
/// geo-query targets another `GeoProperty`, whose instances the location row
/// does not hold, or no box bounds what its relation matches.
fn geo_reach(selection: &EntitySelection, nearest: &EntityRowRefs, reading: ReferenceReading) -> Option<Condition> {
    let geo = selection.location_geo()?;
    location_in_reach(nearest, &geo.georel, &GeoReference::new(geo.geometry(), reading)).map(|reach| Condition::all().add(reach))
}

/// The relation of `selection`'s geo-query judged on the hoisted `location`
/// of the walked row `nearest` names, its reference read as `reading` says,
/// or `None` when the selection has no geo-query or the geo-query targets
/// another `GeoProperty`, whose instances the search row does not hold.
///
/// # Errors
///
/// Fails as [`location_meets`] does: a reference with no EWKB spelling, or
/// `georel=near` naming no distance.
fn geo_relation(selection: &EntitySelection, nearest: &EntityRowRefs, reading: ReferenceReading) -> Result<Option<SimpleExpr>, RenderError> {
    selection
        .location_geo()
        .map(|geo| location_meets(nearest, &geo.georel, &GeoReference::new(geo.geometry(), reading)))
        .transpose()
}

/// `SELECT 1` when the Entity of the walked row matches the whole filter of
/// `query`, its `entities` row looked up by key in the branch `schema` and
/// standing at `standing`, behind `OFFSET 0`, which the planner can neither
/// merge into the walk nor turn into a join.
///
/// # Errors
///
/// Fails as rendering the filter fails: a geo-query's reference with no EWKB
/// spelling, or `georel=near` naming no distance.
fn probe(
    query: &CompiledEntityQuery,
    names: &QueryNames,
    schema: Option<&DynIden>,
    standing: StandingInstant,
    reading: ReferenceReading,
) -> Result<SelectStatement, RenderError> {
    let relations = EntityRelations::for_probe();
    let rows = relations.rows(schema.cloned(), standing);
    let condition = build_entity_conditions(query, names, &rows, &relations.source, QFilter::Whole, GeoFilter::Probed, reading)?;
    let walked = rows.entity_key_column().equals((Nearest, EntityLocation::EntityKey));
    let mut probe = Query::select();
    probe.expr(int_literal(1));
    relations.apply_from(&mut probe, schema, standing);
    probe.cond_where(condition).and_where(walked).offset(0);
    Ok(probe.take())
}

#[cfg(test)]
mod tests {
    use crate::{
        geo_page_fixtures::{
            OBSERVATION_SPACE,
            by_distance,
            filtered,
            iri,
            names,
            ordering_term,
            own_value,
            past_first_sensor,
            sensors,
            sensors_near_point,
            sensors_within_square,
        },
        horizon_read::{HorizonRead, horizon_read, nearest_need, walk_bound, whole_sort_bound},
        nearest_matches::MEASURED_FIRST_PER_NEED,
    };
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_ngsi_ld_geometry::{distance_horizon::DistanceHorizon, geo_rel::GeoRel};
    use andromeda_ngsi_ld_query::{
        count_policy::CountPolicy,
        entity::compiled::CompiledEntityQuery,
        entity_constraint::EntityConstraint,
        entity_selection::{ConsideredEntities, EntitySelection},
        name_stage::Expanded,
        ordering::ordering_direction::OrderingDirection,
        page_window::PageWindow,
        scope::scope_query::ScopeQuery,
        type_selection::TypeSelection,
    };
    use andromeda_postgresql_query::ordering::ordering_reach::OrderingReach;
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, statement_planning::StatementPlanning};
    use pretty_assertions::assert_eq;
    use sea_query::PostgresQueryBuilder;

    /// The page of 21, the client's 20 and the one past them.
    fn first_twenty() -> PageWindow {
        PageWindow::offset(21, 0)
    }

    /// The box test on the walked row's hoisted `location`.
    const WALKED_BOX_TEST: &str = "COALESCE(\"nearest\".\"location_reach\", \"nearest\".\"location\") &&";

    /// The relation of `near` judged on the walked row's hoisted `location`.
    const WALKED_RELATION: &str = "_ST_DWithin(\"nearest\".\"location\"::geography";

    fn read_of(query: &CompiledEntityQuery, window: &PageWindow, count: CountPolicy) -> Option<HorizonRead> {
        horizon_read(&ContextTarget::Live, query, window, count, &names()).expect("valid entity query")
    }

    fn sql(read: &HorizonRead) -> String {
        read.select.to_string(PostgresQueryBuilder)
    }

    /// The Entities `selectors` select, ordered nearest the reference first.
    fn selected_by(selectors: Vec<EntityConstraint<Expanded>>) -> CompiledEntityQuery {
        let mut query = by_distance(sensors(), OrderingDirection::DistAsc);
        query.selection = EntitySelection::builder().selectors(selectors).build();
        query
    }

    #[test]
    fn a_first_ascending_distance_term_takes_a_nearest_read_planned_once_per_connection() {
        let query = by_distance(sensors(), OrderingDirection::DistAsc);
        assert_eq!(nearest_need(&query, &first_twenty(), CountPolicy::Omit), Some(21));
        let read = read_of(&query, &first_twenty(), CountPolicy::Omit).expect("a nearest read");
        assert_eq!((read.need, read.planning), (21, StatementPlanning::GenericSerial));
    }

    /// Farthest first has no index order, a counted page carries its total,
    /// a distance term after another term sorts by that term first, and a
    /// custom `GeoProperty` is measured to the nearest of its instance rows.
    #[test]
    fn a_descending_distance_a_counted_page_a_later_distance_term_or_a_custom_geoproperty_keep_the_plain_page() {
        let mut later = by_distance(sensors(), OrderingDirection::DistAsc);
        later
            .ordering
            .terms
            .insert(0, ordering_term(own_value("https://example.com/status"), OrderingDirection::Asc));
        let mut custom = by_distance(sensors(), OrderingDirection::DistAsc);
        custom.ordering.terms = vec![ordering_term(own_value(OBSERVATION_SPACE), OrderingDirection::DistAsc)];
        let pages = [
            ("farthest first", by_distance(sensors(), OrderingDirection::DistDesc), CountPolicy::Omit),
            ("counted", by_distance(sensors(), OrderingDirection::DistAsc), CountPolicy::Emit),
            ("later term", later, CountPolicy::Omit),
            ("custom GeoProperty", custom, CountPolicy::Omit),
        ];
        for (name, query, count) in pages {
            assert_eq!(nearest_need(&query, &first_twenty(), count), None, "{name}");
            assert!(read_of(&query, &first_twenty(), count).is_none(), "{name}");
        }
    }

    /// The read walks 10 000 search rows at most, so a window needing more
    /// than that many matches keeps the plain page.
    #[test]
    fn a_window_ending_past_the_bound_keeps_the_plain_page() {
        let query = by_distance(sensors(), OrderingDirection::DistAsc);
        assert_eq!(nearest_need(&query, &PageWindow::offset(2, 9_998), CountPolicy::Omit), Some(10_000));
        assert_eq!(nearest_need(&query, &PageWindow::offset(2, 9_999), CountPolicy::Omit), None);
    }

    /// A cursor walks by identifier, which no distance orders, a window of no
    /// row needs no match, and a selection of no Entity has none.
    #[test]
    fn a_cursor_window_an_empty_window_or_no_entity_takes_no_nearest_read() {
        let query = by_distance(sensors(), OrderingDirection::DistAsc);
        assert_eq!(nearest_need(&query, &past_first_sensor(), CountPolicy::Omit), None);
        assert_eq!(nearest_need(&query, &PageWindow::offset(0, 20), CountPolicy::Omit), None);
        let mut none = query;
        none.selection.considered = ConsideredEntities::NoEntity;
        assert_eq!(nearest_need(&none, &first_twenty(), CountPolicy::Omit), None);
    }

    #[test]
    fn a_keyed_term_keeps_its_keyed_page_without_a_nearest_read() {
        let query = by_distance(filtered(sensors(), "\"https://example.com/status\"==\"fail\""), OrderingDirection::DistAsc);
        assert!(read_of(&query, &first_twenty(), CountPolicy::Omit).is_none());
    }

    /// 50 rows per needed match: 1 050 for a first page of 20 and the one
    /// past it, the 10 000 bound from a need of 200 on.
    #[test]
    fn the_walk_stops_at_fifty_rows_per_needed_match_and_at_the_scan_bound() {
        assert_eq!([1, 21, 199, 200, 10_000].map(walk_bound), [50, 1_050, 9_950, 10_000, 10_000]);
        let read = read_of(&by_distance(sensors(), OrderingDirection::DistAsc), &first_twenty(), CountPolicy::Omit).expect("a nearest read");
        assert!(sql(&read).contains("LIMIT 1050"), "{}", sql(&read));
        let deep = read_of(
            &by_distance(sensors(), OrderingDirection::DistAsc),
            &PageWindow::offset(21, 979),
            CountPolicy::Omit,
        )
        .expect("a nearest read");
        assert!(sql(&deep).contains("LIMIT 10000"), "{}", sql(&deep));
    }

    /// Ten rows per needed match, never fewer than 2 000: a first page of 20
    /// reads its nearest matches only beside more than 2 000 Entities of its
    /// types, a page needing 1 000 beside more than 10 000.
    #[test]
    fn a_selection_the_census_counts_at_most_the_whole_sort_bound_is_sorted_whole() {
        assert_eq!([1, 21, 200, 201, 1_000].map(whole_sort_bound), [2_000, 2_000, 2_000, 2_010, 10_000]);
        let read = read_of(&by_distance(sensors(), OrderingDirection::DistAsc), &first_twenty(), CountPolicy::Omit).expect("a nearest read");
        assert!(
            sql(&read).contains("FROM \"entity_type_census\" WHERE \"entity_type_name_key\" IN (3)) > 2000"),
            "{}",
            sql(&read)
        );
        let deep = read_of(
            &by_distance(sensors(), OrderingDirection::DistAsc),
            &PageWindow::offset(21, 979),
            CountPolicy::Omit,
        )
        .expect("a nearest read");
        assert!(sql(&deep).contains(") > 10000"), "{}", sql(&deep));
    }

    /// A selector without a type admits Entities of every type, which no
    /// census bounds, so the read walks ungated and tests no type.
    #[test]
    fn a_selection_without_a_type_is_read_without_a_census_gate() {
        let query = selected_by(vec![
            EntityConstraint::builder()
                .type_selection(Some(TypeSelection::single(iri("Sensor").into())))
                .build(),
            EntityConstraint::builder()
                .ids(vec!["urn:ngsi-ld:Sensor:1".parse().expect("valid identifier")])
                .build(),
        ]);
        let read = read_of(&query, &first_twenty(), CountPolicy::Omit).expect("a nearest read");
        assert!(!sql(&read).contains("entity_type_census"), "{}", sql(&read));
        assert!(!sql(&read).contains("\"nearest\".\"entity_type_name_keys\""), "{}", sql(&read));
    }

    /// Types the dictionary never recorded have no Entity, so the page is
    /// answered without a read of its nearest matches.
    #[test]
    fn a_selection_of_unrecorded_types_takes_no_nearest_read() {
        let query = selected_by(vec![
            EntityConstraint::builder()
                .type_selection(Some(TypeSelection::single(iri("Beacon").into())))
                .build(),
        ]);
        assert!(read_of(&query, &first_twenty(), CountPolicy::Omit).is_none());
    }

    /// The walk tests the type, the standing `location` and the census gate on
    /// the search row, and measures only the matches the probe keeps.
    #[test]
    fn the_horizon_read_walks_located_rows_in_index_distance_order() {
        let read = read_of(&by_distance(sensors(), OrderingDirection::DistAsc), &first_twenty(), CountPolicy::Omit).expect("a nearest read");
        assert_statement_snapshot!("horizon-read-the-horizon-read-walks-located-rows-in-index-distance-order", read.select);
    }

    /// The walk keeps the location rows whose hoisted `location` box meets the
    /// envelope of the 5 km `near`, beside the distance order, judges the
    /// circle on each row it yields, and probes the geo-query on each Entity
    /// left by its key, its reference read once per execution as the read is
    /// planned without its values.
    #[test]
    fn the_horizon_read_tests_the_near_reach_on_each_walked_search_row() {
        let read = read_of(
            &by_distance(sensors_near_point(), OrderingDirection::DistAsc),
            &first_twenty(),
            CountPolicy::Omit,
        )
        .expect("a nearest read");
        assert_statement_snapshot!("horizon-read-the-horizon-read-tests-the-near-reach-on-each-walked-search-row", read.select);
    }

    /// Beside a `near` the read measures the first 42 walked rows the circle
    /// passes, twice the 21 the window needs, probes them nearest first and
    /// then the rest of the walk in its order, and stops at 21 matches, the
    /// farthest of which is the horizon.
    #[test]
    fn a_horizon_read_beside_a_geo_query_probes_the_first_twice_the_need_passing_rows_nearest_first() {
        let read = read_of(
            &by_distance(sensors_near_point(), OrderingDirection::DistAsc),
            &first_twenty(),
            CountPolicy::Omit,
        )
        .expect("a nearest read");
        let first = read.need * MEASURED_FIRST_PER_NEED;
        assert_eq!((read.need, first), (21, 42));
        let rendered = sql(&read);
        for part in [
            "MATERIALIZED (SELECT \"nearest\".\"entity_key\", (CASE".to_owned(),
            format!("FROM \"nearest_passing\" LIMIT {first}) AS \"first_passing\" ORDER BY \"first_passing\".\"measured\" ASC"),
            format!("UNION ALL (SELECT * FROM \"nearest_passing\" OFFSET {first})"),
            "ON TRUE LIMIT 21) AS \"nearest_matches\"".to_owned(),
            "MAX(\"nearest_matches\".\"measured\") AS \"farthest\"".to_owned(),
        ] {
            assert!(rendered.contains(&part), "{part} missing from {rendered}");
        }
    }

    /// No relation is judged on the walked row without a geo-query, so the
    /// read probes the rows in the walk's order and stops at the need.
    #[test]
    fn a_horizon_read_without_a_geo_query_probes_the_walk_in_its_order() {
        let read = read_of(&by_distance(sensors(), OrderingDirection::DistAsc), &first_twenty(), CountPolicy::Omit).expect("a nearest read");
        assert!(!sql(&read).contains("nearest_passing"), "{}", sql(&read));
        assert!(sql(&read).contains("ON TRUE LIMIT 21) AS \"nearest_matches\""), "{}", sql(&read));
    }

    /// A read that kept one match fewer than the window needs narrows the
    /// page to no horizon; one that kept them all narrows it to the farthest.
    #[test]
    fn a_read_keeping_fewer_matches_than_its_need_answers_no_horizon() {
        let read = read_of(
            &by_distance(sensors_near_point(), OrderingDirection::DistAsc),
            &first_twenty(),
            CountPolicy::Omit,
        )
        .expect("a nearest read");
        let need = i64::try_from(read.need).expect("a small need");
        assert_eq!(OrderingReach::read(read.need, need - 1, Some(812.0)), OrderingReach::Whole);
        assert_eq!(
            OrderingReach::read(read.need, need, Some(812.0)),
            OrderingReach::WithinHorizon(DistanceHorizon::try_from(812.0).expect("a horizon"))
        );
    }

    #[test]
    fn a_horizon_read_without_a_geo_query_tests_no_box() {
        let read = read_of(&by_distance(sensors(), OrderingDirection::DistAsc), &first_twenty(), CountPolicy::Omit).expect("a nearest read");
        assert!(!sql(&read).contains("&&"), "{}", sql(&read));
    }

    /// The location row holds the default `location` alone, so a geo-query on
    /// another `GeoProperty` is left to the probe, its box and its relation
    /// alike.
    #[test]
    fn a_geo_query_on_another_geoproperty_tests_no_box_on_the_walked_row() {
        let mut query = by_distance(sensors_near_point(), OrderingDirection::DistAsc);
        query.selection.geo.as_mut().expect("a geo-query").geoproperty = OBSERVATION_SPACE.parse().expect("valid attribute name");
        let read = read_of(&query, &first_twenty(), CountPolicy::Omit).expect("a nearest read");
        assert!(!sql(&read).contains(WALKED_BOX_TEST), "{}", sql(&read));
        assert!(!sql(&read).contains(WALKED_RELATION), "{}", sql(&read));
        let near = read_of(
            &by_distance(sensors_near_point(), OrderingDirection::DistAsc),
            &first_twenty(),
            CountPolicy::Omit,
        )
        .expect("a nearest read");
        assert!(sql(&near).contains(WALKED_BOX_TEST), "{}", sql(&near));
        assert!(sql(&near).contains(WALKED_RELATION), "{}", sql(&near));
    }

    /// `disjoint` from the square reaches the four strips around a box inside
    /// it, tested as one disjunction on the walked row, and the relation
    /// itself is judged on each row the walk yields.
    #[test]
    fn a_disjoint_reach_is_a_filter_not_an_index_condition() {
        let mut query = by_distance(sensors_within_square(), OrderingDirection::DistAsc);
        query.selection.geo.as_mut().expect("a geo-query").georel = GeoRel::Disjoint;
        let read = read_of(&query, &first_twenty(), CountPolicy::Omit).expect("a nearest read");
        assert_statement_snapshot!("horizon-read-a-disjoint-reach-is-a-filter-not-an-index-condition", read.select);
    }

    /// `attrs` and `scopeQ` are tested on the walked search row before the
    /// probe, which decides each Entity in full.
    #[test]
    fn a_horizon_read_tests_attrs_and_scope_on_the_walked_search_row() {
        let mut query = by_distance(sensors(), OrderingDirection::DistAsc);
        query.selection.attrs = vec![iri("calibration")];
        query.selection.scope_q = Some("/Madrid/#".parse::<ScopeQuery>().expect("valid scope query"));
        let read = read_of(&query, &first_twenty(), CountPolicy::Omit).expect("a nearest read");
        assert_statement_snapshot!("horizon-read-a-horizon-read-tests-attrs-and-scope-on-the-walked-search-row", read.select);
    }
}
