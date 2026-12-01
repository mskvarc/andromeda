//! The routing of subscriptions by the place their `geoQ` names, beside their
//! routing by type, id and trigger in the candidate index.
//!
//! A subscription whose `geoQ` has a box ([`SubscriptionPlacement::Boxed`])
//! and whose selector names types only is filed under the partition of each
//! covering type and its `GeoProperty`, and reached only by a change whose
//! instances of that `GeoProperty` meet its box. One with no selector, or a
//! selector of the wildcard type, is filed under the any-type partition, which
//! every change probes. Every box hit is a superset of the subscriptions whose
//! `geoQ` the change satisfies, and the matcher judges each one exactly once.
//!
//! The routing is a field of the branch's candidate index, behind the lock
//! that decides which version of a subscription is in force, so a change
//! routed by type and by place sees both routings of one generation. The work
//! that needs no lock, the box of the reference geometry, is done beforehand in
//! a [`PlacedGeoQ`].

use crate::{change_readings::ChangeReadings, compiled::CompiledSubscription};
use andromeda_context_commit::subscription_key::SubscriptionKey;
use andromeda_ngsi_ld_lexicon::{
    attribute_iri::AttributeIri,
    attribute_name::AttributeName,
    entity_type_iri::EntityTypeIri,
    entity_type_name::EntityTypeName,
    identifier::Identifier,
};
use andromeda_spatial_index::{
    key::SpatialKey,
    subscription::{
        entry::{SubEntry, SubscriptionPlacement},
        index::SpatialSubscriptionIndex,
    },
};
use andromeda_tenancy::tenant_ref::TenantRef;
use rustc_hash::{FxHashMap, FxHashSet};
use std::{collections::HashMap, iter};

#[cfg(test)]
mod tests;

/// The Entities one place partition holds the subscriptions of.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PlacedType {
    /// Entities carrying this covering type.
    Type(EntityTypeIri),
    /// Entities of every type.
    Any,
}

/// Whether a subscription's type-only selectors are filed by place or by type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placed {
    /// Its `geoQ` has a box: the selectors are filed under their place.
    ByPlace,
    /// It has no `geoQ`, one no box bounds, or one that does not compile.
    ByType,
}

/// The `geoQ` of one subscription with its box, ready to be filed.
#[derive(Debug)]
pub struct PlacedGeoQ {
    /// The `GeoProperty` the `geoQ` names.
    geoproperty: AttributeIri,
    /// The box every geometry the `geoQ` matches meets.
    entry: SubEntry,
}

impl PlacedGeoQ {
    /// The placed `geoQ` of `compiled`, or `None` when it has no `geoQ` that
    /// compiles or no box bounds what its relation matches.
    #[must_use]
    pub fn of(compiled: &CompiledSubscription) -> Option<PlacedGeoQ> {
        let geo_q = compiled.compiled_geo_q.restriction()?;
        // clone: the entry owns the identifier the compiled subscription keeps
        match SubscriptionPlacement::of(compiled.id.clone(), geo_q.reference(), &geo_q.georel) {
            SubscriptionPlacement::Boxed(entry) => Some(PlacedGeoQ {
                geoproperty: geo_q.geoproperty.clone(), // clone: the placement owns its name, which the compiled subscription keeps
                entry,
            }),
            SubscriptionPlacement::Unboxed => None,
        }
    }
}

/// The place partitions one subscription occupies, so removal walks only those.
#[derive(Debug, PartialEq, Eq)]
pub struct PlaceSlots {
    /// The `GeoProperty` the partitions are of.
    geoproperty: AttributeIri,
    /// The types the partitions are of.
    types: Vec<PlacedType>,
}

/// How a change reaches the subscriptions filed by place.
#[derive(Debug)]
pub enum Placement<'p, 'r> {
    /// Probe the partitions of the change's types and the any-type partition
    /// with the instances of every state the change is filtered against, as
    /// [`ChangeReadings::project_carried`] projected them before the routing
    /// took its lock. A partition whose instances are not projected lists
    /// every subscription it holds.
    Probed(&'p ChangeReadings<'r>),
    /// List every subscription those partitions hold, a superset, for a caller
    /// with no state to probe with.
    Unprobed,
}

/// One place partition: its key in the spatial index and its subscriptions.
#[derive(Debug)]
struct PlacedPartition {
    /// The partition's key in the spatial index.
    key: SpatialKey,
    /// The subscriptions filed under it.
    members: FxHashSet<SubscriptionKey>,
}

/// The place routing of one branch's subscriptions in force.
#[derive(Debug)]
pub(crate) struct GeoRouting {
    /// The tenant the spatial keys are partitioned by.
    tenant: TenantRef,
    /// The boxes, created by the first one filed: a branch whose subscriptions
    /// are all routed by type holds no tree.
    tree: Option<SpatialSubscriptionIndex>,
    /// The partitions of each covering type, by `GeoProperty`.
    by_type: HashMap<EntityTypeIri, FxHashMap<AttributeIri, PlacedPartition>>,
    /// The any-type partitions, by `GeoProperty`.
    any_type: FxHashMap<AttributeIri, PlacedPartition>,
}

impl GeoRouting {
    /// An empty routing for `tenant`.
    pub(crate) fn new(tenant: TenantRef) -> GeoRouting {
        GeoRouting {
            tenant,
            tree: None,
            by_type: HashMap::new(),
            any_type: FxHashMap::default(),
        }
    }

    /// The tenant the spatial keys are partitioned by.
    pub(crate) const fn tenant(&self) -> &TenantRef {
        &self.tenant
    }

    /// File the subscription `key` under the partition of each of `types` and
    /// the `GeoProperty` of `placed`.
    pub(crate) fn place(&mut self, key: SubscriptionKey, placed: PlacedGeoQ, types: Vec<PlacedType>) -> PlaceSlots {
        let tree = self.tree.get_or_insert_with(SpatialSubscriptionIndex::new);
        for placed_type in &types {
            let partitions = match placed_type {
                PlacedType::Type(type_iri) => self.by_type.entry(type_iri.clone()).or_default(), // clone: the routing owns its bucket keys
                PlacedType::Any => &mut self.any_type,
            };
            let partition = partitions
                .entry(placed.geoproperty.clone()) // clone: every partition map owns its keys
                .or_insert_with(|| PlacedPartition {
                    key: spatial_key(&self.tenant, placed_type, &placed.geoproperty),
                    members: FxHashSet::default(),
                });
            partition.members.insert(key);
            tree.insert(partition.key.clone(), placed.entry.clone()); // clone: every partition of the tree holds its own key and entry
        }
        PlaceSlots {
            geoproperty: placed.geoproperty,
            types,
        }
    }

    /// Take the subscription `key`, identified `id`, out of the partitions
    /// `slots` names, dropping a partition once it is empty.
    pub(crate) fn unplace(&mut self, id: &Identifier, key: SubscriptionKey, slots: &PlaceSlots) {
        if let Some(tree) = &self.tree {
            tree.remove(id);
        }
        for placed_type in &slots.types {
            match placed_type {
                PlacedType::Type(type_iri) => {
                    if let Some(partitions) = self.by_type.get_mut(type_iri) {
                        leave(partitions, &slots.geoproperty, key);
                        if partitions.is_empty() {
                            self.by_type.remove(type_iri);
                        }
                    }
                }
                PlacedType::Any => leave(&mut self.any_type, &slots.geoproperty, key),
            }
        }
    }

    /// Whether a subscription is filed by place for an Entity typed `types`.
    pub(crate) fn places(&self, types: &[EntityTypeName]) -> bool {
        !self.any_type.is_empty() || types.iter().any(|type_name| self.by_type.contains_key(type_name.as_str()))
    }

    /// The subscriptions filed by place that a change of an Entity typed
    /// `types` reaches, by `placement`, each mapped to its key through
    /// `keys_by_id`.
    ///
    /// A change with no state to probe with lists every one, as
    /// [`Placement::Unprobed`] does: without an instance nothing can be ruled
    /// out, and the matcher decides.
    pub(crate) fn route(
        &self,
        types: &[EntityTypeName],
        placement: Placement<'_, '_>,
        keys_by_id: &HashMap<Identifier, SubscriptionKey>,
    ) -> FxHashSet<SubscriptionKey> {
        let partitions: Vec<(&AttributeIri, &PlacedPartition)> = types
            .iter()
            .filter_map(|type_name| self.by_type.get(type_name.as_str()))
            .chain(iter::once(&self.any_type))
            .flatten()
            .collect();
        match (placement, &self.tree) {
            (Placement::Probed(readings), Some(tree)) if !readings.is_empty() => {
                let mut placed = FxHashSet::default();
                for (geoproperty, partition) in partitions {
                    match readings.carried_instances(geoproperty) {
                        Some(instances) => {
                            for geometry in instances.iter().flatten() {
                                placed.extend(tree.box_hits(&partition.key, geometry).iter().filter_map(|id| keys_by_id.get(id)));
                            }
                        }
                        None => placed.extend(partition.members.iter().copied()),
                    }
                }
                placed
            }
            (Placement::Probed(_) | Placement::Unprobed, Some(_) | None) => {
                partitions.into_iter().flat_map(|(_, partition)| partition.members.iter().copied()).collect()
            }
        }
    }
}

/// The spatial index key of the partition of `placed_type` and `geoproperty`.
fn spatial_key(tenant: &TenantRef, placed_type: &PlacedType, geoproperty: &AttributeIri) -> SpatialKey {
    // clone: every spatial key owns its tenant, type and property name
    let geoproperty = AttributeName::from(geoproperty.clone());
    match placed_type {
        PlacedType::Type(type_iri) => SpatialKey::new(tenant.clone(), type_iri.as_iri().clone(), geoproperty),
        PlacedType::Any => SpatialKey::any_type(tenant.clone(), geoproperty),
    }
}

/// Take `key` out of the partition of `geoproperty`, dropping it once empty.
fn leave(partitions: &mut FxHashMap<AttributeIri, PlacedPartition>, geoproperty: &AttributeIri, key: SubscriptionKey) {
    if let Some(partition) = partitions.get_mut(geoproperty) {
        partition.members.remove(&key);
        if partition.members.is_empty() {
            partitions.remove(geoproperty);
        }
    }
}
