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
//! The type is tested on the box hits behind `OFFSET 0`. In the same scan the
//! planner adds the type's GIN to the spatial index read in a `BitmapAnd`:
//! among 200 000 located Entities of three types, stations within 500 m of a
//! point have 471 box hits of their type among 1 212 of every type, read in
//! 3.05 ms with the GIN of the 80 000 stations added and in 0.92 ms fenced. A
//! relation that admits no box, and an arm another index drives, read no
//! spatial index to fence, so their type is tested in the same scan. An arm
//! over `current_attributes` has no type column, so it tests the types of the
//! search row of each instance's Entity, joined on its key.
//!
//! The spatial index of the hoisted default instance covers located rows
//! alone, and its box is a `COALESCE`, which proves nothing located. The
//! planner proves a row located only from a strict test of `location` it can
//! see through, and the relation of `near` against a `LineString` or a
//! `Polygon` is a `CASE`, which it cannot. Every arm whose box test the spatial index
//! may serve therefore states `location IS NOT NULL`, the box hits and the
//! semi-join alike, as does a read of the box hits whose box test reads no
//! index, since nothing else keeps it to located rows.

use crate::{
    attribute_instance_correlation::instance_stored_geometry,
    entity_row_refs::EntityRowRefs,
    error::RenderError,
    geo_predicate::relation_expression,
    geo_reference::GeoReference,
    selected_types::SelectedTypes,
    stored_geometry::{BoxIndexing, StoredGeometry, box_test},
};
use andromeda_ngsi_ld_geometry::geo_rel::GeoRel;
use andromeda_ngsi_ld_query::{
    geo::{compiled_geo_query::CompiledGeoQuery, geo_query_error::GeoQueryError},
    query_error::QueryError,
};
use andromeda_postgresql_schema::current::{CurrentAttributes, EntitySearch};
use sea_query::{Alias, DynIden, Expr as SeaExpr, ExprTrait, IntoIden, JoinType, Query, SelectStatement, SimpleExpr};

/// Alias an arm over `current_attributes` reads the search row of each
/// instance's Entity under.
const ENTITY_SEARCH_ALIAS: &str = "geo_entity_search";

/// How far an arm judges the instances whose box passes its box test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Judgement {
    /// Not at all: the box hits, which hold every instance meeting the
    /// relation.
    BoxHits,
    /// By the exact relation, run on the box hits.
    Relation,
}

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
}

/// The relation an arm reads its instances from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArmRelation {
    /// `entity_search`, whose dedicated columns hold the hoisted default
    /// `location` instance beside the Entity's types.
    SearchRow,
    /// `current_attributes`, one row per attribute instance, holding no type.
    InstanceRows,
}

impl ArmRelation {
    /// The instance geometry the relation stores, read under `alias`.
    pub(crate) fn stored(self, alias: &str) -> StoredGeometry {
        match self {
            // The hoisted instance is stored already repaired.
            ArmRelation::SearchRow => StoredGeometry::valid(
                SeaExpr::col((Alias::new(alias), EntitySearch::LocationReach)),
                SeaExpr::col((Alias::new(alias), EntitySearch::Location)),
            ),
            ArmRelation::InstanceRows => instance_stored_geometry(alias),
        }
    }

    /// The column holding the instance's Entity key.
    fn key(self) -> DynIden {
        match self {
            ArmRelation::SearchRow => EntitySearch::EntityKey.into_iden(),
            ArmRelation::InstanceRows => CurrentAttributes::EntityKey.into_iden(),
        }
    }

    /// The columns a fence projects for what is read past it: the key, the
    /// types a search row carries, and the geometry [`ArmRelation::stored`]
    /// judges when `judgement` runs the relation.
    fn fenced(self, judgement: Judgement) -> Vec<DynIden> {
        let judged = match (self, judgement) {
            (ArmRelation::SearchRow | ArmRelation::InstanceRows, Judgement::BoxHits) => Vec::new(),
            (ArmRelation::SearchRow, Judgement::Relation) => vec![EntitySearch::Location.into_iden()],
            (ArmRelation::InstanceRows, Judgement::Relation) => {
                vec![CurrentAttributes::ValueGeometryValid.into_iden(), CurrentAttributes::ValueGeometry.into_iden()]
            }
        };
        let carried = match self {
            ArmRelation::SearchRow => vec![self.key(), EntitySearch::EntityTypeNameKeys.into_iden()],
            ArmRelation::InstanceRows => vec![self.key()],
        };
        carried.into_iter().chain(judged).collect()
    }

    /// The restriction the relation's partial spatial index is built on,
    /// which the planner proves from no box test; `None` when every scan of
    /// the relation states it already.
    fn located(self, alias: &str) -> Option<SimpleExpr> {
        match self {
            ArmRelation::SearchRow => Some(SeaExpr::col((Alias::new(alias), EntitySearch::Location)).is_not_null()),
            ArmRelation::InstanceRows => None,
        }
    }

    /// The `entity_type_name_keys` of the Entity of each row `arm` reads
    /// under `alias`: the search row's own, or those of the instance's
    /// Entity, whose search row in the branch of `rows` is joined to `arm` on
    /// its key.
    fn type_keys(self, arm: &mut SelectStatement, alias: &str, rows: &EntityRowRefs) -> SimpleExpr {
        match self {
            ArmRelation::SearchRow => SeaExpr::col((Alias::new(alias), EntitySearch::EntityTypeNameKeys)),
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
        } = read;
        let stored = relation.stored(alias);
        let judged = match judgement {
            Judgement::BoxHits => {
                refuse_near_without_distance(&geo.georel)?;
                None
            }
            Judgement::Relation => Some(relation_expression(&geo.georel, &stored, &reference)?),
        };
        let boxed = box_test(&geo.georel, &reference, &stored.indexed_box(), indexing)?;
        let index_read = match indexing {
            BoxIndexing::Indexed => boxed.is_some(),
            BoxIndexing::Unindexed => false,
        };
        let fenced = index_read && types.is_some();
        if index_read || judged.is_none() {
            scan.and_where_option(relation.located(alias));
        }
        scan.and_where_option(boxed);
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
