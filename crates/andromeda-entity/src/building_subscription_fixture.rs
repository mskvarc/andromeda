//! One matching Building subscription, as the subscription cache learns it
//! from its store.
//!
//! The durable-match tests of every mutation path and the side-effect drain's
//! durable settlement tests match against the same subscription, so its stored
//! form and the cache loaded with it live here rather than in either harness.

use andromeda_context_commit::{store_instant::StoreInstant, subscription_key::SubscriptionKey};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::subscription::Subscription;
use andromeda_ngsi_ld_query::{
    filter::language_matching::LanguageMatching,
    projection::{expanded_projection_list::ExpandedProjectionList, expanded_projection_term::ExpandedProjectionTerm},
};
use andromeda_subscription::{
    cache::SubscriptionCache,
    compilation::compile_subscription,
    error::SubscriptionError,
    notifying_since::NotifyingSince,
    store::subscription_lookup::SubscriptionLookup,
    stored_subscription::StoredSubscription,
};
use andromeda_tenancy::tenant_ref::TenantRef;
use async_trait::async_trait;
use iri_rs::IriBuf;
use sonic_rs::json;
use std::sync::Arc;

/// The expanded Building type both the fixture entities and the subscription
/// selector carry.
pub(crate) const BUILDING_TYPE_IRI: &str = "https://uri.etsi.org/ngsi-ld/default-context/Building";
/// The subscription every Building change is matched against.
const SUBSCRIPTION_ID: &str = "urn:ngsi-ld:Subscription:durable-test";
/// The surrogate key the fixture subscription is stored under.
const SUBSCRIPTION_KEY: i64 = 1;
/// A second subscription matching every Building change alike.
const TWIN_SUBSCRIPTION_ID: &str = "urn:ngsi-ld:Subscription:durable-twin";
/// The surrogate key the second subscription is stored under.
const TWIN_SUBSCRIPTION_KEY: i64 = 2;
/// Every trigger clause 5.2.12 defines, so the subscription matches every
/// change of the Building.
const EVERY_TRIGGER: &[&str] = &[
    "entityCreated",
    "entityUpdated",
    "entityDeleted",
    "attributeCreated",
    "attributeUpdated",
    "attributeDeleted",
];

/// A subscription cache for the live branch holding the one Building
/// subscription.
pub(crate) async fn building_subscription_cache() -> Arc<SubscriptionCache> {
    subscription_cache_of(vec![(SUBSCRIPTION_ID, SUBSCRIPTION_KEY)], EVERY_TRIGGER).await
}

/// A subscription cache for the live branch holding one Building
/// subscription listening for `entityUpdated` alone, which Table 5.2.12-1
/// defines to include `attributeDeleted`.
pub(crate) async fn entity_updated_building_subscription_cache() -> Arc<SubscriptionCache> {
    subscription_cache_of(vec![(SUBSCRIPTION_ID, SUBSCRIPTION_KEY)], &["entityUpdated"]).await
}

/// A subscription cache for the live branch holding two Building
/// subscriptions, so one change matches twice.
pub(crate) async fn twin_building_subscription_cache() -> Arc<SubscriptionCache> {
    subscription_cache_of(
        vec![(SUBSCRIPTION_ID, SUBSCRIPTION_KEY), (TWIN_SUBSCRIPTION_ID, TWIN_SUBSCRIPTION_KEY)],
        EVERY_TRIGGER,
    )
    .await
}

/// A subscription cache for the live branch holding the one Building
/// subscription, its notification picking the attribute `picked` alone.
pub(crate) fn picking_building_subscription_cache(picked: &str) -> Arc<SubscriptionCache> {
    let mut stored = stored_building_subscription(SUBSCRIPTION_ID, SUBSCRIPTION_KEY, EVERY_TRIGGER);
    let picked = ExpandedProjectionTerm::Attribute {
        iri: IriBuf::new(picked.to_owned()).expect("a valid IRI"),
        linked: Vec::new(),
    };
    stored.subscription.notification.pick = Some(vec![ExpandedProjectionList::from(vec![picked])]);
    let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
    cache.insert(&ContextTarget::Live, compile_subscription(&stored, LanguageMatching::TagEquality));
    Arc::new(cache)
}

/// A subscription cache for the live branch loaded with the Building
/// subscriptions `subscriptions` identifies, each by its identifier and key,
/// all listening for `triggers`.
async fn subscription_cache_of(subscriptions: Vec<(&'static str, i64)>, triggers: &'static [&'static str]) -> Arc<SubscriptionCache> {
    let cache = Arc::new(SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality));
    cache
        .reload(&ContextTarget::Live, &FixtureSubscriptionStore { subscriptions, triggers })
        .await
        .expect("the fixture subscriptions reload");
    cache
}

/// A subscription store holding the Building subscriptions the cache reloads
/// once to learn.
struct FixtureSubscriptionStore {
    /// The identifier and key of each Building subscription held, all of them
    /// active.
    subscriptions: Vec<(&'static str, i64)>,
    /// The triggers every one of them listens for.
    triggers: &'static [&'static str],
}

/// Build a stored Building subscription the cache matches against, identified
/// by `id`, stored under `key` and listening for `triggers`.
///
/// It is stored in expanded form (its selector carries the expanded Building
/// IRI) and has been active and selecting since 2020, so every change the tests
/// commit is owed to it.
fn stored_building_subscription(id: &str, key: i64, triggers: &[&str]) -> StoredSubscription {
    let subscription = sonic_rs::from_value::<Subscription>(&json!({
        "id": id,
        "type": "Subscription",
        "entities": [{"type": BUILDING_TYPE_IRI}],
        "notificationTrigger": triggers,
        "notification": {"endpoint": {"uri": "http://localhost/notify"}},
        "status": "active",
        "createdAt": "2020-01-01T00:00:00Z",
        "modifiedAt": "2020-01-01T00:00:00Z"
    }))
    .expect("a valid fixture subscription");
    let key = SubscriptionKey::try_from(key).expect("a valid fixture subscription key");
    let since = StoreInstant::new(subscription.lifecycle.created_at);
    StoredSubscription {
        key,
        subscription,
        notifying_since: NotifyingSince {
            active: since,
            selected: since,
        },
    }
}

/// The fixture subscription's surrogate key, as the store would have assigned it.
pub(crate) fn subscription_key() -> SubscriptionKey {
    SubscriptionKey::try_from(SUBSCRIPTION_KEY).expect("the fixture subscription key is positive")
}

#[async_trait]
impl SubscriptionLookup for FixtureSubscriptionStore {
    async fn get(&self, _target: &ContextTarget, id: &Identifier) -> Result<Option<StoredSubscription>, SubscriptionError> {
        Ok(self
            .subscriptions
            .iter()
            .find(|(held, _)| *held == id.as_str())
            .map(|(held, key)| stored_building_subscription(held, *key, self.triggers)))
    }

    async fn list_active(&self, _target: &ContextTarget) -> Result<Vec<StoredSubscription>, SubscriptionError> {
        Ok(self
            .subscriptions
            .iter()
            .map(|(id, key)| stored_building_subscription(id, *key, self.triggers))
            .collect())
    }
}
