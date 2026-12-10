//! One arm of a geo-query read through a spatial index: the standing
//! instances one relation stores of the geo-query's `GeoProperty`, narrowed to
//! those whose indexed box passes the relation's box test, then to those of
//! the selection's types ([`SelectedTypes`]), then, for a read that judges
//! them, to those meeting the relation.
//!
//! Two reads take an arm, and they differ only in how far it judges its box
//! hits ([`Judgement`]). The candidates of a gated page are the box hits of
//! the selection's types, which hold every instance meeting the relation and
//! leave the relation to the probe of each Entity the page walks. The
//! semi-join a statement filters by keeps the exact relation, run on those box
//! hits alone.
//!
//! The type is tested on the box hits behind `OFFSET 0`, so no type test
//! steers how the spatial index is read. The location row carries a copy of
//! its Entity's types that no index covers, so the arm of the hoisted default
//! instance tests the type on the row it read: joining the search row of each
//! box hit for its types reads 1.5 to 2.4 times the buffers. A relation no box
//! bounds, and an arm another index drives, read no spatial index to fence, so
//! their type is tested in the same scan. An arm over `current_attributes` has
//! no type column, so it tests the types of the search row of each instance's
//! Entity, joined on its key.
//!
//! The spatial index of the hoisted default instance covers located rows
//! alone, and its box is a `COALESCE`, which proves nothing located. The
//! planner proves a row located only from a strict test of `location` it can
//! see through, and the relation of `near` against a `LineString` or a
//! `Polygon` is a `CASE`, which it cannot. Every arm whose box test the spatial index
//! may serve therefore states `location IS NOT NULL`, the box hits and the
//! semi-join alike, as does a read of the box hits whose box test reads no
//! index, since nothing else keeps it to located rows.
//!
//! A semi-join a page sorted nearest an `orderFrom` reference first filters
//! by reads its hoisted default instances within the page's horizon
//! ([`HorizonEnvelope`]). An instance the page needs meets the relation and
//! is measured within the horizon, so its box meets both the relation's
//! reach and the envelope of the horizon. Where the `orderFrom` reference is
//! one point, the reach and the envelope each take one rectangle and the two
//! meet, the box test is the lens where the regions themselves meet,
//! cut into cells ([`HorizonEnvelope::lens_test`]): one disjunction of
//! rectangles the spatial index serves, where a geo-query away from the
//! reference would otherwise read a band across its reach. Elsewhere it is
//! the envelope's box test beside the relation's, which the index serves
//! together, so the scan reads the instances in both boxes alone. Each
//! instance the scan reads is then
//! measured from the reference, before the relation and before any lookup,
//! and kept only within the horizon widened by a slack that covers how two
//! evaluations of one measure round: every Entity the page returns is
//! measured within it on this same instance. An instance carrying a
//! `datasetId` is read whole, since the page tests the default instance's
//! box alone and such an instance may match for an Entity the page keeps.

use crate::{
    attribute_instance_correlation::instance_stored_geometry,
    entity_row_refs::EntityRowRefs,
    error::RenderError,
    geo_predicate::relation_expression,
    geo_reference::GeoReference,
    judgement::Judgement,
    ordering::horizon_envelope::HorizonEnvelope,
    selected_types::SelectedTypes,
    stored_geometry::{BoxIndexing, GeometryBox, StoredGeometry, box_test},
};
use andromeda_ngsi_ld_geometry::geo_rel::GeoRel;
use andromeda_ngsi_ld_query::{
    geo::{compiled_geo_query::CompiledGeoQuery, geo_query_error::GeoQueryError},
    query_error::QueryError,
};
use andromeda_postgresql_schema::current::{CurrentAttributes, EntityLocation, EntitySearch};
use sea_query::{Alias, DynIden, Expr as SeaExpr, ExprTrait, IntoIden, JoinType, Query, SelectStatement, SimpleExpr};

/// Alias an arm over `current_attributes` reads the search row of each
/// instance's Entity under.
const ENTITY_SEARCH_ALIAS: &str = "geo_entity_search";

/// What an arm is read for.
#[derive(Clone, Copy)]
pub(crate) struct ArmRead<'q> {
    /// The geo-query.
    pub(crate) geo: &'q CompiledGeoQuery,
    /// The geo-query's reference, as the statement reads it.
    pub(crate) reference: GeoReference<'q>,
    /// The types the box hits are tested for, `None` when the selection
    /// admits every type.
    pub(crate) types: Option<&'q SelectedTypes<'q>>,
    /// How far the box hits are judged.
    pub(crate) judgement: Judgement,
    /// The envelope of the horizon the reading page is narrowed to, which
    /// the hoisted default instances read through the spatial index are
    /// tested for, by box and by distance, `None` when no horizon narrows the
    /// read.
    pub(crate) within: Option<HorizonEnvelope<'q>>,
}

/// The relation an arm reads its instances from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArmRelation {
    /// `entity_location`, whose columns hold the hoisted default `location`
    /// instance beside a copy of the Entity's types.
    LocationRow,
    /// `current_attributes`, one row per attribute instance, holding no type.
    InstanceRows,
}

impl ArmRelation {
    /// The instance geometry the relation stores, read under `alias`.
    pub(crate) fn stored(self, alias: &str) -> StoredGeometry {
        match self {
            // The hoisted instance is stored already repaired.
            ArmRelation::LocationRow => StoredGeometry::valid(
                SeaExpr::col((Alias::new(alias), EntityLocation::LocationReach)),
                SeaExpr::col((Alias::new(alias), EntityLocation::Location)),
            ),
            ArmRelation::InstanceRows => instance_stored_geometry(alias),
        }
    }

    /// The column holding the instance's Entity key.
    fn key(self) -> DynIden {
        match self {
            ArmRelation::LocationRow => EntityLocation::EntityKey.into_iden(),
            ArmRelation::InstanceRows => CurrentAttributes::EntityKey.into_iden(),
        }
    }

    /// The columns a fence projects for what is read past it: the key, the
    /// types a location row carries, and the geometry [`ArmRelation::stored`]
    /// judges when `judgement` runs the relation.
    fn fenced(self, judgement: Judgement) -> Vec<DynIden> {
        let judged = match (self, judgement) {
            (ArmRelation::LocationRow | ArmRelation::InstanceRows, Judgement::BoxHits) => Vec::new(),
            (ArmRelation::LocationRow, Judgement::Relation) => vec![EntityLocation::Location.into_iden()],
            (ArmRelation::InstanceRows, Judgement::Relation) => {
                vec![CurrentAttributes::ValueGeometryValid.into_iden(), CurrentAttributes::ValueGeometry.into_iden()]
            }
        };
        let carried = match self {
            ArmRelation::LocationRow => vec![self.key(), EntityLocation::EntityTypeNameKeys.into_iden()],
            ArmRelation::InstanceRows => vec![self.key()],
        };
        carried.into_iter().chain(judged).collect()
    }

    /// The restriction the relation's partial spatial index is built on,
    /// which the planner proves from no box test; `None` when every scan of
    /// the relation states it already.
    fn located(self, alias: &str) -> Option<SimpleExpr> {
        match self {
            ArmRelation::LocationRow => Some(SeaExpr::col((Alias::new(alias), EntityLocation::Location)).is_not_null()),
            ArmRelation::InstanceRows => None,
        }
    }

    /// The `entity_type_name_keys` of the Entity of each row `arm` reads
    /// under `alias`: the copy the location row carries, or those of the
    /// instance's Entity, whose search row in the branch of `rows` is joined
    /// to `arm` on its key.
    fn type_keys(self, arm: &mut SelectStatement, alias: &str, rows: &EntityRowRefs) -> SimpleExpr {
        match self {
            ArmRelation::LocationRow => SeaExpr::col((Alias::new(alias), EntityLocation::EntityTypeNameKeys)),
            ArmRelation::InstanceRows => {
                let search = Alias::new(ENTITY_SEARCH_ALIAS);
                arm.join_as(
                    JoinType::Join,
                    rows.table(EntitySearch::Table),
                    search.clone(), // clone: the alias names the joined row and qualifies its columns
                    SeaExpr::col((search.clone(), EntitySearch::EntityKey)).equals((Alias::new(alias), self.key())),
                );
                SeaExpr::col((search, EntitySearch::EntityTypeNameKeys))
            }
        }
    }
}

/// One arm of a geo-query read: the standing instances of its `GeoProperty`
/// one relation stores.
pub(crate) struct GeoArm {
    /// The relation the arm reads.
    pub(crate) relation: ArmRelation,
    /// The alias `scan` reads the relation under, which a fence names its box
    /// hits by, so every column reads the same past it.
    pub(crate) alias: &'static str,
    /// `FROM <relation> AS <alias>`, restricted to the standing instances of
    /// the `GeoProperty`, unprojected.
    pub(crate) scan: SelectStatement,
    /// Whether the box test may be served by the spatial index: not when
    /// another index drives the arm.
    pub(crate) indexing: BoxIndexing,
}

impl GeoArm {
    /// `SELECT <alias>.<key> …`: the Entity key of each of the arm's
    /// instances whose indexed box passes the box test of `read`'s relation,
    /// of the types `read` tests, judged as `read` asks, once per instance and
    /// in no order. `rows` names the branch a joined search row is read in.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::ReferenceGeometryEncoding`] when the reference
    /// geometry has no EWKB spelling the store can bind, and
    /// [`RenderError::Query`] carrying [`GeoQueryError::NearWithoutDistance`]
    /// when `georel=near` names neither `maxDistance` nor `minDistance`.
    pub(crate) fn read(self, rows: &EntityRowRefs, read: ArmRead<'_>) -> Result<SelectStatement, RenderError> {
        let GeoArm {
            relation,
            alias,
            mut scan,
            indexing,
        } = self;
        let ArmRead {
            geo,
            reference,
            types,
            judgement,
            within,
        } = read;
        let stored = relation.stored(alias);
        let judged = match judgement {
            Judgement::BoxHits => {
                refuse_near_without_distance(&geo.georel)?;
                None
            }
            Judgement::Relation => Some(relation_expression(&geo.georel, &stored, &reference)?),
        };
        let horizon = match (relation, indexing) {
            (ArmRelation::LocationRow, BoxIndexing::Indexed) => within,
            // The page tests the envelope on the hoisted default instance
            // alone, and the candidates of another index drive an unindexed
            // arm, whose box tests keep off the spatial index.
            (ArmRelation::InstanceRows, BoxIndexing::Indexed | BoxIndexing::Unindexed) | (ArmRelation::LocationRow, BoxIndexing::Unindexed) => None,
        };
        let boxed = box_tests(&geo.georel, &reference, &stored.indexed_box(), indexing, horizon);
        let measured = horizon.map(|envelope| envelope.distance_test(stored.planar())).transpose()?;
        let index_read = match indexing {
            BoxIndexing::Indexed => !boxed.is_empty(),
            BoxIndexing::Unindexed => false,
        };
        let fenced = index_read && types.is_some();
        if index_read || judged.is_none() {
            scan.and_where_option(relation.located(alias));
        }
        for test in boxed {
            scan.and_where(test);
        }
        scan.and_where_option(measured);
        let mut arm = if fenced {
            scan.columns(relation.fenced(judgement).into_iter().map(|column| (Alias::new(alias), column)))
                .offset(0);
            Query::select().from_subquery(scan, Alias::new(alias)).take()
        } else {
            scan
        };
        if let Some(types) = types {
            let keys = relation.type_keys(&mut arm, alias, rows);
            arm.cond_where(types.condition(&keys));
        }
        arm.and_where_option(judged).column((Alias::new(alias), relation.key()));
        Ok(arm)
    }
}

/// The box tests an arm reads `subject` by: the lens where the reach of
/// `georel` against `reference` and the region of the horizon `within` meet,
/// where it cuts one, else the relation's box test as `indexing` says and the
/// envelope's, each where it bounds anything. Every instance meeting the
/// relation with a point within the horizon passes them.
fn box_tests(
    georel: &GeoRel,
    reference: &GeoReference<'_>,
    subject: &GeometryBox,
    indexing: BoxIndexing,
    within: Option<HorizonEnvelope<'_>>,
) -> Vec<SimpleExpr> {
    if let Some(lens) = within.and_then(|envelope| envelope.lens_test(georel, reference, subject)) {
        return vec![lens];
    }
    [
        box_test(georel, reference, subject, indexing),
        within.and_then(|envelope| envelope.box_test(subject)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Clause 4.10 requires `near` to name at least one distance, so a read of
/// the box hits alone, which never measures one, refuses a `near` naming
/// neither as the relation does.
const fn refuse_near_without_distance(georel: &GeoRel) -> Result<(), RenderError> {
    match georel {
        GeoRel::Near {
            max_distance: None,
            min_distance: None,
        } => Err(RenderError::Query(QueryError::GeoQuery(GeoQueryError::NearWithoutDistance))),
        GeoRel::Near { .. } | GeoRel::Within | GeoRel::Contains | GeoRel::Intersects | GeoRel::Disjoint | GeoRel::Equals | GeoRel::Overlaps => Ok(()),
    }
}
