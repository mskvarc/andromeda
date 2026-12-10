//! The index-driven arms a read of every Entity's default `location`
//! instances is the union of (clause 5.7.2.4):
//!
//! - the hoisted default instance, through `idx_entity_location_location`, or,
//!   when an in-memory spatial index already named every candidate default
//!   instance, through those candidates, looked up by identifier;
//! - every instance carrying a `datasetId`, through
//!   `idx_ca_dataset_value_geometry`, which holds no other instance: a box
//!   that holds thousands of default instances reads none of them twice.
//!
//! Each arm is a [`GeoArm`] over the standing instances its relation holds.
//! The candidates' box test reads no index, so the planner never scans the
//! spatial index beside them. The arm takes an index's candidates only when
//! they are every one, read from an end of the identifier order, and number a
//! few dozen at most
//! ([`OrderedCandidates::looked_up`](andromeda_ngsi_ld_query::geo::default_location_narrowing::OrderedCandidates::looked_up)),
//! since past them the scan reads less.

use crate::{
    entity_row_refs::EntityRowRefs,
    error::RenderError,
    geo_arm::{ArmRead, ArmRelation, GeoArm},
    standing_location_instances::{DEFAULT_ALIAS, INSTANCE_ALIAS, restrict_to_standing_dataset_instances, restrict_to_standing_default_instances},
    stored_geometry::BoxIndexing,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::geo::default_location_narrowing::DefaultLocationNarrowing;
use andromeda_postgresql_schema::current::{CurrentAttributes, Entities, EntityLocation};
use andromeda_postgresql_seaquery::pg_array::is_any_of;
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::{Alias, Expr as SeaExpr, ExprTrait, JoinType, Query, SelectStatement, UnionType};

/// Alias the hoisted-instance arm reads `entities` under when it is restricted
/// to an index's candidates.
const CANDIDATE_ALIAS: &str = "geo_candidate";

/// The `UNION ALL` of the arms that can hold an instance, each read for
/// `read`, or `None` when none can: the index found no default instance and
/// the dictionary has never recorded `location`, `location_key` being its
/// `attribute_names` key.
pub(crate) fn location_arms(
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

/// The arm of the hoisted default instances, or `None` when an index already
/// established that none meets the geo-query.
///
/// The arm looks an index's candidates up when they are every one there is
/// and few
/// ([`OrderedCandidates::looked_up`](andromeda_ngsi_ld_query::geo::default_location_narrowing::OrderedCandidates::looked_up)),
/// and reads its spatial index otherwise.
pub(crate) fn default_instance_arm(rows: &EntityRowRefs, default_location: &DefaultLocationNarrowing) -> Option<GeoArm> {
    let located = Alias::new(DEFAULT_ALIAS);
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
                    rows.table(EntityLocation::Table),
                    located.clone(),
                    SeaExpr::col((located, EntityLocation::EntityKey)).equals((candidate.clone(), Entities::EntityKey)),
                )
                .and_where(is_any_of(SeaExpr::col((candidate, Entities::Id)), candidates.iter().map(Identifier::to_string)));
            // The candidates drive the arm: an indexable box test would let the
            // planner scan the spatial index as well and join the two reads.
            BoxIndexing::Unindexed
        }
        None => {
            scan.from_as(rows.table(EntityLocation::Table), located);
            BoxIndexing::Indexed
        }
    };
    restrict_to_standing_default_instances(&mut scan, rows.standing());
    Some(GeoArm {
        relation: ArmRelation::LocationRow,
        alias: DEFAULT_ALIAS,
        scan: scan.take(),
        indexing,
    })
}

/// The arm of the `location` instances carrying a `datasetId`.
///
/// The hoisted instance of an entity whose every instance carries a
/// `datasetId` is read by both arms, and the entity is answered once.
pub(crate) fn dataset_instance_arm(rows: &EntityRowRefs, location_key: AttributeNameKey) -> GeoArm {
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

#[cfg(test)]
mod tests {
    use crate::{entity_row_refs::EntityRowRefs, location_instance_arms::default_instance_arm, stored_geometry::BoxIndexing};
    use andromeda_ngsi_ld_query::{
        geo::default_location_narrowing::{CandidateExtent, DefaultLocationNarrowing, OrderedCandidates},
        page_window::PageStart,
    };
    use pretty_assertions::assert_eq;

    /// The narrowing an index hands over when it found every one of
    /// `count` candidates for the first offset page.
    fn narrowed_to(count: usize) -> DefaultLocationNarrowing {
        let candidates = (0..count)
            .map(|n| format!("urn:ngsi-ld:V:{n:03}").parse().expect("a well-formed URI"))
            .collect();
        DefaultLocationNarrowing::Candidates(OrderedCandidates::new(candidates, &PageStart::Offset(0), CandidateExtent::Complete))
    }

    #[test]
    fn an_index_that_found_no_default_instance_leaves_no_hoisted_arm() {
        assert!(default_instance_arm(&EntityRowRefs::unaliased(None), &narrowed_to(0)).is_none());
    }

    /// Candidates the arm looks up drive it, so its box test keeps off the
    /// spatial index; with none, the spatial index drives it.
    #[test]
    fn looked_up_candidates_read_the_hoisted_arm_unindexed() {
        let indexing = |narrowing: &DefaultLocationNarrowing| default_instance_arm(&EntityRowRefs::unaliased(None), narrowing).expect("an arm").indexing;
        assert_eq!(indexing(&narrowed_to(2)), BoxIndexing::Unindexed);
        assert_eq!(indexing(&DefaultLocationNarrowing::Unnarrowed), BoxIndexing::Indexed);
    }
}
