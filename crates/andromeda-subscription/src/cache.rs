//! Shared subscription cache for fast in-memory matching.
//!
//! One instance per tenant, used by both the notification worker (event
//! matching) and the entity service (notification-event generation). The
//! compiled subscriptions and every routing bucket, the place routing of their
//! `geoQ` among them, live in one [`CandidateIndex`](crate::candidate_index::CandidateIndex) per branch, behind a
//! single read-write lock, so nothing reaches a routing without the guard that
//! decides which version of a subscription is in force.
//!
//! A reload builds the branch's new index off that lock and swaps it in under
//! one short exclusive guard; the mutations applied while it builds are
//! ordered against its listing by the tickets of their reads.

mod branch_reload;
mod reload_pass;

use crate::{
    cache::{
        branch_reload::{Admission, BranchReload, JournaledChange},
        reload_pass::ReloadPass,
    },
    candidate_funnel::MatchOutcome,
    candidate_index::CandidateIndex,
    change::SubscriptionChange,
    compilation::compile_subscription,
    compiled::CompiledSubscription,
    error::SubscriptionError,
    geo_routing::Placement,
    indexed_subscription::IndexedSubscription,
    refresh_order::{RefreshOrder, RefreshTicket},
    store::subscription_lookup::SubscriptionLookup,
};
use andromeda_context_commit::{change_event::ChangeEvent, store_instant::StoreInstant};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_query::filter::language_matching::LanguageMatching;
use andromeda_ngsi_ld_query_evaluation::q::term_memo::{TermInterner, TermMemo};
use andromeda_retry::{growth::Growth, retry_delay::RetryDelay, retry_policy::RetryPolicy, schedule::BackoffSchedule};
use andromeda_tenancy::tenant_ref::TenantRef;
use chrono::Utc;
use dashmap::DashMap;
use parking_lot::{Mutex, RwLock};
use std::{collections::HashMap, num::NonZeroU32, ops::ControlFlow, sync::Arc, time::Duration};
use tracing::{error, warn};

/// How often, and how far apart, one reconcile pass reads a subscription whose
/// store could not be reached: four reads, waiting 100, 200 and 400
/// milliseconds.
const REFRESH_RETRY: RetryPolicy = RetryPolicy {
    attempts: NonZeroU32::MIN.saturating_add(3),
    schedule: BackoffSchedule::new(Duration::from_millis(100), Duration::from_millis(400), Growth::Doubling),
};

/// Thread-safe subscription cache for fast event matching.
///
/// Reads take the index lock shared; a matching pass therefore sees one
/// consistent generation of every bucket. Writes are rare (subscription
/// lifecycle changes) and take it exclusively.
#[derive(Debug)]
pub struct SubscriptionCache {
    /// One candidate index per branch the tenant's subscriptions live on.
    indices: RwLock<HashMap<ContextTarget, CandidateIndex>>,
    /// The reload state of each branch reloaded at least once: the listing in
    /// force and the mutations journaled while a reload builds. An entry is
    /// changed under the exclusive index guard or by a reload opening or
    /// closing its journal.
    reloads: DashMap<ContextTarget, BranchReload>,
    /// The tenant each branch's place routing partitions its keys by.
    tenant: TenantRef,
    /// The broker's mode every cached subscription's target languages select
    /// keys by.
    language_matching: LanguageMatching,
    /// The order the refreshes of each subscription take effect in, and the
    /// subscriptions whose newest refresh could not reach the store: their
    /// cached entry, if any, may be stale, and
    /// [`SubscriptionCache::reconcile_dirty`] reads them again.
    refreshes: RefreshOrder,
    /// The numbers of the distinct terms of the cached subscriptions' `q`.
    terms: TermInterner,
    /// Memos idle between matching passes, each for the numbers of `terms`.
    memos: Mutex<Vec<TermMemo>>,
}

impl SubscriptionCache {
    /// Create an empty subscription cache scoped to the given tenant, its
    /// subscriptions' target languages selecting keys by `language_matching`.
    #[must_use]
    pub fn new(tenant: TenantRef, language_matching: LanguageMatching) -> SubscriptionCache {
        SubscriptionCache {
            indices: RwLock::new(HashMap::new()),
            reloads: DashMap::new(),
            tenant,
            language_matching,
            refreshes: RefreshOrder::default(),
            terms: TermInterner::new(),
            memos: Mutex::new(Vec::new()),
        }
    }

    /// An idle memo for the cached subscriptions' terms, or a new one, for one
    /// matching pass. [`SubscriptionCache::return_memo`] gives it back.
    pub fn take_memo(&self) -> TermMemo {
        self.memos.lock().pop().unwrap_or_else(|| TermMemo::new(&self.terms))
    }

    /// Keeps `memo` for the next matching pass.
    pub fn return_memo(&self, memo: TermMemo) {
        self.memos.lock().push(memo);
    }

    /// Reload the entire cache from the subscription repository.
    ///
    /// Replaces the index of `target` with one built from every currently
    /// active subscription. The index is built without the lock and swapped
    /// in under one exclusive guard, so a matcher sees the whole index before
    /// or the whole index after. A subscription put in force or removed while
    /// the reload builds, by a read begun after the listing's mark, is
    /// replayed onto the built index; the selections updates superseded go
    /// with the index replaced.
    ///
    /// # Errors
    ///
    /// Returns the store's failure when the active subscriptions of `target`
    /// cannot be listed ([`SubscriptionError::Persistence`] for an adapter
    /// failure, [`SubscriptionError::Representation`] for a stored row that no
    /// longer reads back as a subscription). The cache is left untouched in
    /// either case.
    pub async fn reload(&self, target: &ContextTarget, lookup: &(impl SubscriptionLookup + ?Sized)) -> Result<(), SubscriptionError> {
        let mut pass = ReloadPass::begin(self, target);
        let subscriptions = lookup.list_active(target).await?;
        let mut built = CandidateIndex::built(
            self.tenant.clone(),
            subscriptions
                .into_iter()
                .map(|stored| compile_subscription(&stored, self.language_matching))
                .map(|compiled| IndexedSubscription::new(Arc::new(self.numbered(compiled)))),
        );
        pass.catch_up(&mut built);
        pass.swap(built);
        Ok(())
    }

    /// Handle a single subscription change event (upsert or removal).
    ///
    /// An upsert makes one read, as [`SubscriptionCache::refresh`] does. When
    /// the store cannot be reached the subscription is marked dirty for
    /// [`SubscriptionCache::reconcile_dirty`] to read again, because the
    /// change stream offers no retry and the caller is a request that must not
    /// wait on the store. A removal takes effect after every refresh of the
    /// subscription already begun, so none of them can index it again.
    ///
    /// # Errors
    ///
    /// Returns the read failure, as [`SubscriptionCache::refresh`] reports it.
    /// The cached entry is left as it was.
    pub async fn handle_change(&self, change: &SubscriptionChange, lookup: &(impl SubscriptionLookup + ?Sized)) -> Result<(), SubscriptionError> {
        match change {
            SubscriptionChange::Upserted { target, id } => self.refresh(target, id, lookup).await,
            SubscriptionChange::Deleted { target, id } => {
                let removal = self.refreshes.begin(target, id);
                let ticket = removal.ticket();
                removal.answered(|| self.take_out_of_force(target, ticket, id));
                Ok(())
            }
        }
    }

    /// Re-read one subscription from the store and index it as it now stands:
    /// compiled while it is notified, dropped once it is not or no longer
    /// exists.
    ///
    /// A read whose store cannot be reached marks the subscription dirty; an
    /// answer, or a fault no later read is expected to mend, clears the mark.
    /// Refreshes of one subscription run concurrently and take effect in the
    /// order they began, so a slow read neither overwrites a newer answer nor
    /// clears the mark a newer failed read set.
    ///
    /// # Errors
    ///
    /// Returns the store's failure when the subscription cannot be read:
    /// [`SubscriptionError::Persistence`] for an adapter failure,
    /// [`SubscriptionError::Representation`] for a stored row that no longer
    /// reads back as a subscription. The cached entry is left as it was, so a
    /// caller can tell a subscription that is gone from one it could not see.
    pub async fn refresh(&self, target: &ContextTarget, id: &Identifier, lookup: &(impl SubscriptionLookup + ?Sized)) -> Result<(), SubscriptionError> {
        let read = self.refreshes.begin(target, id);
        let ticket = read.ticket();
        match lookup.get(target, id).await {
            Ok(stored) => {
                let notified = stored
                    .filter(|stored| stored.subscription.lifecycle.standing.notifies_at(Utc::now()))
                    .map(|stored| compile_subscription(&stored, self.language_matching));
                read.answered(|| match notified {
                    Some(compiled) => self.put_in_force(target, ticket, compiled),
                    None => self.take_out_of_force(target, ticket, id),
                });
                Ok(())
            }
            Err(error) => {
                read.failed(&error);
                Err(error)
            }
        }
    }

    /// Read every dirty subscription again, up to four reads each, waiting
    /// 100, 200 and 400 milliseconds between them while the store cannot be
    /// reached.
    ///
    /// A subscription whose store stays out of reach stays dirty for the next
    /// pass. One whose read fails with a fault no retry mends (an unreadable
    /// stored row) is read once and no longer dirty: it stays as cached until
    /// it changes again or the cache is reloaded.
    pub async fn reconcile_dirty(&self, lookup: &(impl SubscriptionLookup + ?Sized), delay: &dyn RetryDelay) {
        for (target, id) in self.refreshes.unreachable() {
            let retryable = |error: &SubscriptionError, retry| {
                warn!("Failed to load subscription {} for cache reconcile (retry {}): {}", id, retry, error);
                error.is_transient()
            };
            let mut run = REFRESH_RETRY.start(delay);
            let outcome = loop {
                let outcome = self.refresh(&target, &id, lookup).await;
                if let ControlFlow::Break(settled) = run.settle(outcome, &retryable).await {
                    break settled;
                }
            };
            match outcome {
                Ok(()) => {}
                Err(error) if error.is_transient() => warn!("Subscription {} stays as cached until the next reconcile: {}", id, error),
                Err(error) => error!(
                    "Subscription {} cannot be read and is no longer reconciled; it stays as cached until it changes or the cache reloads: {}",
                    id, error
                ),
            }
        }
    }

    /// Number of subscriptions awaiting [`SubscriptionCache::reconcile_dirty`].
    pub fn dirty_len(&self) -> usize {
        self.refreshes.unreachable_len()
    }

    /// Index one compiled subscription, replacing any earlier entry with the
    /// same identifier: its routing and the version in force change under one
    /// exclusive guard. Its place is prepared before the guard is taken, so a
    /// large reference geometry does not hold up the matchers.
    ///
    /// The call draws its ticket when it is made, as the read the subscription
    /// comes from: call it after the change it reflects has committed. A
    /// reload whose listing was read after that ticket and has already
    /// swapped in holds what this call would put in force or something newer,
    /// so the call is then dropped.
    pub fn insert(&self, target: &ContextTarget, compiled: CompiledSubscription) {
        self.put_in_force(target, self.refreshes.ticket(), compiled);
    }

    /// Index `compiled` as read under `ticket`, unless the listing in force
    /// was read after it; a reload building meanwhile journals it.
    fn put_in_force(&self, target: &ContextTarget, ticket: RefreshTicket, compiled: CompiledSubscription) {
        let indexed = IndexedSubscription::new(Arc::new(self.numbered(compiled)));
        let mut indices = self.indices.write();
        let journaled = || JournaledChange::Upserted(indexed.clone()); // clone: the journal keeps what a reload replays while the index takes the original
        match self.admit(target, ticket, journaled) {
            Admission::Apply => self.branch_index(&mut indices, target).insert(indexed),
            Admission::Stale => {}
        }
    }

    /// Drop the subscription `id` as read under `ticket`, unless the listing
    /// in force was read after it; a reload building meanwhile journals it.
    fn take_out_of_force(&self, target: &ContextTarget, ticket: RefreshTicket, id: &Identifier) {
        let mut indices = self.indices.write();
        let removal = || JournaledChange::Removed(id.clone()); // clone: the journal owns the identifier a reload replays
        match self.admit(target, ticket, removal) {
            Admission::Apply => {
                if let Some(index) = indices.get_mut(target) {
                    index.remove(id);
                }
            }
            Admission::Stale => {}
        }
    }

    /// Whether a mutation of `target` read under `ticket` takes effect. Called
    /// with the exclusive index guard held, so a reload's swap sees every
    /// mutation it journals.
    fn admit(&self, target: &ContextTarget, ticket: RefreshTicket, change: impl FnOnce() -> JournaledChange) -> Admission {
        self.reloads.get_mut(target).map_or(Admission::Apply, |mut branch| branch.admit(ticket, change))
    }

    /// The candidate index of `target` in `indices`, created empty for a
    /// branch not seen before.
    fn branch_index<'i>(&self, indices: &'i mut HashMap<ContextTarget, CandidateIndex>, target: &ContextTarget) -> &'i mut CandidateIndex {
        indices.entry(target.clone()).or_insert_with(|| CandidateIndex::new(self.tenant.clone()))
    }

    /// `compiled` with the terms of its `q` numbered by this cache.
    fn numbered(&self, mut compiled: CompiledSubscription) -> CompiledSubscription {
        compiled.number_terms(&self.terms);
        compiled
    }

    /// Drop the subscription with this identifier and its routing, under one
    /// exclusive guard.
    ///
    /// The call draws its ticket when it is made, as the read that found the
    /// subscription gone: call it after the removal has committed. A reload
    /// whose listing was read after that ticket and has already swapped in
    /// holds the subscription's state at that read or a newer one, so the call
    /// is then dropped.
    pub fn remove(&self, target: &ContextTarget, id: &Identifier) {
        self.take_out_of_force(target, self.refreshes.ticket(), id);
    }

    /// Find all compiled subscriptions that match the given change event.
    ///
    /// Routes the event through the candidate funnel (selectors and the place
    /// `placement` reaches, trigger, watched attributes) and evaluates the
    /// authoritative matcher only on the survivors. The outcome carries the
    /// funnel counts for the caller to log and record.
    pub fn find_matching(&self, target: &ContextTarget, event: &ChangeEvent, placement: Placement<'_, '_>) -> MatchOutcome {
        self.indices
            .read()
            .get(target)
            .map_or_else(MatchOutcome::default, |index| index.find_matching(event, placement))
    }

    /// Find every compiled subscription a live change committed at
    /// `committed_at` matches under the selection that stood at its commit
    /// (clause 5.8.6): one in force, as [`SubscriptionCache::find_matching`]
    /// finds it, whose selection began at or before the commit, and each
    /// superseded selection that stood then.
    ///
    /// Both are read under one lock, so an update applied meanwhile neither
    /// hides the version that stood at the commit nor offers it twice.
    pub fn find_matching_committed_at(
        &self,
        target: &ContextTarget,
        event: &ChangeEvent,
        committed_at: StoreInstant,
        placement: Placement<'_, '_>,
    ) -> MatchOutcome {
        self.indices.read().get(target).map_or_else(MatchOutcome::default, |index| {
            let mut outcome = index.find_matching(event, placement);
            outcome.matched.retain(|in_force| in_force.notifying_since.selected <= committed_at);
            outcome.matched.extend(index.find_superseded_matching(event, committed_at));
            outcome
        })
    }

    /// Whether a subscription in force in `target` is routed by place for an
    /// Entity typed `types`, so a change of it has to be matched with its
    /// state at hand.
    pub fn places_by_geo(&self, target: &ContextTarget, types: &[EntityTypeName]) -> bool {
        self.indices.read().get(target).is_some_and(|index| index.places_by_geo(types))
    }

    /// Whether `subscription` is the version in force in `target` rather than
    /// a selection an update superseded.
    pub fn is_in_force(&self, target: &ContextTarget, subscription: &CompiledSubscription) -> bool {
        self.indices.read().get(target).is_some_and(|index| index.is_in_force(subscription))
    }

    /// Drop every superseded selection no change still to be evaluated can
    /// have committed under: none is when `floor`, the earliest commit instant
    /// evaluation still holds, is at or after the selection's end, or when
    /// evaluation holds no change (`None`).
    ///
    /// The exclusive lock is taken only when a selection can be dropped.
    pub fn release_superseded(&self, floor: Option<StoreInstant>) {
        if !self.indices.read().values().any(|index| index.releases_superseded(floor)) {
            return;
        }
        for index in self.indices.write().values_mut() {
            index.release_superseded(floor);
        }
    }

    /// Number of superseded selections kept for `target`.
    pub fn superseded_len(&self, target: &ContextTarget) -> usize {
        self.indices.read().get(target).map_or(0, CandidateIndex::superseded_len)
    }

    /// Look up a single compiled subscription by ID.
    pub fn get(&self, target: &ContextTarget, id: &Identifier) -> Option<Arc<CompiledSubscription>> {
        self.indices.read().get(target).and_then(|index| index.get(id).map(Arc::clone))
    }

    /// Returns the number of cached subscriptions.
    pub fn len(&self, target: &ContextTarget) -> usize {
        self.indices.read().get(target).map_or(0, CandidateIndex::len)
    }

    /// Whether the cache contains no compiled subscriptions.
    pub fn is_empty(&self, target: &ContextTarget) -> bool {
        self.len(target) == 0
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        answering_store::{AnsweringStore, ListedSubscription, StoredAnswer},
        cache::{REFRESH_RETRY, SubscriptionCache, reload_pass::ReloadPass},
        candidate_index::CandidateIndex,
        change::SubscriptionChange,
        change_filters::{HopResolution, narrow_by_change_filters},
        change_readings::{ChangeReadings, ChangedStates},
        compiled::CompiledSubscription,
        error::SubscriptionError,
        geo_filter::SubscriptionGeoFilter,
        geo_routing::Placement,
        indexed_subscription::IndexedSubscription,
        notified_members::NotifiedMembers,
        notifying_since::NotifyingSince,
    };
    use andromeda_context_commit::{change_event::ChangeEvent, store_instant::StoreInstant, subscription_key::SubscriptionKey};
    use andromeda_context_space::{context_target::ContextTarget, snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
    use andromeda_ngsi_ld_entity::{
        entity_state::EntityState,
        reads::{
            attribute_change::{AttributeChange, AttributeChangeKind},
            attribute_instance_key::AttributeInstanceKey,
        },
    };
    use andromeda_ngsi_ld_geometry::{geo_rel::GeoRel, written_geometry::WrittenGeometry};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::{
        entity_change::{EntityChange, EntityLifecycle},
        entity_selector::EntitySelector,
        notification::ChangeOrigin,
        subscription::{SubscriptionStatus, standing::SubscriptionStanding},
    };
    use andromeda_ngsi_ld_query::{
        filter::language_matching::LanguageMatching,
        geo::{compiled_geo_query::CompiledGeoQuery, geo_constraint::GeoConstraint},
        name_stage::Expanded,
        projection::expanded_projection::ExpandedProjection,
    };
    use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
    use andromeda_retry::immediate_retry_delay::ImmediateRetryDelay;
    use andromeda_tenancy::tenant_ref::TenantRef;
    use chrono::{DateTime, Utc};
    use futures::executor::block_on;
    use parking_lot::RwLockReadGuard;
    use pretty_assertions::assert_eq;
    use sonic_rs::json;
    use std::{
        collections::{HashMap, HashSet},
        num::NonZeroU32,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        thread,
        time::{Duration, Instant},
    };
    use url::Url;

    fn live_target() -> ContextTarget {
        ContextTarget::Live
    }

    fn make_compiled_sub(id: &str, key: i64, type_: &str, triggers: Vec<&str>) -> CompiledSubscription {
        CompiledSubscription {
            id: format!("urn:ngsi-ld:Subscription:{id}").parse().expect("invalid fixture subscription URI:"),
            key: SubscriptionKey::try_from(key).expect("invalid fixture subscription key:"),
            standing: SubscriptionStanding {
                status: SubscriptionStatus::Active,
                expires_at: None,
            },
            endpoint_uri: Url::parse("http://example.com/notify").expect("invalid fixture endpoint URI:"),
            endpoint_accept: None,
            endpoint_receiver_info: None,
            endpoint_notifier_info: None,
            endpoint_cooldown: None,
            endpoint_timeout: None,
            triggers: triggers
                .into_iter()
                .map(|trigger| trigger.parse().unwrap_or_else(|error| panic!("invalid fixture trigger: {error}")))
                .collect(),
            watched_attrs: None,
            selectors: vec![EntitySelector {
                id: None,
                id_pattern: None,
                type_: format!("https://example.com/{type_}").parse().expect("invalid fixture type expression:"),
            }],
            throttling_secs: None,
            time_interval_secs: None,
            notification_attributes: Vec::new(),
            notification_format: None,
            notification_sys_attrs: SysAttrsInclusion::Strip,
            notification_show_changes: false,
            jsonld_context: None,
            notifying_since: NotifyingSince {
                active: StoreInstant::new(DateTime::<Utc>::MIN_UTC),
                selected: StoreInstant::new(DateTime::<Utc>::MIN_UTC),
            },
            compiled_q: None,
            compiled_geo_q: SubscriptionGeoFilter::Unrestricted,
            compiled_scope_q: None,
            dataset_id: None,
            notification_join: None,
            notification_join_level: NonZeroU32::MIN,
            local_only: false,
            split_entities: None,
            ngsild_conformance: None,
            lang: None,
            notification_projection: ExpandedProjection::default(),
            notified_members: NotifiedMembers::default(),
        }
    }

    #[test]
    fn len_reflects_cache_size() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let target = live_target();
        assert!(cache.is_empty(&target));
        assert_eq!(cache.len(&target), 0);

        let sub1 = make_compiled_sub("sub1", 1, "Vehicle", vec!["entityCreated"]);
        cache.insert(&target, sub1);
        assert_eq!(cache.len(&target), 1);

        let sub2 = make_compiled_sub("sub2", 2, "Building", vec!["entityCreated"]);
        cache.insert(&target, sub2);
        assert_eq!(cache.len(&target), 2);
    }

    #[test]
    fn a_cached_subscription_carries_its_store_key_beside_its_identifier() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let target = live_target();
        let subscription = make_compiled_sub("keyed", 7, "Vehicle", vec!["entityCreated"]);
        let id = subscription.id.clone();
        cache.insert(&target, subscription);

        assert_eq!(cache.get(&target, &id).map(|compiled| compiled.key), SubscriptionKey::try_from(7).ok());
    }

    /// The place routing keeps a box, not the reference: the compiled `geoQ`
    /// holds the one projection, under however many covering types the
    /// subscription is placed.
    #[test]
    fn a_placed_subscription_holds_its_reference_projection_only_in_its_compiled_geo_q() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let target = live_target();
        let mut subscription = make_compiled_sub("geo", 13, "Vehicle", vec!["entityCreated"]);
        subscription.selectors.push(EntitySelector {
            id: None,
            id_pattern: None,
            type_: "https://example.com/Building".parse().expect("a valid type expression"),
        });
        let geometry = WrittenGeometry::from_encoded(r#"{"type": "Point", "coordinates": [13.4, 52.5]}"#, None)
            .expect("JSON text")
            .into_typed()
            .expect("a valid geometry");
        subscription.compiled_geo_q = SubscriptionGeoFilter::Restricts(CompiledGeoQuery::new(
            GeoRel::Intersects,
            geometry,
            "https://uri.etsi.org/ngsi-ld/location".parse().expect("a valid attribute name"),
        ));
        let id = subscription.id.clone();
        cache.insert(&target, subscription);

        let cached = cache.get(&target, &id).expect("the subscription is cached");
        let reference = cached.compiled_geo_q.restriction().expect("the subscription restricts by a geoQ").reference();
        assert_eq!(Arc::strong_count(reference), 1);
    }

    fn upserted(target: &ContextTarget, id: &Identifier) -> SubscriptionChange {
        SubscriptionChange::Upserted {
            target: target.clone(),
            id: id.clone(),
        }
    }

    /// A subscription the store could not be asked about is not a subscription
    /// the store no longer holds: the failure is reported, the cached entry
    /// stays so a caller that retries still finds it, and the subscription is
    /// marked for the reconcile pass.
    #[tokio::test]
    async fn a_refresh_the_store_cannot_answer_reports_the_failure_keeps_the_entry_and_marks_it_dirty() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let target = live_target();
        let subscription = make_compiled_sub("unreadable", 3, "Vehicle", vec!["entityCreated"]);
        let id = subscription.id.clone();
        cache.insert(&target, subscription);

        let refreshed = cache.refresh(&target, &id, &AnsweringStore::new(StoredAnswer::Unreadable)).await;

        assert!(matches!(refreshed, Err(SubscriptionError::StoreUnavailable)), "{refreshed:?}");
        assert!(cache.get(&target, &id).is_some(), "an unanswered refresh must not drop the cached subscription");
        assert_eq!(cache.dirty_len(), 1);
    }

    /// A request applies a change with one read: the retry belongs to the
    /// reconcile pass, so the request never waits on a failing store.
    #[tokio::test]
    async fn a_change_whose_read_fails_is_read_once_and_left_dirty_with_its_entry() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let target = live_target();
        let subscription = make_compiled_sub("lost", 6, "Vehicle", vec!["entityCreated"]);
        let id = subscription.id.clone();
        cache.insert(&target, subscription);
        let store = AnsweringStore::new(StoredAnswer::Unreadable);

        let handled = cache.handle_change(&upserted(&target, &id), &store).await;

        assert!(matches!(handled, Err(SubscriptionError::StoreUnavailable)), "{handled:?}");
        assert_eq!(store.reads(), 1);
        assert_eq!(cache.dirty_len(), 1);
        assert!(cache.get(&target, &id).is_some());
    }

    /// The reconcile pass reads a dirty subscription again until the store
    /// answers, then indexes it and clears the mark.
    #[tokio::test]
    async fn a_reconcile_whose_store_recovers_indexes_the_subscription_and_clears_the_dirty_mark() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let target = live_target();
        let id: Identifier = "urn:ngsi-ld:Subscription:recovering".parse().expect("a valid identifier");
        let store = AnsweringStore::new(StoredAnswer::UnreadableForReads(2));
        cache.handle_change(&upserted(&target, &id), &store).await.expect_err("the first read fails");
        assert!(cache.get(&target, &id).is_none());

        cache.reconcile_dirty(&store, &ImmediateRetryDelay).await;

        assert_eq!(cache.dirty_len(), 0);
        assert_eq!(store.reads(), 3);
        assert!(cache.get(&target, &id).is_some(), "the third read found the subscription, so it is indexed");
    }

    /// A subscription whose every read fails stays dirty after the pass spent
    /// its attempts, for the next pass to try again.
    #[tokio::test]
    async fn a_dirty_subscription_whose_every_read_fails_stays_dirty_after_the_attempts() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let target = live_target();
        let id: Identifier = "urn:ngsi-ld:Subscription:unreachable".parse().expect("a valid identifier");
        let store = AnsweringStore::new(StoredAnswer::Unreadable);
        cache.handle_change(&upserted(&target, &id), &store).await.expect_err("the read fails");

        cache.reconcile_dirty(&store, &ImmediateRetryDelay).await;

        assert_eq!(cache.dirty_len(), 1);
        assert_eq!(store.reads(), 1 + REFRESH_RETRY.attempts.get());
    }

    /// A row that cannot be decoded is not mended by reading it again, so no
    /// pass reads it.
    #[tokio::test]
    async fn a_change_whose_row_cannot_be_decoded_is_not_marked_for_reconcile() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let target = live_target();
        let id: Identifier = "urn:ngsi-ld:Subscription:undecodable".parse().expect("a valid identifier");
        let store = AnsweringStore::new(StoredAnswer::UndecodableRow);
        let handled = cache.handle_change(&upserted(&target, &id), &store).await;
        assert!(matches!(handled, Err(SubscriptionError::Representation(_))), "{handled:?}");

        cache.reconcile_dirty(&store, &ImmediateRetryDelay).await;

        assert_eq!(cache.dirty_len(), 0);
        assert_eq!(store.reads(), 1);
    }

    /// The reconcile read was sent before the change committed, and the
    /// change's own read could not reach the store: the older answer must not
    /// index the subscription, nor clear the mark the change needs.
    #[tokio::test]
    async fn a_read_older_than_a_failed_change_neither_indexes_nor_clears_the_dirty_mark() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let target = live_target();
        let stale = make_compiled_sub("raced", 10, "Vehicle", vec!["entityCreated"]);
        let id = stale.id.clone();
        let reconcile = cache.refreshes.begin(&target, &id);

        cache
            .handle_change(&upserted(&target, &id), &AnsweringStore::new(StoredAnswer::Unreadable))
            .await
            .expect_err("the change's read fails");
        reconcile.answered(|| cache.insert(&target, stale));

        assert!(cache.get(&target, &id).is_none());
        assert_eq!(cache.dirty_len(), 1);
    }

    /// A slow read answers after a newer one found the subscription gone: the
    /// older version it read is not indexed again.
    #[tokio::test]
    async fn a_read_older_than_an_answered_one_does_not_overwrite_it() -> Result<(), SubscriptionError> {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let target = live_target();
        let stale = make_compiled_sub("overtaken", 11, "Vehicle", vec!["entityCreated"]);
        let id = stale.id.clone();
        let slow = cache.refreshes.begin(&target, &id);

        cache.refresh(&target, &id, &AnsweringStore::new(StoredAnswer::Absent)).await?;
        slow.answered(|| cache.insert(&target, stale));

        assert!(cache.get(&target, &id).is_none());
        Ok(())
    }

    /// A refresh begun before the subscription was deleted answers with the
    /// version it read; the deletion is newer, so the subscription stays gone.
    #[tokio::test]
    async fn a_read_begun_before_a_deletion_does_not_index_the_subscription_again() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let target = live_target();
        let stale = make_compiled_sub("deleted-meanwhile", 12, "Vehicle", vec!["entityCreated"]);
        let id = stale.id.clone();
        let slow = cache.refreshes.begin(&target, &id);

        cache
            .handle_change(
                &SubscriptionChange::Deleted {
                    target: target.clone(),
                    id: id.clone(),
                },
                &AnsweringStore::new(StoredAnswer::Absent),
            )
            .await
            .expect("a delete reads nothing");
        slow.answered(|| cache.insert(&target, stale));

        assert!(cache.get(&target, &id).is_none());
    }

    /// A subscription deleted while it was dirty has nothing left to read.
    #[tokio::test]
    async fn a_delete_of_a_dirty_subscription_clears_the_dirty_mark() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let target = live_target();
        let id: Identifier = "urn:ngsi-ld:Subscription:deleted".parse().expect("a valid identifier");
        let store = AnsweringStore::new(StoredAnswer::Unreadable);
        cache.handle_change(&upserted(&target, &id), &store).await.expect_err("the read fails");
        assert_eq!(cache.dirty_len(), 1);

        cache
            .handle_change(
                &SubscriptionChange::Deleted {
                    target: target.clone(),
                    id: id.clone(),
                },
                &store,
            )
            .await
            .expect("a delete reads nothing");

        assert_eq!(cache.dirty_len(), 0);
        assert_eq!(store.reads(), 1);
    }

    /// A subscription the store no longer holds is dropped from the cache.
    #[tokio::test]
    async fn a_refresh_that_finds_the_subscription_gone_drops_it() -> Result<(), SubscriptionError> {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let target = live_target();
        let subscription = make_compiled_sub("gone", 4, "Vehicle", vec!["entityCreated"]);
        let id = subscription.id.clone();
        cache.insert(&target, subscription);

        cache.refresh(&target, &id, &AnsweringStore::new(StoredAnswer::Absent)).await?;

        assert!(cache.get(&target, &id).is_none());
        Ok(())
    }

    fn at(unix_seconds: i64) -> StoreInstant {
        StoreInstant::new(DateTime::from_timestamp(unix_seconds, 0).expect("a fixture timestamp in range"))
    }

    /// The one Vehicle subscription every version below is of, watching
    /// `attribute` as it does since `selected`.
    fn watching(attribute: &str, selected: i64) -> CompiledSubscription {
        let mut subscription = make_compiled_sub("churn", 9, "Vehicle", vec!["attributeUpdated"]);
        subscription.watched_attrs = Some(
            [format!("https://example.com/{attribute}").parse().expect("a valid attribute name")]
                .into_iter()
                .collect(),
        );
        subscription.notifying_since = NotifyingSince {
            active: at(0),
            selected: at(selected),
        };
        subscription
    }

    /// An update of `attribute` on a Vehicle.
    fn update_of(attribute: &str) -> ChangeEvent {
        ChangeEvent::builder()
            .entity_id("urn:ngsi-ld:Vehicle:1".parse().expect("a valid identifier"))
            .entity_types(vec!["https://example.com/Vehicle".parse().expect("a valid type name")])
            .change(EntityChange::new(
                EntityLifecycle::Modified,
                vec![AttributeChange {
                    key: AttributeInstanceKey {
                        attr: format!("https://example.com/{attribute}").parse().expect("a valid attribute name"),
                        dataset_id: None,
                    },
                    kind: AttributeChangeKind::Updated,
                }],
            ))
            .occurred_at(Utc::now())
            .origin(ChangeOrigin::Local)
            .build()
    }

    /// The `watchedAttributes` of each version a change committed at
    /// `committed_at` was matched by.
    fn matched_watching(cache: &SubscriptionCache, attribute: &str, committed_at: i64) -> Vec<Vec<String>> {
        cache
            .find_matching_committed_at(&live_target(), &update_of(attribute), at(committed_at), Placement::Unprobed)
            .matched
            .iter()
            .map(|version| version.watched_attrs.iter().flatten().map(ToString::to_string).collect())
            .collect()
    }

    /// `seq` is watched from 1 000, `other` from 2 000.
    fn reselected() -> SubscriptionCache {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        cache.insert(&live_target(), watching("seq", 1_000));
        cache.insert(&live_target(), watching("other", 2_000));
        cache
    }

    /// Clause 5.8.6: a change of `seq` committed at 1 500, while `seq` was
    /// watched, is owed however late it is evaluated.
    #[test]
    fn a_change_committed_under_a_superseded_selection_is_matched_by_it() {
        let cache = reselected();
        assert_eq!(matched_watching(&cache, "seq", 1_500), vec![vec!["https://example.com/seq".to_owned()]]);
        assert_eq!(matched_watching(&cache, "other", 1_500), Vec::<Vec<String>>::new());
    }

    #[test]
    fn a_change_committed_after_the_update_is_matched_only_by_the_selection_in_force() {
        let cache = reselected();
        assert_eq!(matched_watching(&cache, "seq", 2_500), Vec::<Vec<String>>::new());
        assert_eq!(matched_watching(&cache, "other", 2_500), vec![vec!["https://example.com/other".to_owned()]]);
        assert_eq!(
            matched_watching(&cache, "other", 2_000),
            vec![vec!["https://example.com/other".to_owned()]],
            "the update's own instant is the new selection's"
        );
    }

    /// The versions' intervals are disjoint, so a change both select is
    /// matched once, by the one in force at its commit.
    #[test]
    fn a_change_two_versions_select_is_matched_once_by_the_one_that_stood_at_its_commit() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        cache.insert(&live_target(), watching("seq", 1_000));
        let mut requalified = watching("seq", 2_000);
        requalified.throttling_secs = Some(5.0);
        cache.insert(&live_target(), requalified);
        for committed_at in [1_500, 2_500] {
            let matched = cache
                .find_matching_committed_at(&live_target(), &update_of("seq"), at(committed_at), Placement::Unprobed)
                .matched;
            assert_eq!(matched.len(), 1, "committed at {committed_at}");
            let in_force = cache.is_in_force(&live_target(), &matched[0]);
            assert_eq!(in_force, committed_at >= 2_000, "committed at {committed_at}");
        }
    }

    #[test]
    fn an_update_that_keeps_the_selection_supersedes_nothing() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        cache.insert(&live_target(), watching("seq", 1_000));
        cache.insert(&live_target(), watching("seq", 1_000));
        assert_eq!(cache.superseded_len(&live_target()), 0);
    }

    /// Table 5.2.12-1 `timeInterval`: a periodic selection was owed no change.
    #[test]
    fn a_periodic_selection_is_not_kept() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let mut periodic = watching("seq", 1_000);
        periodic.time_interval_secs = Some(10.0);
        cache.insert(&live_target(), periodic);
        cache.insert(&live_target(), watching("other", 2_000));
        assert_eq!(cache.superseded_len(&live_target()), 0);
    }

    /// Clause 5.8.6 sends nothing to a Subscription no longer active, so a
    /// deleted, paused or expired one drops what it superseded.
    #[test]
    fn removing_a_subscription_drops_the_selections_it_superseded() {
        let cache = reselected();
        let id = watching("seq", 0).id;
        cache.remove(&live_target(), &id);
        assert_eq!(cache.superseded_len(&live_target()), 0);
        assert_eq!(matched_watching(&cache, "seq", 1_500), Vec::<Vec<String>>::new());
    }

    /// The selection in force decides whether the Subscription is still
    /// notified of changes; one turned periodic since is not.
    #[test]
    fn a_superseded_selection_is_not_matched_once_the_subscription_is_no_longer_notified_of_changes() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        cache.insert(&live_target(), watching("seq", 1_000));
        let mut periodic = watching("other", 2_000);
        periodic.time_interval_secs = Some(10.0);
        cache.insert(&live_target(), periodic);
        assert_eq!(cache.superseded_len(&live_target()), 1);
        assert_eq!(matched_watching(&cache, "seq", 1_500), Vec::<Vec<String>>::new());
    }

    #[test]
    fn a_superseded_selection_is_kept_while_a_change_committed_before_its_end_is_held() {
        let cache = reselected();
        cache.release_superseded(Some(at(1_999)));
        assert_eq!(cache.superseded_len(&live_target()), 1);
    }

    #[test]
    fn a_superseded_selection_is_released_once_no_change_committed_before_its_end_is_held() {
        for floor in [Some(at(2_000)), Some(at(2_500)), None] {
            let cache = reselected();
            cache.release_superseded(floor);
            assert_eq!(cache.superseded_len(&live_target()), 0, "{floor:?}");
            assert_eq!(matched_watching(&cache, "seq", 1_500), Vec::<Vec<String>>::new(), "{floor:?}");
        }
    }

    #[test]
    fn only_the_cached_version_is_in_force() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let superseded = Arc::new(watching("seq", 1_000));
        cache
            .indices
            .write()
            .entry(live_target())
            .or_insert_with(|| CandidateIndex::new(TenantRef::UnnamedDefault))
            .insert(IndexedSubscription::new(Arc::clone(&superseded)));
        cache.insert(&live_target(), watching("other", 2_000));
        let in_force = cache.get(&live_target(), &superseded.id).expect("the subscription is cached");
        assert!(cache.is_in_force(&live_target(), &in_force));
        assert!(!cache.is_in_force(&live_target(), &superseded));
    }

    /// 0.01 degrees of longitude at latitude 52.52 is about 677 m, beyond the
    /// 200 m every fence allows (clause 4.10 `near;maxDistance`).
    const HERE: [f64; 2] = [13.4, 52.52];
    const AWAY: [f64; 2] = [13.41, 52.52];
    const FAR: [f64; 2] = [13.5, 52.52];
    const LOCATION: &str = "https://uri.etsi.org/ngsi-ld/location";
    const BUILDING: &str = "https://example.com/Building";

    /// The `geoQ` `near;maxDistance==200` around `reference` on `location`.
    fn near(reference: [f64; 2]) -> GeoConstraint<Expanded> {
        sonic_rs::from_value(&json!({
            "georel": "near;maxDistance==200",
            "geometry": "Point",
            "coordinates": reference,
            "geoproperty": LOCATION
        }))
        .expect("a readable geoQ")
    }

    /// The one Building subscription every fence version below is of, its
    /// `geoQ` `near;maxDistance==200` around `reference` since `selected`.
    fn fence(reference: [f64; 2], selected: i64) -> CompiledSubscription {
        let mut subscription = make_compiled_sub("fence", 21, "Building", vec!["entityCreated"]);
        subscription.compiled_geo_q = SubscriptionGeoFilter::from_stored(Some(&near(reference)), "urn:ngsi-ld:Subscription:fence");
        subscription.notifying_since = NotifyingSince {
            active: at(0),
            selected: at(selected),
        };
        subscription
    }

    fn fence_id() -> Identifier {
        "urn:ngsi-ld:Subscription:fence".parse().expect("a valid identifier")
    }

    /// The creation of a Building of type `type_iri`, its `location` created.
    fn created(type_iri: &str) -> ChangeEvent {
        ChangeEvent::builder()
            .entity_id("urn:ngsi-ld:Building:1".parse().expect("a valid identifier"))
            .entity_types(vec![type_iri.parse().expect("a valid type name")])
            .change(EntityChange::new(
                EntityLifecycle::Created,
                vec![AttributeChange {
                    key: AttributeInstanceKey {
                        attr: LOCATION.parse().expect("a valid attribute name"),
                        dataset_id: None,
                    },
                    kind: AttributeChangeKind::Created,
                }],
            ))
            .occurred_at(Utc::now())
            .origin(ChangeOrigin::Local)
            .build()
    }

    /// The subscriptions `matched` that the creation `event` of `entity`
    /// satisfies the entity filters of, as the durable path narrows them.
    fn narrowed(
        cache: &SubscriptionCache,
        event: &ChangeEvent,
        entity: &EntityState,
        matched: impl FnOnce(Placement<'_, '_>) -> Vec<Arc<CompiledSubscription>>,
    ) -> HashSet<Identifier> {
        let states = ChangedStates {
            current: Some(entity),
            previous: None,
        };
        let mut readings = ChangeReadings::of(&event.change, states, Utc::now());
        readings.project_carried();
        let candidates = matched(Placement::Probed(&readings));
        narrow_by_change_filters(cache, candidates, &mut readings, HopResolution::Deferred)
            .iter()
            .map(|subscription| subscription.id.clone())
            .collect()
    }

    /// The subscriptions of `target` a Building of type `type_iri` created at
    /// `position` notifies.
    fn notified_at(cache: &SubscriptionCache, target: &ContextTarget, type_iri: &str, position: [f64; 2]) -> HashSet<Identifier> {
        let event = created(type_iri);
        narrowed(cache, &event, &building_at(type_iri, position), |placement| {
            cache.find_matching(target, &event, placement).matched
        })
    }

    /// The subscriptions in force a probe holding `indices` matches for the
    /// creation of a Building at `position` on the live branch.
    fn held_reach(cache: &SubscriptionCache, indices: &RwLockReadGuard<'_, HashMap<ContextTarget, CandidateIndex>>, position: [f64; 2]) -> HashSet<Identifier> {
        held_matches(cache, indices, BUILDING, position)
    }

    /// The subscriptions in force a probe holding `indices` matches for the
    /// creation of an Entity of type `type_iri` at `position` on the live
    /// branch.
    fn held_matches(
        cache: &SubscriptionCache,
        indices: &RwLockReadGuard<'_, HashMap<ContextTarget, CandidateIndex>>,
        type_iri: &str,
        position: [f64; 2],
    ) -> HashSet<Identifier> {
        let event = created(type_iri);
        narrowed(cache, &event, &building_at(type_iri, position), |placement| {
            indices
                .get(&live_target())
                .map_or_else(Vec::new, |index| index.find_matching(&event, placement).matched)
        })
    }

    /// An Entity of type `type_iri` whose `location` is at `position`.
    fn building_at(type_iri: &str, position: [f64; 2]) -> EntityState {
        let document = json!([{
            "@id": "urn:ngsi-ld:Building:1",
            "@type": [type_iri],
            "https://uri.etsi.org/ngsi-ld/location": [{
                "@type": ["https://uri.etsi.org/ngsi-ld/GeoProperty"],
                "https://uri.etsi.org/ngsi-ld/hasValue": [{
                    "@type": ["https://purl.org/geojson/vocab#Point"],
                    "https://purl.org/geojson/vocab#coordinates": [{"@list": [{"@value": position[0]}, {"@value": position[1]}]}]
                }]
            }]
        }]);
        EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored entity decodes")
    }

    /// Clause 5.8.6: a change committed while the version at `HERE` stood is
    /// owed to it. Once the version at `AWAY` is in force, a change at `HERE`
    /// committed before the update is matched by the superseded version, which
    /// is matched unrouted, and the version in force is routed by its own place.
    #[test]
    fn an_update_moving_a_geo_q_leaves_the_version_that_stood_at_the_commit_matched() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        cache.insert(&live_target(), fence(HERE, 1_000));
        let original = cache.get(&live_target(), &fence_id()).expect("the fence is cached");
        cache.insert(&live_target(), fence(AWAY, 2_000));
        let committed_at = |position, at_seconds| {
            let event = created(BUILDING);
            let mut versions = Vec::new();
            let ids = narrowed(&cache, &event, &building_at(BUILDING, position), |placement| {
                let matched = cache.find_matching_committed_at(&live_target(), &event, at(at_seconds), placement).matched;
                versions.extend(matched.iter().map(|version| Arc::ptr_eq(version, &original)));
                matched
            });
            (ids, versions)
        };
        assert_eq!(committed_at(HERE, 1_500), (HashSet::from([fence_id()]), vec![true]));
        assert_eq!(committed_at(AWAY, 1_500), (HashSet::new(), vec![true]));
        assert_eq!(committed_at(AWAY, 2_500), (HashSet::from([fence_id()]), vec![false]));
        assert_eq!(committed_at(HERE, 2_500), (HashSet::new(), Vec::new()));
    }

    /// The probe holds the shared guard while an update waits for the
    /// exclusive one. The update can change nothing before it holds that
    /// guard, so the probe reads the version at `HERE` in force with its own
    /// geometry, whatever the scheduling. The lock is task-fair, so `try_read`
    /// fails once the updating thread queues for the exclusive guard, which is
    /// the moment the update has done all it does unguarded.
    #[test]
    fn a_probe_holding_the_indexes_sees_one_side_of_a_concurrent_update() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        cache.insert(&live_target(), fence(HERE, 1_000));
        let original = cache.get(&live_target(), &fence_id()).expect("the fence is cached");
        thread::scope(|scope| {
            let held = cache.indices.read();
            let update = scope.spawn(|| cache.insert(&live_target(), fence(AWAY, 2_000)));
            while let Some(shared) = cache.indices.try_read() {
                drop(shared);
                thread::yield_now();
            }
            assert_eq!(held_reach(&cache, &held, HERE), HashSet::from([fence_id()]));
            assert_eq!(held_reach(&cache, &held, AWAY), HashSet::new());
            let in_force = held.get(&live_target()).and_then(|index| index.get(&fence_id()));
            assert!(in_force.is_some_and(|in_force| Arc::ptr_eq(in_force, &original)));
            drop(held);
            update.join().expect("the update completes");
        });
        assert_eq!(notified_at(&cache, &live_target(), BUILDING, HERE), HashSet::new());
        assert_eq!(notified_at(&cache, &live_target(), BUILDING, AWAY), HashSet::from([fence_id()]));
        assert!(!cache.is_in_force(&live_target(), &original));
    }

    /// The removal waits for the exclusive guard as the update above does, so
    /// the probe holding the shared one still reads the fence in force with
    /// its geometry.
    #[test]
    fn a_probe_holding_the_indexes_sees_one_side_of_a_concurrent_removal() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        cache.insert(&live_target(), fence(HERE, 1_000));
        thread::scope(|scope| {
            let held = cache.indices.read();
            let removal = scope.spawn(|| cache.remove(&live_target(), &fence_id()));
            while let Some(shared) = cache.indices.try_read() {
                drop(shared);
                thread::yield_now();
            }
            assert_eq!(held_reach(&cache, &held, HERE), HashSet::from([fence_id()]));
            assert!(held.get(&live_target()).and_then(|index| index.get(&fence_id())).is_some());
            drop(held);
            removal.join().expect("the removal completes");
        });
        assert_eq!(notified_at(&cache, &live_target(), BUILDING, HERE), HashSet::new());
        assert!(cache.get(&live_target(), &fence_id()).is_none());
    }

    #[test]
    fn a_removed_subscription_leaves_the_census() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        cache.insert(&live_target(), fence(HERE, 1_000));
        let buildings = vec![BUILDING.parse().expect("a type name")];
        assert!(cache.places_by_geo(&live_target(), &buildings));
        cache.remove(&live_target(), &fence_id());
        assert!(!cache.places_by_geo(&live_target(), &buildings));
        assert_eq!(notified_at(&cache, &live_target(), BUILDING, HERE), HashSet::new());
        assert!(cache.get(&live_target(), &fence_id()).is_none());
    }

    /// The store lists `fence`, a Vehicle subscription near `HERE`, and no
    /// longer lists `other`. The cache held `fence` as a Building subscription
    /// near `AWAY`, so the Vehicle `HERE` reaches `fence` only if the reload
    /// files the listed `geoQ`, and no Building partition reaches anything.
    #[tokio::test]
    async fn a_reload_files_the_geo_q_of_every_subscription_it_lists_and_drops_the_rest() -> Result<(), SubscriptionError> {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let mut other = fence(HERE, 1_000);
        other.id = "urn:ngsi-ld:Subscription:other".parse().expect("a valid identifier");
        other.key = SubscriptionKey::try_from(22).expect("a valid key");
        let other_id = other.id.clone();
        cache.insert(&live_target(), fence(AWAY, 1_000));
        cache.insert(&live_target(), other);
        assert_eq!(notified_at(&cache, &live_target(), BUILDING, HERE), HashSet::from([other_id.clone()]));
        assert_eq!(notified_at(&cache, &live_target(), BUILDING, AWAY), HashSet::from([fence_id()]));

        let store = AnsweringStore::listing(vec![ListedSubscription {
            id: fence_id(),
            geo_q: Some(near(HERE)),
        }]);
        cache.reload(&live_target(), &store).await?;

        let vehicle = "https://example.org/Vehicle";
        assert_eq!(notified_at(&cache, &live_target(), vehicle, HERE), HashSet::from([fence_id()]));
        assert_eq!(notified_at(&cache, &live_target(), vehicle, AWAY), HashSet::new());
        assert_eq!(notified_at(&cache, &live_target(), BUILDING, HERE), HashSet::new());
        assert_eq!(notified_at(&cache, &live_target(), BUILDING, AWAY), HashSet::new());
        assert!(cache.get(&live_target(), &fence_id()).is_some());
        assert!(cache.get(&live_target(), &other_id).is_none());
        Ok(())
    }

    #[test]
    fn a_snapshot_branch_routes_by_place() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let snapshot = ContextTarget::Snapshot(SnapshotTarget::published(
            SnapshotKey::try_from(7).expect("a positive key"),
            "urn:ngsi-ld:Snapshot:fence".parse().expect("a valid snapshot identifier"),
        ));
        cache.insert(&snapshot, fence(HERE, 1_000));
        assert_eq!(notified_at(&cache, &snapshot, BUILDING, HERE), HashSet::from([fence_id()]));
        assert_eq!(notified_at(&cache, &snapshot, BUILDING, FAR), HashSet::new());
        assert_eq!(notified_at(&cache, &live_target(), BUILDING, HERE), HashSet::new());
    }

    /// The type of every subscription an [`AnsweringStore`] lists.
    const LISTED: &str = "https://example.org/Vehicle";

    fn named(name: &str) -> Identifier {
        format!("urn:ngsi-ld:Subscription:{name}").parse().expect("a valid identifier")
    }

    /// The Building subscription `name`, keyed `key`, near `reference`.
    fn placed(name: &str, key: i64, reference: [f64; 2]) -> CompiledSubscription {
        let mut subscription = fence(reference, 1_000);
        subscription.id = named(name);
        subscription.key = SubscriptionKey::try_from(key).expect("a valid key");
        subscription
    }

    /// The Building subscriptions `old-1` to `old-200` near `HERE`, put in
    /// force in `cache`, by identifier.
    fn old_index(cache: &SubscriptionCache) -> HashSet<Identifier> {
        (1..=200)
            .map(|key| {
                let subscription = placed(&format!("old-{key}"), key, HERE);
                let id = subscription.id.clone();
                cache.insert(&live_target(), subscription);
                id
            })
            .collect()
    }

    /// A store listing `new-1` to `new-200` near `at`, and their identifiers.
    fn new_listing(at: [f64; 2]) -> (AnsweringStore, HashSet<Identifier>) {
        let listed: Vec<ListedSubscription> = (1..=200)
            .map(|key| ListedSubscription {
                id: named(&format!("new-{key}")),
                geo_q: Some(near(at)),
            })
            .collect();
        let ids = listed.iter().map(|subscription| subscription.id.clone()).collect();
        (AnsweringStore::listing(listed), ids)
    }

    /// An index built from what a listing held: `subscriptions`.
    fn listed(subscriptions: impl IntoIterator<Item = CompiledSubscription>) -> CandidateIndex {
        CandidateIndex::built(
            TenantRef::UnnamedDefault,
            subscriptions.into_iter().map(|subscription| IndexedSubscription::new(Arc::new(subscription))),
        )
    }

    fn deleted(id: Identifier) -> SubscriptionChange {
        SubscriptionChange::Deleted { target: live_target(), id }
    }

    /// The matcher holds the shared guard while the reload waits for the
    /// exclusive one, which it queues for only once it has listed, built and
    /// caught up: the lock is task-fair, so `try_read` fails from that moment.
    /// The matcher still reads the whole index the reload replaces.
    #[test]
    fn a_matcher_holding_the_indexes_sees_the_whole_index_a_concurrent_reload_replaces() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let old = old_index(&cache);
        let (store, new) = new_listing(HERE);
        thread::scope(|scope| {
            let held = cache.indices.read();
            let reload = scope.spawn(|| block_on(cache.reload(&live_target(), &store)));
            while let Some(shared) = cache.indices.try_read() {
                drop(shared);
                thread::yield_now();
            }
            assert_eq!(held_matches(&cache, &held, BUILDING, HERE), old);
            assert_eq!(held_matches(&cache, &held, LISTED, HERE), HashSet::new());
            assert_eq!(held.get(&live_target()).map(CandidateIndex::len), Some(200));
            drop(held);
            reload.join().expect("the reload completes").expect("the store lists");
        });
        assert_eq!(notified_at(&cache, &live_target(), LISTED, HERE), new);
        assert_eq!(notified_at(&cache, &live_target(), BUILDING, HERE), HashSet::new());
    }

    /// Each pass of the matcher reads under one shared guard, as a matching
    /// pass does, while the reload runs beside it.
    #[test]
    fn a_matcher_running_beside_a_reload_sees_the_whole_old_or_the_whole_new_index() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let old = old_index(&cache);
        let (store, new) = new_listing(HERE);
        let reloading = AtomicBool::new(true);
        thread::scope(|scope| {
            let matcher = scope.spawn(|| {
                let mut seen = Vec::new();
                loop {
                    let still_reloading = reloading.load(Ordering::Acquire);
                    let held = cache.indices.read();
                    seen.push((held_matches(&cache, &held, BUILDING, HERE), held_matches(&cache, &held, LISTED, HERE)));
                    drop(held);
                    if !still_reloading {
                        return seen;
                    }
                }
            });
            block_on(cache.reload(&live_target(), &store)).expect("the store lists");
            reloading.store(false, Ordering::Release);
            let seen = matcher.join().expect("the matcher completes");
            for (buildings, listed) in seen {
                let whole_old = buildings == old && listed.is_empty();
                let whole_new = buildings.is_empty() && listed == new;
                assert!(whole_old || whole_new, "{} old and {} new in force", buildings.len(), listed.len());
            }
        });
    }

    /// The reload moves the fence from a Building subscription near `HERE` to
    /// a listed one near `AWAY`. Until it swaps, the matcher reads the version
    /// in force with its own place; after, the listed version with its place.
    #[test]
    fn a_matcher_holding_the_indexes_reads_each_version_with_its_place_across_a_reload() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        cache.insert(&live_target(), fence(HERE, 1_000));
        let original = cache.get(&live_target(), &fence_id()).expect("the fence is cached");
        let store = AnsweringStore::listing(vec![ListedSubscription {
            id: fence_id(),
            geo_q: Some(near(AWAY)),
        }]);
        thread::scope(|scope| {
            let held = cache.indices.read();
            let reload = scope.spawn(|| block_on(cache.reload(&live_target(), &store)));
            while let Some(shared) = cache.indices.try_read() {
                drop(shared);
                thread::yield_now();
            }
            assert_eq!(held_matches(&cache, &held, BUILDING, HERE), HashSet::from([fence_id()]));
            assert_eq!(held_matches(&cache, &held, LISTED, AWAY), HashSet::new());
            let in_force = held.get(&live_target()).and_then(|index| index.get(&fence_id()));
            assert!(in_force.is_some_and(|in_force| Arc::ptr_eq(in_force, &original)));
            drop(held);
            reload.join().expect("the reload completes").expect("the store lists");
        });
        assert_eq!(notified_at(&cache, &live_target(), LISTED, AWAY), HashSet::from([fence_id()]));
        assert_eq!(notified_at(&cache, &live_target(), BUILDING, HERE), HashSet::new());
        assert!(!cache.is_in_force(&live_target(), &original));
    }

    /// The listing was read before `added` was created and before `removed`
    /// was deleted. Both changes reach the cache while the reload builds and
    /// are replayed onto the built index before the swap.
    #[tokio::test]
    async fn an_insert_and_a_removal_applied_while_a_reload_builds_are_neither_lost_nor_resurrected() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        cache.insert(&live_target(), placed("removed", 31, HERE));
        let target = live_target();
        let mut pass = ReloadPass::begin(&cache, &target);
        let mut built = listed([placed("removed", 31, HERE), placed("kept", 32, HERE)]);
        let store = AnsweringStore::new(StoredAnswer::UnreadableForReads(0));
        cache
            .handle_change(&upserted(&live_target(), &named("added")), &store)
            .await
            .expect("the store answers");
        cache.handle_change(&deleted(named("removed")), &store).await.expect("a delete reads nothing");
        pass.catch_up(&mut built);
        pass.swap(built);
        assert_eq!(notified_at(&cache, &live_target(), BUILDING, HERE), HashSet::from([named("kept")]));
        assert!(cache.get(&live_target(), &named("added")).is_some());
        assert!(cache.get(&live_target(), &named("removed")).is_none());
        assert!(cache.reloads.get(&live_target()).is_some_and(|branch| branch.is_idle()));
    }

    /// The changes reach the cache after the reload caught up, so they are
    /// replayed under the guard the swap takes.
    #[tokio::test]
    async fn an_insert_and_a_removal_applied_after_a_reload_caught_up_are_replayed_by_its_swap() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        cache.insert(&live_target(), placed("removed", 31, HERE));
        let target = live_target();
        let mut pass = ReloadPass::begin(&cache, &target);
        let mut built = listed([placed("removed", 31, HERE), placed("kept", 32, HERE)]);
        pass.catch_up(&mut built);
        cache.insert(&live_target(), placed("added", 33, HERE));
        cache.remove(&live_target(), &named("removed"));
        pass.swap(built);
        assert_eq!(
            notified_at(&cache, &live_target(), BUILDING, HERE),
            HashSet::from([named("kept"), named("added")])
        );
    }

    /// The read was sent before the listing, so the listing holds what it
    /// found or something newer: the version the read found, answered after
    /// the swap, is not put back.
    #[tokio::test]
    async fn a_read_begun_before_a_reload_and_answered_after_its_swap_does_not_overwrite_the_listing() -> Result<(), SubscriptionError> {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        cache.insert(&live_target(), fence(AWAY, 1_000));
        let slow = cache.refreshes.begin(&live_target(), &fence_id());
        let ticket = slow.ticket();
        let store = AnsweringStore::listing(vec![ListedSubscription {
            id: fence_id(),
            geo_q: Some(near(HERE)),
        }]);
        cache.reload(&live_target(), &store).await?;
        slow.answered(|| cache.put_in_force(&live_target(), ticket, fence(AWAY, 1_000)));
        assert_eq!(notified_at(&cache, &live_target(), LISTED, HERE), HashSet::from([fence_id()]));
        assert_eq!(notified_at(&cache, &live_target(), BUILDING, AWAY), HashSet::new());
        Ok(())
    }

    /// The same read answers while the reload builds: it reaches the index in
    /// force, and is not replayed onto the newer listing.
    #[test]
    fn a_read_begun_before_a_reload_and_answered_while_it_builds_is_not_replayed() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        cache.insert(&live_target(), fence(AWAY, 1_000));
        let slow = cache.refreshes.begin(&live_target(), &fence_id());
        let ticket = slow.ticket();
        let target = live_target();
        let mut pass = ReloadPass::begin(&cache, &target);
        slow.answered(|| cache.put_in_force(&live_target(), ticket, fence(AWAY, 1_000)));
        let mut built = listed([fence(HERE, 1_000)]);
        pass.catch_up(&mut built);
        pass.swap(built);
        assert_eq!(notified_at(&cache, &live_target(), BUILDING, HERE), HashSet::from([fence_id()]));
        assert_eq!(notified_at(&cache, &live_target(), BUILDING, AWAY), HashSet::new());
    }

    /// Two reloads overlap and the one that listed later swaps first: the
    /// earlier listing is older than the index in force and is dropped.
    #[test]
    fn a_reload_finishing_after_a_newer_one_swapped_in_is_dropped() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let target = live_target();
        let older = ReloadPass::begin(&cache, &target);
        let newer = ReloadPass::begin(&cache, &target);
        newer.swap(listed([fence(HERE, 1_000)]));
        older.swap(listed([fence(AWAY, 1_000)]));
        assert_eq!(notified_at(&cache, &live_target(), BUILDING, HERE), HashSet::from([fence_id()]));
        assert_eq!(notified_at(&cache, &live_target(), BUILDING, AWAY), HashSet::new());
        assert!(cache.reloads.get(&live_target()).is_some_and(|branch| branch.is_idle()));
    }

    #[tokio::test]
    async fn a_reload_whose_listing_fails_leaves_the_index_as_it_was() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        cache.insert(&live_target(), fence(HERE, 1_000));
        let reloaded = cache.reload(&live_target(), &AnsweringStore::new(StoredAnswer::Absent)).await;
        assert!(matches!(reloaded, Err(SubscriptionError::StoreSaturated)), "{reloaded:?}");
        cache.insert(&live_target(), placed("after", 33, AWAY));
        assert_eq!(cache.len(&live_target()), 2);
        assert_eq!(notified_at(&cache, &live_target(), BUILDING, HERE), HashSet::from([fence_id()]));
        assert!(cache.reloads.get(&live_target()).is_some_and(|branch| branch.is_idle()));
    }

    /// The selections updates superseded go with the index a reload replaces.
    #[tokio::test]
    async fn a_reload_keeps_no_superseded_selection() -> Result<(), SubscriptionError> {
        let cache = reselected();
        assert_eq!(cache.superseded_len(&live_target()), 1);
        let store = AnsweringStore::listing(vec![ListedSubscription {
            id: watching("seq", 0).id,
            geo_q: None,
        }]);
        cache.reload(&live_target(), &store).await?;
        assert_eq!(cache.superseded_len(&live_target()), 0);
        Ok(())
    }

    /// The read began after the listing's mark, so its answer is newer than
    /// the listing whenever it arrives: after the swap it is applied to the
    /// index the swap put in force.
    #[test]
    fn a_read_begun_after_a_reload_mark_and_answered_after_its_swap_is_applied_to_the_new_index() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        cache.insert(&live_target(), fence(FAR, 1_000));
        let target = live_target();
        let pass = ReloadPass::begin(&cache, &target);
        let read = cache.refreshes.begin(&live_target(), &fence_id());
        let ticket = read.ticket();
        pass.swap(listed([fence(AWAY, 1_000)]));
        assert_eq!(notified_at(&cache, &live_target(), BUILDING, AWAY), HashSet::from([fence_id()]));
        read.answered(|| cache.put_in_force(&live_target(), ticket, fence(HERE, 1_000)));
        assert_eq!(notified_at(&cache, &live_target(), BUILDING, HERE), HashSet::from([fence_id()]));
        assert_eq!(notified_at(&cache, &live_target(), BUILDING, AWAY), HashSet::new());
        assert_eq!(cache.len(&live_target()), 1);
    }

    /// The older listing is read before `between` is put in force and `gone`
    /// removed, the newer one after: the older swap replays both, and the
    /// newer swap, which finds the older listing in force, replaces it with
    /// the listing that already holds them.
    #[test]
    fn overlapping_reloads_swapping_oldest_first_end_on_the_newer_listing_with_the_mutation_between_their_marks() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        cache.insert(&live_target(), placed("gone", 31, HERE));
        let target = live_target();
        let older = ReloadPass::begin(&cache, &target);
        cache.remove(&live_target(), &named("gone"));
        cache.insert(&live_target(), placed("between", 33, HERE));
        let newer = ReloadPass::begin(&cache, &target);
        older.swap(listed([placed("gone", 31, HERE), placed("kept", 32, HERE)]));
        assert_eq!(
            notified_at(&cache, &live_target(), BUILDING, HERE),
            HashSet::from([named("kept"), named("between")])
        );
        newer.swap(listed([placed("kept", 32, HERE), placed("between", 33, HERE), placed("fresh", 34, HERE)]));
        assert_eq!(
            notified_at(&cache, &live_target(), BUILDING, HERE),
            HashSet::from([named("kept"), named("between"), named("fresh")])
        );
        assert!(cache.reloads.get(&live_target()).is_some_and(|branch| branch.is_idle()));
    }

    /// Both updates are replayed in the order they were applied, whether the
    /// reload caught up before, between or after them.
    #[test]
    fn a_subscription_updated_twice_while_a_reload_builds_ends_on_its_newest_version() {
        for updates_before_catch_up in 0..=2 {
            let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
            let target = live_target();
            let mut pass = ReloadPass::begin(&cache, &target);
            let mut built = listed([fence(FAR, 1_000)]);
            for (applied, version) in [HERE, AWAY].into_iter().enumerate() {
                if applied == updates_before_catch_up {
                    pass.catch_up(&mut built);
                }
                cache.insert(&live_target(), fence(version, 1_000));
            }
            if updates_before_catch_up == 2 {
                pass.catch_up(&mut built);
            }
            pass.swap(built);
            assert_eq!(
                notified_at(&cache, &live_target(), BUILDING, AWAY),
                HashSet::from([fence_id()]),
                "{updates_before_catch_up} updates before the catch-up"
            );
            assert_eq!(notified_at(&cache, &live_target(), BUILDING, HERE), HashSet::new());
            assert_eq!(notified_at(&cache, &live_target(), BUILDING, FAR), HashSet::new());
            assert_eq!(cache.len(&live_target()), 1);
            assert!(cache.reloads.get(&live_target()).is_some_and(|branch| branch.is_idle()));
        }
    }

    /// The pass opens its journal, builds the index and catches up on a thread
    /// while this one holds the shared guard: were any of it to take the
    /// exclusive guard, the thread would never finish.
    #[test]
    fn a_reload_builds_and_catches_up_without_taking_the_exclusive_guard() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let old = old_index(&cache);
        let target = live_target();
        let deadline = Instant::now() + Duration::from_secs(30);
        let (pass, built) = thread::scope(|scope| {
            let held = cache.indices.read();
            let worker = scope.spawn(|| {
                let mut pass = ReloadPass::begin(&cache, &target);
                let mut built = listed((1..=200).map(|key| placed(&format!("new-{key}"), key, HERE)));
                pass.catch_up(&mut built);
                (pass, built)
            });
            while !worker.is_finished() {
                assert!(Instant::now() < deadline, "the build waits for the exclusive guard");
                thread::yield_now();
            }
            let built = worker.join().expect("the build completes");
            assert_eq!(held_matches(&cache, &held, BUILDING, HERE), old);
            built
        });
        pass.swap(built);
        assert_eq!(notified_at(&cache, &live_target(), BUILDING, HERE).len(), 200);
        assert!(!notified_at(&cache, &live_target(), BUILDING, HERE).iter().any(|id| old.contains(id)));
    }
}
