//! The reverse map from a subscription to the index buckets it occupies.
//!
//! Removal walks only these buckets instead of every bucket in the index, so
//! evicting one subscription costs its own fan-out rather than the whole
//! index size.

use crate::{
    geo_routing::PlaceSlots,
    selector_routing::{SelectorRef, SelectorRouting},
};
use andromeda_context_commit::subscription_key::SubscriptionKey;
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, entity_type_iri::EntityTypeIri, identifier::Identifier};
use andromeda_ngsi_ld_model::notification::NotificationTrigger;
use rustc_hash::FxHashSet;
use std::{collections::HashMap, hash::Hash};

/// Every bucket one indexed subscription was placed in.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Membership {
    /// Selector placements by type and by id, and whether the wildcard bucket
    /// holds the subscription.
    pub selectors: SelectorRouting,
    /// Trigger buckets the subscription occupies.
    pub triggers: Vec<NotificationTrigger>,
    /// Watched-attribute buckets the subscription occupies; empty when it
    /// watches every attribute or none.
    pub watched_attributes: Vec<AttributeIri>,
    /// Whether the subscription is in the watch-all bucket, meaning it carries
    /// no `watchedAttributes` restriction.
    pub watch_all: bool,
    /// The place partitions the subscription occupies, `None` when it is
    /// routed by type.
    pub places: Option<PlaceSlots>,
}

impl Membership {
    /// The type buckets the subscription occupies, each once.
    pub fn type_buckets(&self) -> impl Iterator<Item = &EntityTypeIri> {
        self.selectors.by_type.iter().map(|(name, _)| name)
    }

    /// The id buckets the subscription occupies, each once.
    pub fn id_buckets(&self) -> impl Iterator<Item = &Identifier> {
        self.selectors.by_entity_id.iter().map(|(id, _)| id)
    }
}

/// Remove the selectors of `key` from `bucket`, dropping the bucket once it is
/// empty.
pub(crate) fn drop_selectors<K: Hash + Eq>(buckets: &mut HashMap<K, FxHashSet<SelectorRef>>, bucket: &K, key: SubscriptionKey) {
    if let Some(refs) = buckets.get_mut(bucket) {
        refs.retain(|selector| selector.subscription != key);
        if refs.is_empty() {
            buckets.remove(bucket);
        }
    }
}

/// Remove `key` from `bucket`, dropping the bucket once it is empty.
pub(crate) fn drop_member<K: Hash + Eq>(buckets: &mut HashMap<K, FxHashSet<SubscriptionKey>>, bucket: &K, key: SubscriptionKey) {
    if let Some(keys) = buckets.get_mut(bucket) {
        keys.remove(&key);
        if keys.is_empty() {
            buckets.remove(bucket);
        }
    }
}
