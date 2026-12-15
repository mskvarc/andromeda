//! The subscriptions listening to each notification trigger, one bucket per
//! trigger, so a change finds the buckets of the triggers it raised without a
//! map lookup.

use andromeda_context_commit::subscription_key::SubscriptionKey;
use andromeda_ngsi_ld_model::notification::NotificationTrigger;
use rustc_hash::FxHashSet;
use strum::EnumCount;

/// One bucket of subscriptions per notification trigger.
#[derive(Debug, Default)]
pub(crate) struct TriggerBuckets([FxHashSet<SubscriptionKey>; NotificationTrigger::COUNT]);

impl TriggerBuckets {
    /// File `key` in the bucket of each of `triggers`.
    pub(crate) fn file(&mut self, key: SubscriptionKey, triggers: &[NotificationTrigger]) {
        for trigger in triggers {
            self.0[slot(*trigger)].insert(key);
        }
    }

    /// Take `key` out of the bucket of each of `triggers`.
    pub(crate) fn unfile(&mut self, key: SubscriptionKey, triggers: &[NotificationTrigger]) {
        for trigger in triggers {
            self.0[slot(*trigger)].remove(&key);
        }
    }

    /// The buckets of `triggers`.
    pub(crate) fn listening(&self, triggers: impl IntoIterator<Item = NotificationTrigger>) -> Vec<&FxHashSet<SubscriptionKey>> {
        triggers.into_iter().map(|trigger| &self.0[slot(trigger)]).collect()
    }
}

/// The place of the bucket of `trigger`.
const fn slot(trigger: NotificationTrigger) -> usize {
    match trigger {
        NotificationTrigger::EntityCreated => 0,
        NotificationTrigger::EntityUpdated => 1,
        NotificationTrigger::EntityDeleted => 2,
        NotificationTrigger::AttributeCreated => 3,
        NotificationTrigger::AttributeUpdated => 4,
        NotificationTrigger::AttributeDeleted => 5,
    }
}
