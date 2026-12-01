//! The in-memory index that narrows active subscriptions to the candidates one
//! change event can match.
//!
//! Every stage here is a superset filter: it must never drop a subscription
//! [`matches_subscription`](crate::matching::matches_subscription) would accept, and it may keep ones it would
//! reject. The matcher stays authoritative; the index only decides how many
//! subscriptions it has to look at.
//!
//! Beside the subscriptions in force, the index keeps the selections an update
//! superseded, under the same lock, so one matching pass sees either the
//! version in force at a change's commit or the one that superseded it, never
//! both and never neither.
//!
//! A subscription whose `geoQ` has a box is routed by its place rather than its
//! type (the place routing), and its place moves in the same mutation that
//! changes the version in force. One matching pass reads the routing by type
//! and by place under the one shared guard, so a change sees one generation of
//! both: an update moving a subscription between them can never leave it in
//! neither, and a change committed under a version is never routed away by a
//! geometry it did not have (clause 5.8.6).
//!
//! A periodic subscription is routed by nothing: Table 5.2.12-1 gives it its
//! own grid, and the matcher refuses it every change.

use crate::{
    candidate_funnel::MatchOutcome,
    compiled::CompiledSubscription,
    geo_routing::{GeoRouting, Placed, PlacedGeoQ, Placement},
    indexed_subscription::IndexedSubscription,
    matching::{matches_subscription, selects_change},
    membership::Membership,
    notification_slot::NotificationCadence,
    selector_routing::{SelectorRef, SelectorRouting, SelectorShape},
    superseded_selection::SupersededSelections,
};
use andromeda_context_commit::{change_event::ChangeEvent, store_instant::StoreInstant, subscription_key::SubscriptionKey};
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, entity_type_iri::EntityTypeIri, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::notification::NotificationTrigger;
use andromeda_telemetry::subscription::CandidateFunnel;
use andromeda_tenancy::tenant_ref::TenantRef;
use chrono::Utc;
use rustc_hash::{FxHashMap, FxHashSet};
use std::{collections::HashMap, hash::Hash, mem, ptr, sync::Arc};
use strum::EnumCount;

/// The routing buckets, by type, id, trigger, watched attribute and place,
/// over the active subscriptions of one tenant on one branch.
///
/// Held behind one lock by the cache: a matching pass reads several buckets
/// and must see them from the same generation, and a mutation touches several
/// buckets that must move together.
#[derive(Debug)]
pub struct CandidateIndex {
    /// The subscriptions in force, by key.
    entries: FxHashMap<SubscriptionKey, Arc<CompiledSubscription>>,
    /// The key of each subscription in force, by identifier.
    keys_by_id: HashMap<Identifier, SubscriptionKey>,
    /// Selectors filed under an entity type their type selection is covered
    /// by, by that type.
    by_type: HashMap<EntityTypeIri, FxHashSet<SelectorRef>>,
    /// Selectors naming an entity id, by that id.
    by_entity_id: HashMap<Identifier, FxHashSet<SelectorRef>>,
    /// Subscriptions without selectors, or with one no type or id bucket can
    /// route, reached by every change.
    wildcard: FxHashSet<SubscriptionKey>,
    /// Subscriptions listening to each trigger, indexed by trigger slot.
    by_trigger: [FxHashSet<SubscriptionKey>; NotificationTrigger::COUNT],
    /// Subscriptions with `watchedAttributes`, by each attribute they watch.
    by_watched_attribute: HashMap<AttributeIri, FxHashSet<SubscriptionKey>>,
    /// Subscriptions without `watchedAttributes`, which watch every attribute.
    watch_all: FxHashSet<SubscriptionKey>,
    /// The buckets each subscription occupies, so removal walks only those.
    membership: FxHashMap<SubscriptionKey, Membership>,
    /// The selections updates replaced while a change committed under one may
    /// still be evaluated.
    superseded: SupersededSelections,
    /// The subscriptions in force routed by the place their `geoQ` names.
    geo: GeoRouting,
}

/// The slot of a trigger in the per-trigger bucket array.
const fn trigger_slot(trigger: NotificationTrigger) -> usize {
    match trigger {
        NotificationTrigger::EntityCreated => 0,
        NotificationTrigger::EntityUpdated => 1,
        NotificationTrigger::EntityDeleted => 2,
        NotificationTrigger::AttributeCreated => 3,
        NotificationTrigger::AttributeUpdated => 4,
        NotificationTrigger::AttributeDeleted => 5,
    }
}

impl CandidateIndex {
    /// An empty index whose place routing partitions its keys by `tenant`.
    #[must_use]
    pub fn new(tenant: TenantRef) -> CandidateIndex {
        CandidateIndex {
            entries: FxHashMap::default(),
            keys_by_id: HashMap::new(),
            by_type: HashMap::new(),
            by_entity_id: HashMap::new(),
            wildcard: FxHashSet::default(),
            by_trigger: Default::default(),
            by_watched_attribute: HashMap::new(),
            watch_all: FxHashSet::default(),
            membership: FxHashMap::default(),
            superseded: SupersededSelections::default(),
            geo: GeoRouting::new(tenant),
        }
    }

    /// Number of indexed subscriptions.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no subscription is indexed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The indexed subscription with this identifier.
    #[must_use]
    pub fn get(&self, id: &Identifier) -> Option<&Arc<CompiledSubscription>> {
        self.keys_by_id.get(id).and_then(|key| self.entries.get(key))
    }

    /// An index of `subscriptions` whose place routing partitions its keys by
    /// `tenant`, filled without any lock, for a reload to put in place of a
    /// branch's index at once.
    #[must_use]
    pub fn built(tenant: TenantRef, subscriptions: impl IntoIterator<Item = IndexedSubscription>) -> CandidateIndex {
        let mut index = CandidateIndex::new(tenant);
        subscriptions.into_iter().for_each(|subscription| index.insert(subscription));
        index
    }

    /// Index a compiled subscription, replacing any earlier entry with the same
    /// identifier and its routing; an entry whose selection it changes is kept
    /// as superseded.
    pub fn insert(&mut self, subscription: IndexedSubscription) {
        let (compiled, geo_q) = subscription.into_parts();
        if let Some(previous) = self.unindex(&compiled.id) {
            self.superseded.supersede(previous, &compiled);
        }
        let key = compiled.key;
        match compiled.cadence() {
            NotificationCadence::OnChange { .. } => {
                let membership = self.route(&compiled, geo_q);
                self.membership.insert(key, membership);
            }
            NotificationCadence::Periodic => {}
        }
        self.keys_by_id.insert(compiled.id.clone(), key); // clone: the map owns its key, since the compiled subscription is moved into the entries next
        self.entries.insert(key, compiled);
    }

    /// File `compiled` in every bucket its selectors, triggers, watched
    /// attributes and placed `geoQ` name, and record them.
    fn route(&mut self, compiled: &CompiledSubscription, geo_q: Option<PlacedGeoQ>) -> Membership {
        let key = compiled.key;
        let mut selectors = SelectorRouting::of(compiled, if geo_q.is_some() { Placed::ByPlace } else { Placed::ByType });
        let places = geo_q.map(|geo_q| self.geo.place(key, geo_q, mem::take(&mut selectors.by_place)));
        if selectors.wildcard {
            self.wildcard.insert(key);
        }
        for (type_name, selector) in &selectors.by_type {
            self.by_type.entry(type_name.clone()).or_default().insert(*selector); // clone: the index takes an owned key while the selectors keep theirs
        }
        for (id, selector) in &selectors.by_entity_id {
            self.by_entity_id.entry(id.clone()).or_default().insert(*selector); // clone: the index takes an owned key while the selectors keep theirs
        }
        for trigger in &compiled.triggers {
            self.by_trigger[trigger_slot(*trigger)].insert(key);
        }
        let watched_attributes = if let Some(watched) = &compiled.watched_attrs {
            for name in watched {
                self.by_watched_attribute.entry(name.clone()).or_default().insert(key); // clone: the index takes an owned key while the compiled subscription keeps its names
            }
            watched.iter().cloned().collect() // clone: the reverse map owns its bucket names
        } else {
            self.watch_all.insert(key);
            Vec::new()
        };
        Membership {
            selectors,
            triggers: compiled.triggers.clone(), // clone: the reverse map owns the trigger list it will unindex
            watched_attributes,
            watch_all: compiled.watched_attrs.is_none(),
            places,
        }
    }

    /// Unindex the subscription with this identifier and drop the selections
    /// it superseded: it is no longer notified of changes (clause 5.8.6).
    pub fn remove(&mut self, id: &Identifier) -> Option<Arc<CompiledSubscription>> {
        self.superseded.forget(id);
        self.unindex(id)
    }

    /// Unindex the subscription in force with this identifier, walking only
    /// the buckets and place partitions its membership record names.
    fn unindex(&mut self, id: &Identifier) -> Option<Arc<CompiledSubscription>> {
        let key = self.keys_by_id.remove(id)?;
        let compiled = self.entries.remove(&key);
        if let Some(membership) = self.membership.remove(&key) {
            if let Some(places) = &membership.places {
                self.geo.unplace(id, key, places);
            }
            self.wildcard.remove(&key);
            for type_name in membership.type_buckets() {
                Self::drop_selectors(&mut self.by_type, type_name, key);
            }
            for entity_id in membership.id_buckets() {
                Self::drop_selectors(&mut self.by_entity_id, entity_id, key);
            }
            for trigger in membership.triggers {
                self.by_trigger[trigger_slot(trigger)].remove(&key);
            }
            for name in &membership.watched_attributes {
                Self::drop_member(&mut self.by_watched_attribute, name, key);
            }
            self.watch_all.remove(&key);
        }
        compiled
    }

    /// Remove the selectors of `key` from `bucket`, dropping the bucket once
    /// it is empty.
    fn drop_selectors<K: Hash + Eq>(buckets: &mut HashMap<K, FxHashSet<SelectorRef>>, bucket: &K, key: SubscriptionKey) {
        if let Some(refs) = buckets.get_mut(bucket) {
            refs.retain(|selector| selector.subscription != key);
            if refs.is_empty() {
                buckets.remove(bucket);
            }
        }
    }

    /// Remove `key` from `bucket`, dropping the bucket once it is empty.
    fn drop_member<K: Hash + Eq>(buckets: &mut HashMap<K, FxHashSet<SubscriptionKey>>, bucket: &K, key: SubscriptionKey) {
        if let Some(keys) = buckets.get_mut(bucket) {
            keys.remove(&key);
            if keys.is_empty() {
                buckets.remove(bucket);
            }
        }
    }

    /// Route one event through the funnel, by its selectors and by the place
    /// `placement` reaches, and evaluate the survivors with the authoritative
    /// matcher.
    ///
    /// The trigger stage keeps a subscription listening to any trigger the
    /// change raises; the matcher then decides whether one of them was raised
    /// on a watched attribute. A subscription routed by place is a box hit,
    /// whose `geoQ` the caller judges with its other entity filters.
    pub fn find_matching(&self, event: &ChangeEvent, placement: Placement<'_, '_>) -> MatchOutcome {
        let mut routed = self.route_selectors(event);
        let placed = self.geo.route(&event.entity_types, placement, &self.keys_by_id);
        let placed_count = placed.len();
        routed.extend(placed);
        let routed_count = routed.len();
        let listening: Vec<&FxHashSet<SubscriptionKey>> = event
            .change
            .triggers()
            .into_iter()
            .map(|trigger| &self.by_trigger[trigger_slot(trigger)])
            .collect();
        let watching = self.watching_changed_attributes(event);
        let watched: Vec<SubscriptionKey> = routed
            .into_iter()
            .filter(|key| listening.iter().any(|keys| keys.contains(key)))
            .filter(|key| self.watch_all.contains(key) || watching.iter().any(|keys| keys.contains(key)))
            .collect();
        let candidates: Vec<&Arc<CompiledSubscription>> = watched.iter().filter_map(|key| self.entries.get(key)).collect();
        let evaluated = candidates.len();
        let matched: Vec<Arc<CompiledSubscription>> = candidates
            .into_iter()
            .filter(|subscription| matches_subscription(subscription, event))
            .map(Arc::clone)
            .collect();
        MatchOutcome {
            funnel: CandidateFunnel {
                active: self.entries.len(),
                placed: placed_count,
                routed: routed_count,
                watched: watched.len(),
                evaluated,
                matched: matched.len(),
            },
            matched,
        }
    }

    /// The superseded selections that stood when a change committed at
    /// `committed_at` and select `event`, each of a subscription still notified
    /// of changes as it now stands.
    ///
    /// The superseded selections are few and live only while evaluation lags
    /// behind an update, so each is matched directly rather than routed.
    pub fn find_superseded_matching(&self, event: &ChangeEvent, committed_at: StoreInstant) -> Vec<Arc<CompiledSubscription>> {
        let now = Utc::now();
        self.superseded
            .standing_at(committed_at)
            .filter(|selection| self.get(&selection.id).is_some_and(|current| current.notifies_on_change_at(now)))
            .filter(|selection| selects_change(selection, event))
            .map(Arc::clone)
            .collect()
    }

    /// Whether `subscription` is the version in force rather than a superseded
    /// one.
    #[must_use]
    pub fn is_in_force(&self, subscription: &CompiledSubscription) -> bool {
        self.get(&subscription.id).is_some_and(|current| ptr::eq(current.as_ref(), subscription))
    }

    /// Whether a subscription in force is routed by place for an Entity typed
    /// `types`: only then can a change of it reach one through its instances.
    #[must_use]
    pub fn places_by_geo(&self, types: &[EntityTypeName]) -> bool {
        self.geo.places(types)
    }

    /// Whether a superseded selection is no longer awaited by any change
    /// committed at or after `floor`, the earliest commit instant evaluation
    /// still holds (`None` when it holds none).
    #[must_use]
    pub fn releases_superseded(&self, floor: Option<StoreInstant>) -> bool {
        self.superseded.releases(floor)
    }

    /// Drop every superseded selection no change committed at or after
    /// `floor` can have committed under.
    pub fn release_superseded(&mut self, floor: Option<StoreInstant>) {
        self.superseded.release(floor);
    }

    /// Number of superseded selections kept.
    #[must_use]
    pub const fn superseded_len(&self) -> usize {
        self.superseded.len()
    }

    /// Selector stage: the wildcard bucket, plus every selector whose indexed
    /// type and/or id the event hits in the combination its shape demands.
    fn route_selectors(&self, event: &ChangeEvent) -> FxHashSet<SubscriptionKey> {
        let mut routed: FxHashSet<SubscriptionKey> = self.wildcard.iter().copied().collect();
        let id_hits = self.by_entity_id.get(&event.entity_id);
        for selector in event.entity_types.iter().filter_map(|type_name| self.by_type.get(type_name.as_str())).flatten() {
            match selector.shape {
                SelectorShape::TypeOnly => {
                    routed.insert(selector.subscription);
                }
                SelectorShape::TypeAndId => {
                    if id_hits.is_some_and(|hits| hits.contains(selector)) {
                        routed.insert(selector.subscription);
                    }
                }
                SelectorShape::IdOnly => {}
            }
        }
        for selector in id_hits.into_iter().flatten() {
            match selector.shape {
                SelectorShape::IdOnly => {
                    routed.insert(selector.subscription);
                }
                SelectorShape::TypeOnly | SelectorShape::TypeAndId => {}
            }
        }
        routed
    }

    /// Watched-attribute stage, looked up once per event: the buckets of the
    /// subscriptions watching an attribute the event changed. A subscription
    /// without `watchedAttributes` admits every event; one with them admits an
    /// event whose changed attributes land it in one of these buckets.
    fn watching_changed_attributes(&self, event: &ChangeEvent) -> Vec<&FxHashSet<SubscriptionKey>> {
        event
            .change
            .attributes()
            .into_iter()
            .filter_map(|name| self.by_watched_attribute.get(name.as_str()))
            .collect()
    }
}
