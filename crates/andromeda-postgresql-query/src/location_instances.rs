//! A geo-query against every instance of an entity's default `location`.
//!
//! Clause 5.7.2.4: "if there are multiple instances of the `GeoProperty` on which
//! the geoquery is based, it is sufficient if any of these instances meets the
//! geospatial restrictions". `location` is held in two places. Its default
//! instance (the one carrying no `datasetId`, or the first when every one
//! carries one, clause 4.5.16.1) is hoisted into the dedicated
//! `entity_search.location` columns, whose `GiST` indexes serve the common
//! single-instance entity. Every instance, the default one included, is also a
//! `current_attributes` row. The relation is therefore evaluated as the
//! union of two index-driven arms:
//!
//! - the hoisted default instance, through `idx_entity_search_location`, or,
//!   when an in-memory spatial index already named every candidate default
//!   instance, through those candidates, looked up by identifier;
//! - every instance carrying a `datasetId`, through
//!   `idx_ca_dataset_value_geometry`, which holds no other instance: a box
//!   that holds thousands of default instances reads none of them twice.
//!
//! Each arm tests the box its index keys, the instance's great-circle reach
//! first, then the selection's types on the instances that pass it
//! ([`GeoArm`]). The candidates' box test reads no index, so the planner never
//! scans the spatial index beside them. The arm takes an index's candidates
//! only when they are every one, read from an end of the identifier order,
//! and number a few dozen at most
//! ([`OrderedCandidates::looked_up`](andromeda_ngsi_ld_query::geo::default_location_narrowing::OrderedCandidates::looked_up)),
//! since past them the scan reads less. A prefix of the candidates, or the
//! candidates of a page continued past a cursor, which a page reading them in
//! order merges with the `datasetId` matches within the same identifiers
//! ([`dataset_matches`]), narrow no arm, since the arm answers for every
//! identifier and a total is among its readers.
//!
//! Each arm excludes an instance past its own clause 4.22 `expiresAt`: the
//! hoisted arm through `entity_search.location_expires_at`, the default
//! instance's own expiry, and the instance arm through the row's `expires_at`.
//!
//! The arms are read three ways. [`location_candidates`] is their union of
//! box hits of the selection's types, for a page that reads them as
//! candidates and probes each Entity it walks for the relation.
//! [`any_location_instance`] is the semi-join a statement filters by: the same
//! box hits, judged by the exact relation. An entity is in the answer when
//! either arm finds one of its instances. The statement reads the union once
//! per entity and in `entity_key` order: a wide geo-query matches tens of
//! thousands of entities, and the statement probes the entity tables' primary
//! keys for each, which stay local in key order and land at random in the
//! hash order the planner otherwise deduplicates them in.
//! [`location_probe`] tests one entity's instances, looked up by its key: the
//! hoisted default instance through the search row's primary key, the
//! `datasetId` instances through `idx_ca_entity_geometry`. An arm and its
//! probe read the instances under one restriction and judge them by one box
//! test and one relation, so the two cannot judge an instance differently.
//! The probe tests the box without its index, since an indexable box test
//! lets the planner AND a geometry `GiST` into each per-entity primary-key
//! lookup. It reads no in-memory narrowing either: the narrowing only names
//! the entities the store re-verifies, and the probe judges the entity's own
//! instance exactly.

use crate::{
    attribute_instance_correlation::{existence_marker, instance_stored_geometry},
    entity_row_refs::EntityRowRefs,
    error::RenderError,
    geo_arm::{ArmRead, ArmRelation, GeoArm},
    geo_predicate::restriction,
    geo_reference::{GeoReference, ReferenceReading},
    identifier_reach::IdentifierReach,
    judgement::Judgement,
    selected_types::SelectedTypes,
    standing_instant::instant_of,
    stored_geometry::BoxIndexing,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::{
    geo::{compiled_geo_query::CompiledGeoQuery, default_location_narrowing::DefaultLocationNarrowing},
    standing_instant::StandingInstant,
};
use andromeda_postgresql_schema::current::{CurrentAttributes, Entities, EntitySearch};
use andromeda_postgresql_seaquery::{literal::false_literal, pg_array::is_any_of};
use andromeda_postgresql_stored_form::{default_instance::is_named_instance, expiry::unexpired, hoisted_instance::is_unhoisted};
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::{Alias, Condition, Expr as SeaExpr, ExprTrait, JoinType, Order, Query, SelectStatement, UnionType};

/// Alias the hoisted-instance arm reads `entity_search` under.
const DEFAULT_ALIAS: &str = "geo_default";

/// Alias the hoisted-instance arm reads `entities` under when it is restricted
/// to an index's candidates.
const CANDIDATE_ALIAS: &str = "geo_candidate";

/// Alias the `datasetId`-instance arm reads `current_attributes` under.
const INSTANCE_ALIAS: &str = "geo_location_instance";

/// Alias the union of the arms is read under.
const MATCHED_ALIAS: &str = "geo_matched";

/// Alias the `datasetId` matches of a page reading an index's candidates are
/// read under.
const DATASET_MATCHED_ALIAS: &str = "geo_dataset_matched";

/// Alias the `entities` row of each `datasetId` match is read under.
const DATASET_ENTITY_ALIAS: &str = "geo_dataset_entity";

/// The entities one of whose `location` instances meets `geo`, each arm's
/// box hits tested for `types` before the relation runs on them, the
/// reference read as `reading` says.
///
/// `location_key` is the `attribute_names` key of `location`, or `None` when
/// the dictionary has never recorded it, in which case no instance row exists
/// and only the hoisted arm is read.
///
/// # Errors
///
/// Returns [`RenderError`] exactly as [`restriction`] does.
pub fn any_location_instance(
    geo: &CompiledGeoQuery,
    rows: &EntityRowRefs,
    default_location: &DefaultLocationNarrowing,
    location_key: Option<AttributeNameKey>,
    types: Option<&SelectedTypes<'_>>,
    reading: ReferenceReading,
) -> Result<Condition, RenderError> {
    let read = ArmRead {
        geo,
        reference: GeoReference::new(geo.geometry(), reading),
        types,
        judgement: Judgement::Relation,
    };
    let Some(matching) = location_arms(read, rows, default_location, location_key)? else {
        // No arm can hold a matching instance: the index found no default
        // instance and the dictionary has never recorded `location`.
        return Ok(Condition::all().add(false_literal()));
    };
    Ok(Condition::all().add(rows.entity_key_column().in_subquery(matched_in_key_order(matching))))
}

/// The `entity_key` of every entity one of whose `location` instances has an
/// indexed box passing `geo`'s box test and is of `types`, once per such
/// instance and in no order: the `UNION ALL` of the arms' box hits, or `None`
/// when no arm can hold one because the index found no default instance and
/// the dictionary has never recorded `location`.
///
/// The box hits hold every instance meeting `geo`. `rows` names the branch
/// and the instant the arms read; nothing correlates to it. `location_key`
/// is as [`any_location_instance`] takes it, and the reference is read as
/// `reading` says.
///
/// # Errors
///
/// Returns [`RenderError`] exactly as [`restriction`] does.
pub fn location_candidates(
    geo: &CompiledGeoQuery,
    rows: &EntityRowRefs,
    default_location: &DefaultLocationNarrowing,
    location_key: Option<AttributeNameKey>,
    types: Option<&SelectedTypes<'_>>,
    reading: ReferenceReading,
) -> Result<Option<SelectStatement>, RenderError> {
    let read = ArmRead {
        geo,
        reference: GeoReference::new(geo.geometry(), reading),
        types,
        judgement: Judgement::BoxHits,
    };
    location_arms(read, rows, default_location, location_key)
}

/// The identifier of every Entity of `types` one of whose `location`
/// instances carrying a `datasetId` meets `geo`, within `reach`, once per
/// such instance and in no order, the reference read as `reading` says.
///
/// The instances are the `datasetId` arm's, read through its spatial index
/// and judged by the relation, and each one's Entity is looked up by its key
/// for the identifier `reach` bounds. An index of the default instances names
/// none of these matches, so a page reading its candidates merges them in.
///
/// # Errors
///
/// Returns [`RenderError`] exactly as [`restriction`] does.
pub(crate) fn dataset_matches(
    geo: &CompiledGeoQuery,
    rows: &EntityRowRefs,
    location_key: AttributeNameKey,
    types: Option<&SelectedTypes<'_>>,
    reach: &IdentifierReach<'_>,
    reading: ReferenceReading,
) -> Result<SelectStatement, RenderError> {
    let read = ArmRead {
        geo,
        reference: GeoReference::new(geo.geometry(), reading),
        types,
        judgement: Judgement::Relation,
    };
    let matched = Alias::new(DATASET_MATCHED_ALIAS);
    let entity = Alias::new(DATASET_ENTITY_ALIAS);
    let id = SeaExpr::col((entity.clone(), Entities::Id)); // clone: the alias names the joined row and qualifies its columns
    let mut ids = Query::select();
    ids.expr(id.clone()) // clone: the identifier is projected and bounded alike
        .from_subquery(dataset_instance_arm(rows, location_key).read(rows, read)?, matched.clone())
        .join_as(
            JoinType::Join,
            rows.table(Entities::Table),
            entity.clone(),
            SeaExpr::col((entity, Entities::EntityKey)).equals((matched, CurrentAttributes::EntityKey)),
        )
        .cond_where(reach.condition(&id));
    Ok(ids.take())
}

/// The `UNION ALL` of the arms that can hold an instance, each read for
/// `read`, or `None` when none can.
fn location_arms(
    read: ArmRead<'_>,
    rows: &EntityRowRefs,
    default_location: &DefaultLocationNarrowing,
    location_key: Option<AttributeNameKey>,
) -> Result<Option<SelectStatement>, RenderError> {
    let hoisted = default_instance_arm(rows, default_location).map(|arm| arm.read(rows, read)).transpose()?;
    let named = location_key.map(|key| dataset_instance_arm(rows, key).read(rows, read)).transpose()?;
    Ok(hoisted.into_iter().chain(named).reduce(|mut arms, arm| {
        arms.union(UnionType::All, arm);
        arms
    }))
}

/// Whether one of the `location` instances of the entity `rows` names meets
/// `geo` against `reference`: its hoisted default instance, or one of its
/// `datasetId` instances when the dictionary has recorded `location` under
/// `location_key`.
///
/// # Errors
///
/// Returns [`RenderError`] exactly as [`restriction`] does.
pub fn location_probe(
    geo: &CompiledGeoQuery,
    reference: &GeoReference<'_>,
    rows: &EntityRowRefs,
    location_key: Option<AttributeNameKey>,
) -> Result<Condition, RenderError> {
    let hoisted = default_instance_probe(geo, reference, rows)?;
    let named = location_key.map(|key| dataset_instance_probe(geo, reference, rows, key)).transpose()?;
    Ok(Condition::any().add(SeaExpr::exists(hoisted)).add_option(named.map(SeaExpr::exists)))
}

/// Each entity `matching` holds, once, in `entity_key` order.
fn matched_in_key_order(matching: SelectStatement) -> SelectStatement {
    let matched = Alias::new(MATCHED_ALIAS);
    Query::select()
        .distinct()
        .column((matched.clone(), EntitySearch::EntityKey)) // clone: the alias qualifies the column and names the subquery
        .from_subquery(matching, matched.clone())
        .order_by((matched, EntitySearch::EntityKey), Order::Asc)
        .take()
}

/// The arm of the hoisted default instances, or `None` when an index already
/// established that none meets the geo-query.
///
/// The arm looks an index's candidates up when they are every one there is
/// and few
/// ([`OrderedCandidates::looked_up`](andromeda_ngsi_ld_query::geo::default_location_narrowing::OrderedCandidates::looked_up)),
/// and reads its spatial index otherwise.
fn default_instance_arm(rows: &EntityRowRefs, default_location: &DefaultLocationNarrowing) -> Option<GeoArm> {
    let search = Alias::new(DEFAULT_ALIAS);
    let mut scan = Query::select();
    let looked_up = match default_location {
        DefaultLocationNarrowing::Candidates(candidates) => candidates.looked_up(),
        DefaultLocationNarrowing::Unnarrowed => None,
    };
    let indexing = match looked_up {
        Some([]) => return None,
        Some(candidates) => {
            let candidate = Alias::new(CANDIDATE_ALIAS);
            scan.from_as(rows.table(Entities::Table), candidate.clone())
                .join_as(
                    JoinType::Join,
                    rows.table(EntitySearch::Table),
                    search.clone(),
                    SeaExpr::col((search, EntitySearch::EntityKey)).equals((candidate.clone(), Entities::EntityKey)),
                )
                .and_where(is_any_of(SeaExpr::col((candidate, Entities::Id)), candidates.iter().map(Identifier::to_string)));
            // The candidates drive the arm: an indexable box test would let the
            // planner scan the spatial index as well and join the two reads.
            BoxIndexing::Unindexed
        }
        None => {
            scan.from_as(rows.table(EntitySearch::Table), search);
            BoxIndexing::Indexed
        }
    };
    restrict_to_standing_default_instances(&mut scan, rows.standing());
    Some(GeoArm {
        relation: ArmRelation::SearchRow,
        alias: DEFAULT_ALIAS,
        scan: scan.take(),
        indexing,
    })
}

/// `SELECT 1` when the hoisted default instance of the entity `rows` names
/// meets `geo` against `reference`, read by its key.
fn default_instance_probe(geo: &CompiledGeoQuery, reference: &GeoReference<'_>, rows: &EntityRowRefs) -> Result<SelectStatement, RenderError> {
    let search = Alias::new(DEFAULT_ALIAS);
    let mut probe = Query::select();
    probe
        .expr(existence_marker())
        .from_as(rows.table(EntitySearch::Table), search.clone()) // clone: the alias names the relation and qualifies the correlation
        .and_where(SeaExpr::col((search, EntitySearch::EntityKey)).eq(rows.entity_key_column()));
    restrict_to_standing_default_instances(&mut probe, rows.standing());
    let stored = ArmRelation::SearchRow.stored(DEFAULT_ALIAS);
    probe.cond_where(restriction(&geo.georel, reference, &stored, BoxIndexing::Unindexed)?);
    Ok(probe.take())
}

/// Restrict `scan`, which reads `entity_search` as the hoisted-instance arm's
/// alias, to the hoisted default instances that stand at `standing`.
fn restrict_to_standing_default_instances(scan: &mut SelectStatement, standing: StandingInstant) {
    // Clause 4.22: the hoisted default instance matches only while it stands.
    scan.and_where(unexpired(
        SeaExpr::col((Alias::new(DEFAULT_ALIAS), EntitySearch::LocationExpiresAt)),
        instant_of(standing),
    ));
}

/// The arm of the `location` instances carrying a `datasetId`.
///
/// The hoisted instance of an entity whose every instance carries a
/// `datasetId` is read by both arms, and the entity is answered once.
fn dataset_instance_arm(rows: &EntityRowRefs, location_key: AttributeNameKey) -> GeoArm {
    let mut scan = Query::select();
    scan.from_as(rows.table(CurrentAttributes::Table), Alias::new(INSTANCE_ALIAS));
    restrict_to_standing_dataset_instances(&mut scan, location_key, rows.standing());
    GeoArm {
        relation: ArmRelation::InstanceRows,
        alias: INSTANCE_ALIAS,
        scan: scan.take(),
        indexing: BoxIndexing::Indexed,
    }
}

/// `SELECT 1` when one of the `location` instances carrying a `datasetId` of
/// the entity `rows` names meets `geo` against `reference`, read by its key.
fn dataset_instance_probe(
    geo: &CompiledGeoQuery,
    reference: &GeoReference<'_>,
    rows: &EntityRowRefs,
    location_key: AttributeNameKey,
) -> Result<SelectStatement, RenderError> {
    let instance = Alias::new(INSTANCE_ALIAS);
    let mut probe = Query::select();
    probe
        .expr(existence_marker())
        .from_as(rows.table(CurrentAttributes::Table), instance.clone()) // clone: the alias names the relation and qualifies the correlation
        .and_where(SeaExpr::col((instance, CurrentAttributes::EntityKey)).eq(rows.entity_key_column()));
    restrict_to_standing_dataset_instances(&mut probe, location_key, rows.standing());
    probe.cond_where(restriction(
        &geo.georel,
        reference,
        &instance_stored_geometry(INSTANCE_ALIAS),
        BoxIndexing::Unindexed,
    )?);
    Ok(probe.take())
}

/// Restrict `scan`, which reads `current_attributes` as the
/// `datasetId`-instance arm's alias, to the `location` instances carrying a
/// `datasetId` that hold a geometry and stand at `standing`.
fn restrict_to_standing_dataset_instances(scan: &mut SelectStatement, location_key: AttributeNameKey, standing: StandingInstant) {
    let instance = Alias::new(INSTANCE_ALIAS);
    scan.and_where(SeaExpr::col((instance.clone(), CurrentAttributes::AttributeNameKey)).eq(location_key.get())) // clone: the alias qualifies every column
        .and_where(is_named_instance(SeaExpr::col((instance.clone(), CurrentAttributes::DatasetKey))))
        .and_where(unexpired(SeaExpr::col((instance.clone(), CurrentAttributes::ExpiresAt)), instant_of(standing)))
        // With the `datasetId` test, the predicate the partial
        // `idx_ca_dataset_value_geometry` is restricted by.
        .and_where(SeaExpr::col((instance.clone(), CurrentAttributes::ValueGeometry)).is_not_null())
        // A hoisted row carries no `datasetId`, so the mark excludes none of
        // these; stated, it is the rest of the predicate of
        // `idx_ca_entity_geometry`, which the probe reads.
        .and_where(is_unhoisted(SeaExpr::col((instance, CurrentAttributes::IsHoisted))));
}

#[cfg(test)]
mod tests {
    use crate::{
        entity_row_refs::EntityRowRefs,
        geo_reference::ReferenceReading,
        identifier_reach::IdentifierReach,
        location_instances::{any_location_instance, dataset_matches, location_candidates},
        selected_types::SelectedTypes,
    };
    use andromeda_ngsi_ld_geometry::{geo_rel::GeoRel, geometry::Geometry, positive_distance::PositiveDistance};
    use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
    use andromeda_ngsi_ld_query::{
        cursor::PageCursor,
        entity_constraint::EntityConstraint,
        entity_selection::EntitySelection,
        geo::{
            compiled_geo_query::CompiledGeoQuery,
            default_location_narrowing::{CandidateExtent, DefaultLocationNarrowing, OrderedCandidates},
        },
        page_window::PageStart,
        type_selection::TypeSelection,
    };
    use andromeda_postgresql_schema::current::Entities;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey, resolved_names::ResolvedNames};
    use pretty_assertions::{assert_eq, assert_ne};
    use sea_query::{Alias, Condition, Query, SelectStatement};
    use std::str::FromStr;

    const LOCATION: &str = "https://uri.etsi.org/ngsi-ld/location";

    /// The selection of the Entities of type `Vehicle`.
    fn vehicles() -> EntitySelection {
        EntitySelection::builder()
            .selectors(vec![
                EntityConstraint::builder()
                    .type_selection(Some(TypeSelection::single("https://example.com/Vehicle".parse().expect("valid IRI"))))
                    .build(),
            ])
            .build()
    }

    /// A dictionary that has recorded `Vehicle` at key 5.
    fn vehicle_key() -> ResolvedNames<EntityTypeName> {
        ResolvedNames::from_pairs([(
            "https://example.com/Vehicle".parse::<EntityTypeName>().expect("valid type name"),
            EntityTypeNameKey::from(5),
        )])
    }

    fn geo(georel: GeoRel) -> CompiledGeoQuery {
        CompiledGeoQuery::new(
            georel,
            serde_json::from_value::<Geometry>(serde_json::json!({ "type": "Point", "coordinates": [1.0, 2.0] })).expect("point parses"),
            LOCATION.parse().expect("valid attribute name"),
        )
    }

    fn near(metres: &str) -> GeoRel {
        GeoRel::Near {
            max_distance: Some(PositiveDistance::from_str(metres).expect("positive distance")),
            min_distance: None,
        }
    }

    fn render(condition: Condition) -> SelectStatement {
        Query::select().column(Entities::Id).from(Entities::Table).cond_where(condition).to_owned()
    }

    fn unaliased() -> EntityRowRefs {
        EntityRowRefs::unaliased(None)
    }

    /// The narrowing an index hands over when it found every one of
    /// `candidates`.
    fn narrowed_to(candidates: Vec<Identifier>) -> DefaultLocationNarrowing {
        narrowed_to_extent(candidates, CandidateExtent::Complete)
    }

    /// The narrowing an index hands over when it named `candidates` for the
    /// first offset page, every one or a prefix as `extent` says.
    fn narrowed_to_extent(candidates: Vec<Identifier>, extent: CandidateExtent) -> DefaultLocationNarrowing {
        DefaultLocationNarrowing::Candidates(OrderedCandidates::new(candidates, &PageStart::Offset(0), extent))
    }

    /// `count` vehicles in identifier order.
    fn vehicles_named(count: usize) -> Vec<Identifier> {
        (0..count)
            .map(|n| format!("urn:ngsi-ld:V:{n:03}").parse().expect("a well-formed URI"))
            .collect()
    }

    const LOCATION_KEY: i32 = 9;

    /// A prefix of the candidates may miss matches past its last, candidates
    /// read past a cursor miss every match before it, and more than 64 are
    /// read faster through the spatial index, so none of them narrows the
    /// hoisted arm, which reads its spatial index as with no narrowing.
    #[test]
    fn a_prefix_candidates_past_a_cursor_or_more_than_sixty_four_leave_the_hoisted_arm_unnarrowed() {
        let semi_join = |narrowing: &DefaultLocationNarrowing| {
            render(
                any_location_instance(
                    &geo(GeoRel::Within),
                    &unaliased(),
                    narrowing,
                    Some(AttributeNameKey::from(LOCATION_KEY)),
                    None,
                    ReferenceReading::Inline,
                )
                .expect("renders"),
            )
        };
        let unnarrowed = semi_join(&DefaultLocationNarrowing::Unnarrowed);
        assert_eq!(semi_join(&narrowed_to_extent(vehicles_named(3), CandidateExtent::Prefix)), unnarrowed);
        assert_eq!(semi_join(&narrowed_to(vehicles_named(65))), unnarrowed);
        assert_ne!(semi_join(&narrowed_to(vehicles_named(64))), unnarrowed);
        let past = PageStart::Cursor(Some(PageCursor::After("urn:ngsi-ld:U:1".parse().expect("a well-formed URI"))));
        let past_cursor = DefaultLocationNarrowing::Candidates(OrderedCandidates::new(vehicles_named(3), &past, CandidateExtent::Complete));
        assert_eq!(semi_join(&past_cursor), unnarrowed);
    }

    /// The `datasetId` matches of a page reading a prefix of the candidates
    /// past a cursor: the instance arm's box hits of the type judged by the
    /// relation, each one's Entity looked up for its identifier, which lies
    /// past the cursor and up to the prefix's last candidate. The reference
    /// is read once.
    #[test]
    fn the_dataset_matches_of_a_prefix_reach_its_last_candidate_past_the_cursor() {
        let selection = vehicles();
        let names = vehicle_key();
        let types = SelectedTypes::of(&selection, &names).expect("a typed selection");
        let start = PageStart::Cursor(Some(PageCursor::After("urn:ngsi-ld:U:1".parse().expect("a well-formed URI"))));
        let candidates = OrderedCandidates::new(vehicles_named(2), &start, CandidateExtent::Prefix);
        let statement = dataset_matches(
            &geo(near("500")),
            &unaliased(),
            AttributeNameKey::from(LOCATION_KEY),
            Some(&types),
            &IdentifierReach::new(&start, &candidates),
            ReferenceReading::Once,
        )
        .expect("renders");
        assert_statement_snapshot!(
            "location-instances-the-dataset-matches-of-a-prefix-reach-its-last-candidate-past-the-cursor",
            statement
        );
    }

    /// Clause 5.7.2.4: any instance meeting the restriction is enough, so the
    /// hoisted default instance and every `datasetId` instance are both arms of
    /// the one semi-join.
    #[test]
    fn every_location_instance_is_an_arm_of_one_semi_join() {
        let statement = render(
            any_location_instance(
                &geo(GeoRel::Within),
                &unaliased(),
                &DefaultLocationNarrowing::Unnarrowed,
                Some(AttributeNameKey::from(LOCATION_KEY)),
                None,
                ReferenceReading::Inline,
            )
            .expect("renders"),
        );
        assert_statement_snapshot!("location-instances-every-location-instance-is-an-arm-of-one-semi-join", statement);
    }

    /// A `location` the dictionary has never recorded has no instance rows,
    /// so only the hoisted arm is read.
    #[test]
    fn an_unrecorded_location_reads_the_hoisted_arm_alone() {
        let statement = render(
            any_location_instance(
                &geo(GeoRel::Within),
                &unaliased(),
                &DefaultLocationNarrowing::Unnarrowed,
                None,
                None,
                ReferenceReading::Inline,
            )
            .expect("renders"),
        );
        assert_statement_snapshot!("location-instances-an-unrecorded-location-reads-the-hoisted-arm-alone", statement);
    }

    /// An index's candidates restrict the hoisted arm only, bound as one array;
    /// the `datasetId` instances are still evaluated in full.
    #[test]
    fn index_candidates_restrict_the_hoisted_arm_and_leave_the_dataset_instances_alone() {
        let candidates = narrowed_to(vec!["urn:ngsi-ld:V:1".parse().expect("uri"), "urn:ngsi-ld:V:2".parse().expect("uri")]);
        let statement = render(
            any_location_instance(
                &geo(GeoRel::Within),
                &unaliased(),
                &candidates,
                Some(AttributeNameKey::from(LOCATION_KEY)),
                None,
                ReferenceReading::Inline,
            )
            .expect("renders"),
        );
        assert_statement_snapshot!(
            "location-instances-index-candidates-restrict-the-hoisted-arm-and-leave-the-dataset-instances-alone",
            statement
        );
    }

    /// The candidates drive the hoisted arm, so its box test reads no spatial
    /// index the planner could scan beside them.
    #[test]
    fn index_candidates_test_the_hoisted_box_without_the_spatial_index() {
        let candidates = narrowed_to(vec!["urn:ngsi-ld:V:1".parse().expect("uri")]);
        let statement = render(any_location_instance(&geo(near("1000")), &unaliased(), &candidates, None, None, ReferenceReading::Inline).expect("renders"));
        assert_statement_snapshot!("location-instances-index-candidates-test-the-hoisted-box-without-the-spatial-index", statement);
    }

    /// An index that found no default instance leaves the `datasetId`
    /// instances to decide alone, which is the case of an entity whose only matching
    /// `location` carries a `datasetId`.
    #[test]
    fn an_empty_candidate_set_leaves_the_dataset_instances_to_decide() {
        let statement = render(
            any_location_instance(
                &geo(GeoRel::Within),
                &unaliased(),
                &narrowed_to(Vec::new()),
                Some(AttributeNameKey::from(LOCATION_KEY)),
                None,
                ReferenceReading::Inline,
            )
            .expect("renders"),
        );
        assert_statement_snapshot!("location-instances-an-empty-candidate-set-leaves-the-dataset-instances-to-decide", statement);
    }

    /// The outer statement probes the entity tables once per matched entity,
    /// in key order, so a wide geo-query's probes stay local.
    #[test]
    fn the_matched_entities_are_read_once_each_in_key_order() {
        let statement = render(
            any_location_instance(
                &geo(near("1000000")),
                &unaliased(),
                &DefaultLocationNarrowing::Unnarrowed,
                Some(AttributeNameKey::from(LOCATION_KEY)),
                None,
                ReferenceReading::Inline,
            )
            .expect("renders"),
        );
        assert_statement_snapshot!("location-instances-the-matched-entities-are-read-once-each-in-key-order", statement);
    }

    /// Nothing can match when the index found no default instance and no
    /// instance row exists.
    #[test]
    fn no_arm_at_all_matches_nothing() {
        let statement = render(
            any_location_instance(
                &geo(GeoRel::Within),
                &unaliased(),
                &narrowed_to(Vec::new()),
                None,
                None,
                ReferenceReading::Inline,
            )
            .expect("renders"),
        );
        assert_statement_snapshot!("location-instances-no-arm-at-all-matches-nothing", statement);
    }

    /// `near` measures both arms cast to `geography`, which no index keys, so
    /// each arm is prefiltered by the box its geometry `GiST` keys, the
    /// great-circle reach first.
    #[test]
    fn near_prefilters_both_arms_by_their_reach_box_and_measures_on_the_spheroid() {
        let statement = render(
            any_location_instance(
                &geo(near("1000")),
                &unaliased(),
                &DefaultLocationNarrowing::Unnarrowed,
                Some(AttributeNameKey::from(LOCATION_KEY)),
                None,
                ReferenceReading::Inline,
            )
            .expect("renders"),
        );
        assert_statement_snapshot!(
            "location-instances-near-prefilters-both-arms-by-their-reach-box-and-measures-on-the-spheroid",
            statement
        );
    }

    /// The relation of `near` against a Polygon is a `CASE`, from which the
    /// planner proves no row located, so the hoisted arm of the semi-join
    /// states `location IS NOT NULL`, the restriction of its partial spatial
    /// index.
    #[test]
    fn a_near_semi_join_against_a_polygon_states_its_hoisted_instance_is_located() {
        let geo = CompiledGeoQuery::new(
            near("500"),
            serde_json::from_value::<Geometry>(serde_json::json!({
                "type": "Polygon",
                "coordinates": [[[1.0, 2.0], [1.01, 2.0], [1.01, 2.01], [1.0, 2.01], [1.0, 2.0]]]
            }))
            .expect("polygon parses"),
            LOCATION.parse().expect("valid attribute name"),
        );
        let statement =
            render(any_location_instance(&geo, &unaliased(), &DefaultLocationNarrowing::Unnarrowed, None, None, ReferenceReading::Inline).expect("renders"));
        assert_statement_snapshot!(
            "location-instances-a-near-semi-join-against-a-polygon-states-its-hoisted-instance-is-located",
            statement
        );
    }

    /// A reference by the antimeridian reaches both its sides, so the
    /// `datasetId` instances are prefiltered by both halves of the envelope.
    #[test]
    fn the_dataset_instance_arm_prefilters_both_sides_of_the_antimeridian() {
        let geo = CompiledGeoQuery::new(
            near("300"),
            serde_json::from_value::<Geometry>(serde_json::json!({ "type": "Point", "coordinates": [179.999, -17.0] })).expect("point parses"),
            LOCATION.parse().expect("valid attribute name"),
        );
        let statement = render(
            any_location_instance(
                &geo,
                &unaliased(),
                &DefaultLocationNarrowing::Unnarrowed,
                Some(AttributeNameKey::from(LOCATION_KEY)),
                None,
                ReferenceReading::Inline,
            )
            .expect("renders"),
        );
        assert_statement_snapshot!(
            "location-instances-the-dataset-instance-arm-prefilters-both-sides-of-the-antimeridian",
            statement
        );
    }

    /// The arms read the statement's branch schema, so a Snapshot query never
    /// reaches the live relations.
    #[test]
    fn both_arms_read_the_statements_branch() {
        let rows = EntityRowRefs::aliased(Some(Alias::new("snap_7").into()), Alias::new("e"), Alias::new("s"));
        let statement = render(
            any_location_instance(
                &geo(GeoRel::Within),
                &rows,
                &DefaultLocationNarrowing::Unnarrowed,
                Some(AttributeNameKey::from(LOCATION_KEY)),
                None,
                ReferenceReading::Inline,
            )
            .expect("renders"),
        );
        assert_statement_snapshot!("location-instances-both-arms-read-the-statements-branch", statement);
    }

    /// The candidates are the box hits of every arm, read through the
    /// spatial indexes: a page reading them bounds them itself, probes each
    /// Entity it keeps for the relation, and needs neither one row per entity
    /// nor an order. The hoisted arm states that its instance is located, the
    /// restriction of its partial spatial index.
    #[test]
    fn the_location_candidates_are_the_box_hits_of_every_arm() {
        let statement = location_candidates(
            &geo(GeoRel::Within),
            &unaliased(),
            &DefaultLocationNarrowing::Unnarrowed,
            Some(AttributeNameKey::from(LOCATION_KEY)),
            None,
            ReferenceReading::Inline,
        )
        .expect("renders")
        .expect("both arms can hold a box hit");
        assert_statement_snapshot!("location-instances-the-location-candidates-are-the-box-hits-of-every-arm", statement);
    }

    /// A `location` the dictionary has never recorded has no instance rows,
    /// so its candidates are the hoisted arm's.
    #[test]
    fn the_location_candidates_of_an_unrecorded_location_are_its_hoisted_arm() {
        let statement = location_candidates(
            &geo(GeoRel::Within),
            &unaliased(),
            &DefaultLocationNarrowing::Unnarrowed,
            None,
            None,
            ReferenceReading::Inline,
        )
        .expect("renders")
        .expect("the hoisted arm can hold a box hit");
        assert_statement_snapshot!(
            "location-instances-the-location-candidates-of-an-unrecorded-location-are-its-hoisted-arm",
            statement
        );
    }

    /// An index that found no default instance, beside a `location` the
    /// dictionary has never recorded, leaves no arm to read.
    #[test]
    fn no_arm_has_no_location_candidates() {
        let candidates = location_candidates(
            &geo(GeoRel::Within),
            &unaliased(),
            &narrowed_to(Vec::new()),
            None,
            None,
            ReferenceReading::Inline,
        )
        .expect("renders");
        assert_eq!(candidates, None);
    }

    /// The relation runs on the box hits of the type alone: the hoisted arm
    /// tests the type of each box hit behind `OFFSET 0`, the `datasetId` arm
    /// on the search row of each box hit's Entity, and then each judges what
    /// is left.
    #[test]
    fn the_semi_join_of_a_typed_query_tests_the_types_on_the_box_hits_before_the_relation() {
        let selection = vehicles();
        let names = vehicle_key();
        let types = SelectedTypes::of(&selection, &names).expect("a typed selection");
        let statement = render(
            any_location_instance(
                &geo(near("500")),
                &unaliased(),
                &DefaultLocationNarrowing::Unnarrowed,
                Some(AttributeNameKey::from(LOCATION_KEY)),
                Some(&types),
                ReferenceReading::Inline,
            )
            .expect("renders"),
        );
        assert_statement_snapshot!(
            "location-instances-the-semi-join-of-a-typed-query-tests-the-types-on-the-box-hits-before-the-relation",
            statement
        );
    }

    /// An index's candidates drive the hoisted arm and its box test reads no
    /// spatial index, so the arm has no read to fence and tests the type on
    /// the search row it joins, the candidates read and the semi-join alike.
    #[test]
    fn the_identifier_narrowed_hoisted_arm_tests_the_types_on_its_joined_search_row() {
        let selection = vehicles();
        let names = vehicle_key();
        let types = SelectedTypes::of(&selection, &names).expect("a typed selection");
        let candidates = narrowed_to(vec!["urn:ngsi-ld:V:1".parse().expect("uri")]);
        let read = location_candidates(&geo(GeoRel::Within), &unaliased(), &candidates, None, Some(&types), ReferenceReading::Inline)
            .expect("renders")
            .expect("the hoisted arm can hold a box hit");
        assert_statement_snapshot!(
            "location-instances-the-identifier-narrowed-hoisted-arm-tests-the-types-on-its-joined-search-row-1",
            read
        );
        let semi_join =
            render(any_location_instance(&geo(GeoRel::Within), &unaliased(), &candidates, None, Some(&types), ReferenceReading::Inline).expect("renders"));
        assert_statement_snapshot!(
            "location-instances-the-identifier-narrowed-hoisted-arm-tests-the-types-on-its-joined-search-row-2",
            semi_join
        );
    }
}
