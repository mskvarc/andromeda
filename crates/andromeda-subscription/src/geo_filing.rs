//! The `geoQ` of each subscription in force on one branch, filed by place.
//!
//! The filing is a field of the branch's candidate index, behind the lock that
//! decides which version of a subscription is in force, so a probe always reads
//! the geometry of the version that lock holds in force. Filing and unfiling
//! take `&mut self`, which only the exclusive guard hands out. The work that
//! needs no lock, the envelope and reach of the reference geometry, is done
//! beforehand in a [`GeoPlacement`], which only the subscription it belongs to
//! can build.

use crate::compiled::CompiledSubscription;
use andromeda_ngsi_ld_geometry::planar::PlanarGeometry;
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, attribute_name::AttributeName, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_spatial_index::{
    key::SpatialKey,
    subscription::{entry::SubEntry, index::SpatialSubscriptionIndex},
};
use andromeda_tenancy::tenant_ref::TenantRef;
use iri_rs::IriBuf;
use std::{collections::HashSet, iter, sync::Arc};
use tracing::debug;

/// One partition a subscription's `geoQ` is filed under, besides its
/// `GeoProperty`.
#[derive(Debug)]
enum Partition {
    /// Entities typed with this covering type.
    Type(IriBuf),
    /// Entities of every type.
    AnyType,
}

/// Where the `geoQ` of one subscription is filed: its entry and the partitions
/// the entry goes under.
#[derive(Debug)]
pub(crate) struct GeoPlacement {
    /// The `GeoProperty` the `geoQ` names.
    geoproperty: AttributeName,
    /// The partitions of the `GeoProperty` the entry is filed under.
    partitions: Vec<Partition>,
    /// The reference geometry with its envelope.
    entry: SubEntry,
}

impl GeoPlacement {
    /// The placement of the `geoQ` of `compiled`: under the covering types of
    /// its selectors, and under the any-type partition when it has no selector
    /// or a selector of the wildcard type. No `geoQ`, or a reference without a
    /// bounding rectangle, has none.
    pub(crate) fn of(compiled: &CompiledSubscription) -> Option<GeoPlacement> {
        let geo_q = compiled.compiled_geo_q.restriction()?;
        // clone: the placement owns its name, which the compiled subscription keeps
        let geoproperty = AttributeName::from(geo_q.geoproperty.clone());

        // clone: the entry owns its identifier and relation, both borrowed here
        let Some(entry) = SubEntry::new(compiled.id.clone(), Arc::clone(geo_q.reference()), geo_q.georel.clone()) else {
            debug!("Subscription {} spatial index skipped: geometry has no bounding rect", compiled.id);
            return None;
        };

        // A selector files under its covering types, one type of each
        // alternative of its type selection (clause 4.17), one of which every
        // Entity it selects carries, and the residual filter re-checks the
        // real selector. A subscription with no selectors, or a selector of
        // the wildcard type, matches every type and is filed under the
        // any-type partition, which every probe reads.
        let mut needs_any_type = compiled.selectors.is_empty();
        let mut covering = Vec::new();
        for selector in &compiled.selectors {
            match selector.type_.covering_types() {
                Some(types) => covering.extend(types),
                None => needs_any_type = true,
            }
        }
        covering.sort_unstable();
        covering.dedup();
        let mut partitions = Vec::with_capacity(covering.len() + 1);
        for type_name in covering {
            if let Ok(type_iri) = IriBuf::new(type_name.as_str().to_owned()) {
                partitions.push(Partition::Type(type_iri));
            } else {
                debug!(
                    "Subscription {} spatial index selector type '{}' is not a valid IRI; indexing under the any-type partition",
                    compiled.id, type_name
                );
                needs_any_type = true;
            }
        }
        if needs_any_type {
            partitions.push(Partition::AnyType);
        }
        Some(GeoPlacement {
            geoproperty,
            partitions,
            entry,
        })
    }
}

/// The reference geometries of one branch's subscriptions in force,
/// partitioned by covering type and `GeoProperty`.
#[derive(Debug)]
pub(crate) struct GeoFiling {
    /// The tenant the spatial keys are partitioned by.
    tenant: TenantRef,
    /// The filed reference geometries, created by the first one filed: a
    /// branch whose subscriptions carry no `geoQ` holds none.
    tree: Option<SpatialSubscriptionIndex>,
}

impl GeoFiling {
    /// An empty filing for `tenant`.
    pub(crate) const fn new(tenant: TenantRef) -> GeoFiling {
        GeoFiling { tenant, tree: None }
    }

    /// The tenant the spatial keys are partitioned by.
    pub(crate) const fn tenant(&self) -> &TenantRef {
        &self.tenant
    }

    /// File `placement` under every partition it names.
    pub(crate) fn file(&mut self, placement: GeoPlacement) {
        let tree = self.tree.get_or_insert_with(SpatialSubscriptionIndex::new);
        for partition in placement.partitions {
            // clone: every spatial key owns its tenant and property name
            let key = match partition {
                Partition::Type(type_iri) => SpatialKey::new(self.tenant.clone(), type_iri, placement.geoproperty.clone()),
                Partition::AnyType => SpatialKey::any_type(self.tenant.clone(), placement.geoproperty.clone()),
            };
            tree.insert(key, placement.entry.clone()); // clone: every partition holds its own entry
        }
    }

    /// Remove every entry of the subscription `id`, across every partition.
    pub(crate) fn unfile(&mut self, id: &Identifier) {
        if let Some(tree) = &self.tree {
            tree.remove(id);
        }
    }

    /// Every filed subscription whose `geoQ` on `geoproperty` one of
    /// `geometries` satisfies, for an Entity typed `entity_types`.
    ///
    /// The partition of each type and the any-type partition are probed: a
    /// subscription with no selector or one of the wildcard type is filed only
    /// under the latter, which no concrete-type key reaches. No geometry
    /// reaches nothing (clause 4.10).
    pub(crate) fn reached(&self, entity_types: &[EntityTypeName], geoproperty: &AttributeIri, geometries: &[PlanarGeometry]) -> HashSet<Identifier> {
        let Some(tree) = &self.tree else {
            return HashSet::new();
        };
        // clone: every spatial key owns its tenant and property name
        let keys: Vec<SpatialKey> = entity_types
            .iter()
            .filter_map(|type_name| IriBuf::new(type_name.clone()).ok())
            .map(|type_iri| SpatialKey::new(self.tenant.clone(), type_iri, AttributeName::from(geoproperty.clone())))
            .chain(iter::once(SpatialKey::any_type(self.tenant.clone(), AttributeName::from(geoproperty.clone()))))
            .collect();
        geometries
            .iter()
            .flat_map(|geometry| keys.iter().flat_map(|key| tree.candidates(key, geometry)))
            .collect()
    }
}
