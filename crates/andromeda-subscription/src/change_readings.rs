//! The states one entity change is filtered against, and the projections of
//! their `GeoProperty` instances, shared by the routing of the change by place
//! and by the judgement of its candidates (clause 5.8.6).
//!
//! The subscribed Entities "that changed and that match [...] the query,
//! geoquery and Scope query conditions" are read after the write, except an
//! Entity the write deleted, which only its previous state describes. A change
//! that removed instances also matches through the state before the write for a
//! subscription that removal is owed to (`attributeDeleted`, listed or through
//! `entityUpdated`, on a watched Attribute): the removal is the news, so a
//! subscription filtering on the removed Attribute still hears of it. Any other
//! subscription, a Replace Entity's `attributeUpdated` one among them, is read
//! after the write alone, so an Entity the write left outside its filters is
//! not notified.
//!
//! Every state is read as it stands at one instant, without its expired
//! instances (clause 4.22); a state with none expired is read as it is,
//! uncopied. Both are worked out on first use, so a change no Subscription is
//! a candidate for reads nothing. An instance is projected onto the plane once
//! per change, however many partitions the routing probes with it and however
//! many candidates are judged against it.

use crate::compiled::CompiledSubscription;
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_geometry::planar::PlanarGeometry;
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, attribute_name::AttributeName};
use andromeda_ngsi_ld_model::entity_change::{EntityChange, EntityLifecycle};
use chrono::{DateTime, Utc};
use rustc_hash::{FxHashMap, FxHashSet};
use std::{borrow::Cow, sync::OnceLock};

/// The states of the Entity an entity change is filtered against.
#[derive(Clone, Copy, Debug)]
pub struct ChangedStates<'a> {
    /// The Entity as the write left it, absent for a deletion.
    pub current: Option<&'a EntityState>,
    /// The Entity as it stood before the write, absent for a creation.
    pub previous: Option<&'a EntityState>,
}

impl<'a> ChangedStates<'a> {
    /// The states the filters of `change` read, for any candidate.
    #[must_use]
    pub fn filtered(self, change: &EntityChange) -> Vec<&'a EntityState> {
        self.readings(change).into_iter().map(|(state, _)| state).collect()
    }

    /// The states the filters of `change` read, each with the candidates it is
    /// read for: a deletion the state it removed, any other change the state it
    /// left and, when it removed instances, the state before it for the
    /// candidates that removal is owed to.
    fn readings(self, change: &EntityChange) -> Vec<(&'a EntityState, Readers)> {
        match change.lifecycle {
            EntityLifecycle::Deleted => self.previous.or(self.current).map(|state| (state, Readers::Every)).into_iter().collect(),
            EntityLifecycle::Created | EntityLifecycle::Modified => self
                .current
                .map(|state| (state, Readers::Every))
                .into_iter()
                .chain(
                    self.previous
                        .filter(|_| change.deletes_instances())
                        .map(|state| (state, Readers::OwedTheRemoval)),
                )
                .collect(),
        }
    }
}

/// The candidates one filtered state is read for.
#[derive(Clone, Copy, Debug)]
enum Readers {
    /// Every candidate.
    Every,
    /// Only a candidate the change's removed instances are owed to.
    OwedTheRemoval,
}

/// One state a change is filtered against.
#[derive(Debug)]
struct Reading<'a> {
    /// The state as the change carries it.
    state: &'a EntityState,
    /// The state without the instances expired at the filtering instant,
    /// worked out on first use.
    standing: OnceLock<Cow<'a, EntityState>>,
    /// The candidates it is read for.
    readers: Readers,
}

/// The states one change is filtered against, and the projections of their
/// `GeoProperty` instances made so far.
#[derive(Debug)]
pub struct ChangeReadings<'a> {
    /// The change the states are read for.
    change: &'a EntityChange,
    /// The instant every state is read as it stands at.
    now: DateTime<Utc>,
    /// The states, the one the write left first.
    readings: Vec<Reading<'a>>,
    /// The projected instances of each `GeoProperty` asked for, one list per
    /// reading in the order of `readings`.
    projections: FxHashMap<AttributeName, Vec<Vec<PlanarGeometry>>>,
    /// Whether every `GeoProperty` the states carry is projected, so one
    /// absent from `projections` has no instance in any reading.
    carried: Carried,
}

/// Whether the `GeoProperty` instances every state carries are projected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Carried {
    /// Only the `GeoProperty` attributes asked for are.
    Asked,
    /// Every one is, by [`ChangeReadings::project_carried`].
    Projected,
}

impl<'a> ChangeReadings<'a> {
    /// The states `change` is filtered against, each as it stands at `now`.
    #[must_use]
    pub fn of(change: &'a EntityChange, states: ChangedStates<'a>, now: DateTime<Utc>) -> ChangeReadings<'a> {
        ChangeReadings {
            change,
            now,
            readings: states
                .readings(change)
                .into_iter()
                .map(|(state, readers)| Reading {
                    state,
                    standing: OnceLock::new(),
                    readers,
                })
                .collect(),
            projections: FxHashMap::default(),
            carried: Carried::Asked,
        }
    }

    /// Whether the change carries no state to filter against.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.readings.is_empty()
    }

    /// The projected instances of `geoproperty`, one list per reading, each
    /// instance projected on the first call for it.
    pub fn project(&mut self, geoproperty: &AttributeIri) -> &[Vec<PlanarGeometry>] {
        if !self.projections.contains_key(geoproperty.as_str()) {
            let projected = self.projected_in_readings(geoproperty.as_str());
            self.projections.insert(AttributeName::from(geoproperty.clone()), projected); // clone: the map owns its key, which the caller keeps
        }
        self.projections.get(geoproperty.as_str()).map_or(&[], Vec::as_slice)
    }

    /// Project the instances of every `GeoProperty` the states carry, so the
    /// routing of the change by place reads them without a state or a
    /// projection of its own, under the lock that decides what it reaches.
    pub fn project_carried(&mut self) {
        let carried: FxHashSet<AttributeName> = (0..self.readings.len())
            .filter_map(|reading| self.state(reading))
            .flat_map(|state| state.geo_property_names().cloned())
            .collect();
        for name in carried {
            if !self.projections.contains_key(&name) {
                let projected = self.projected_in_readings(name.as_str());
                self.projections.insert(name, projected);
            }
        }
        self.carried = Carried::Projected;
    }

    /// The instances of `geoproperty` of each reading, projected onto the plane.
    fn projected_in_readings(&self, geoproperty: &str) -> Vec<Vec<PlanarGeometry>> {
        (0..self.readings.len())
            .map(|reading| {
                self.state(reading)
                    .into_iter()
                    .flat_map(|state| state.geo_property_geometries(geoproperty))
                    .map(PlanarGeometry::project)
                    .collect()
            })
            .collect()
    }

    /// The projected instances of `geoproperty` in reading `reading`, `None`
    /// until [`ChangeReadings::project`] has run for it.
    #[must_use]
    pub fn projected(&self, reading: usize, geoproperty: &AttributeIri) -> Option<&[PlanarGeometry]> {
        self.projections
            .get(geoproperty.as_str())
            .and_then(|per_reading| per_reading.get(reading))
            .map(Vec::as_slice)
    }

    /// The projected instances of `geoproperty`, one list per reading, for the
    /// routing by place.
    ///
    /// `None` when they are not known: neither `geoproperty` nor the whole of
    /// what the states carry has been projected, and the routing then keeps
    /// every subscription it cannot rule out.
    #[must_use]
    pub fn carried_instances(&self, geoproperty: &AttributeIri) -> Option<&[Vec<PlanarGeometry>]> {
        match (self.projections.get(geoproperty.as_str()), self.carried) {
            (Some(per_reading), Carried::Asked | Carried::Projected) => Some(per_reading.as_slice()),
            (None, Carried::Projected) => Some(&[]),
            (None, Carried::Asked) => None,
        }
    }

    /// The number of states the change is filtered against.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.readings.len()
    }

    /// The state of reading `reading` as it stands at the filtering instant.
    #[must_use]
    pub fn state(&self, reading: usize) -> Option<&EntityState> {
        self.readings
            .get(reading)
            .map(|reading| reading.standing.get_or_init(|| reading.state.standing_at(self.now)).as_ref())
    }

    /// Whether reading `reading` is read for `subscription`: every candidate
    /// reads the state the change left, and only one its removed instances are
    /// owed to reads the state before it.
    #[must_use]
    pub fn reads_for(&self, reading: usize, subscription: &CompiledSubscription) -> bool {
        self.readings.get(reading).is_some_and(|reading| match reading.readers {
            Readers::Every => true,
            Readers::OwedTheRemoval => self.change.is_deletion_owed_to(&subscription.triggers, subscription.watched_attrs.as_ref()),
        })
    }
}
