use crate::{
    creation_origin::CreationOrigin,
    csource::CsrSubscriptionVariant,
    endpoint_admission::SubscriptionEndpointValidator,
    endpoint_refusal::EndpointRefusal,
    entity::EntitySubscriptionVariant,
    error::SubscriptionError,
    filter_admission::SubscriptionFilterAdmission,
    forwarding_hook::{ForwardedCopy, SubscriptionForwardingHook, SubscriptionTeardown},
    lifecycle::{SubscriptionService, generate_id},
    notifying_since::{NotifyingRestart, NotifyingSince, SinceRestart},
    store::{SubscriptionFields, subscription_lookup::SubscriptionLookup, subscription_records::SubscriptionRecords},
    stored_subscription::StoredSubscription,
    subscription_admission::SubscriptionAdmission,
    subscription_context::SubscriptionContext,
    subscription_invariant::SubscriptionInvariant,
    subscription_validation_reason::SubscriptionValidationReason,
    variant::SubscriptionVariant,
};
use andromeda_context_commit::{store_instant::StoreInstant, subscription_key::SubscriptionKey};
use andromeda_context_space::{context_target::ContextTarget, snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
use andromeda_http_headers::via::Via;
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::{
    context_spec::ContextSpec,
    engine::processor::JsonLdEngine,
    error::JsonLdError,
    user_context_admission::{AdmittedContext, SubmittedContext, admit_user_context},
};
use andromeda_ngsi_ld_geometry::geometry_census::{GeometryCensusLimits, GeometryPositionLimit};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    key_value_pair::KeyValuePair,
    request_body::RequestBody,
    subscription::{Subscription, SubscriptionStatus, unreadable_member::UnreadableMember},
    subscription_request::SubscriptionRequest,
};
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use andromeda_ngsi_ld_query::{
    cursor::PageCursor,
    filter::{complexity::FilterComplexityLimits, filter_error::FilterError, language_targeting::LanguageTargeting},
    geo::{admission::GeoQueryAdmission, near_distance_band::NearDistanceBand},
    page_window::{PageStart, PageWindow},
    query_error::QueryError,
};
use andromeda_ngsi_ld_representation::compact_node::context_reading::ContextReading;
use andromeda_ngsi_ld_vocabulary::NGSI_LD_CORE_CONTEXT_URL;
use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use futures::future::BoxFuture;
use iri_rs::IriBuf;
use pretty_assertions::assert_eq;
use sonic_rs::{Value, json};
use std::{
    collections::HashMap,
    env,
    fs,
    future::ready,
    num::NonZeroUsize,
    process,
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use url::Url;

/// Limits no fixture reaches, with the distance band refused and the
/// specification's target languages.
fn filter_admission() -> SubscriptionFilterAdmission {
    SubscriptionFilterAdmission {
        geo_q: GeoQueryAdmission::new(
            GeometryCensusLimits {
                positions: GeometryPositionLimit::new(NonZeroUsize::MIN.saturating_add(999_999)),
                values: JsonValueLimit::new(NonZeroUsize::MIN.saturating_add(999_999)),
            },
            NearDistanceBand::Refused,
        ),
        q_complexity: FilterComplexityLimits::new(NonZeroUsize::MIN.saturating_add(999), NonZeroUsize::MIN.saturating_add(15)),
        language_targeting: LanguageTargeting::Specification,
    }
}

#[test]
fn generated_subscription_identifiers_are_ngsi_ld_urns() {
    let identifier = generate_id();
    assert!(matches!(
        identifier,
        Ok(identifier) if identifier.as_str().starts_with("urn:ngsi-ld:Subscription:")
    ));
}

/// One observable step of a lifecycle operation, taken by the store or by the
/// forwarding hook.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LifecycleStep {
    /// The hook read what the deletion must tear down.
    TeardownCaptured,
    /// The store deleted the subscription row.
    RowDeleted,
    /// The hook was told the row is gone, with the teardown it was handed.
    TornDown(SubscriptionTeardown),
    /// The store transitioned the due subscriptions to expired.
    RowsExpired,
    /// The hook was told this subscription expired.
    Withdrawn(Identifier),
    /// The store wrote a subscription.
    Written(WrittenSubscription),
}

/// What one create or update asked the store to write.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WrittenSubscription {
    /// The `jsonldContext` written.
    jsonld_context: Option<IriBuf>,
    /// The status written.
    status: SubscriptionStatus,
    /// The instants of the subscription's [`NotifyingSince`] the write
    /// restarted.
    restart: NotifyingRestart,
    /// The `Via` chain the writing request came with.
    incoming_via: Option<Via>,
}

/// The order the steps happened in, shared by the store and the hook.
type StepLog = Arc<Mutex<Vec<LifecycleStep>>>;

fn record(log: &StepLog, step: LifecycleStep) {
    log.lock().expect("the step log is never poisoned").push(step);
}

fn steps(log: &StepLog) -> Vec<LifecycleStep> {
    log.lock().expect("the step log is never poisoned").clone()
}

/// The first write the store was asked for, or `None` when it was asked for
/// none.
fn written(log: &StepLog) -> Option<WrittenSubscription> {
    steps(log).into_iter().find_map(|step| match step {
        LifecycleStep::Written(written) => Some(written),
        LifecycleStep::TeardownCaptured | LifecycleStep::RowDeleted | LifecycleStep::TornDown(_) | LifecycleStep::RowsExpired | LifecycleStep::Withdrawn(_) => {
            None
        }
    })
}

/// A store whose subscriptions are the ones it was built with. It reads and
/// lists them as the PostgreSQL store does, and logs each write it is asked
/// for, answering it as that store would without applying it.
struct HeldSubscriptions {
    /// The subscriptions held, in identifier order.
    held: Vec<Subscription>,
    /// The log each write is recorded in.
    log: StepLog,
}

impl HeldSubscriptions {
    fn new(mut held: Vec<Subscription>, log: &StepLog) -> HeldSubscriptions {
        held.sort_by(|left, right| left.id.as_str().cmp(right.id.as_str()));
        HeldSubscriptions { held, log: Arc::clone(log) }
    }

    fn holds(&self, id: &Identifier) -> bool {
        self.held.iter().any(|subscription| &subscription.id == id)
    }

    /// The held subscriptions `selects` keeps, each under its place in
    /// identifier order counted from 1, notified of every change since the
    /// epoch.
    fn stored(&self, selects: impl Fn(&Subscription) -> bool) -> Vec<StoredSubscription> {
        self.held
            .iter()
            .zip(1_i64..)
            .filter(|(subscription, _)| selects(subscription))
            .map(|(subscription, key)| StoredSubscription {
                key: SubscriptionKey::try_from(key).expect("a positive key"),
                subscription: subscription.clone(),
                notifying_since: since_creation(),
            })
            .collect()
    }
}

#[async_trait]
impl SubscriptionLookup for HeldSubscriptions {
    async fn get(&self, _target: &ContextTarget, id: &Identifier) -> Result<Option<StoredSubscription>, SubscriptionError> {
        Ok(self.stored(|subscription| &subscription.id == id).pop())
    }

    async fn list_active(&self, _target: &ContextTarget) -> Result<Vec<StoredSubscription>, SubscriptionError> {
        Ok(self.stored(|subscription| subscription.lifecycle.standing.status == SubscriptionStatus::Active))
    }
}

#[async_trait]
impl SubscriptionRecords for HeldSubscriptions {
    async fn list(&self, _target: &ContextTarget, window: &PageWindow) -> Result<(Vec<Subscription>, i64), SubscriptionError> {
        let total = i64::try_from(self.held.len()).expect("a countable store");
        Ok((window.cut(self.held.clone(), |subscription| subscription.id.as_str()), total))
    }

    async fn delete(&self, _target: &ContextTarget, id: &Identifier) -> Result<u64, SubscriptionError> {
        record(&self.log, LifecycleStep::RowDeleted);
        Ok(u64::from(self.holds(id)))
    }

    async fn exists(&self, _target: &ContextTarget, id: &Identifier) -> Result<bool, SubscriptionError> {
        Ok(self.holds(id))
    }

    async fn expire_due(&self, _target: &ContextTarget, cutoff: DateTime<Utc>) -> Result<Vec<Identifier>, SubscriptionError> {
        record(&self.log, LifecycleStep::RowsExpired);
        Ok(self
            .held
            .iter()
            .filter(|subscription| {
                let standing = &subscription.lifecycle.standing;
                standing.status != SubscriptionStatus::Expired && standing.expires_at.is_some_and(|expires_at| expires_at <= cutoff)
            })
            .map(|subscription| subscription.id.clone())
            .collect())
    }

    async fn create_subscription(
        &self,
        _target: &ContextTarget,
        id: &Identifier,
        fields: &SubscriptionFields<'_>,
        status: SubscriptionStatus,
        origin: CreationOrigin<'_>,
    ) -> Result<(), SubscriptionError> {
        if self.holds(id) {
            return Err(SubscriptionError::already_exists(id));
        }
        // A create starts both instants at its own transaction.
        let restart = NotifyingRestart {
            active: SinceRestart::Restarted,
            selected: SinceRestart::Restarted,
        };
        record(
            &self.log,
            LifecycleStep::Written(WrittenSubscription {
                jsonld_context: fields.jsonld_context.cloned(),
                status,
                restart,
                incoming_via: match origin {
                    CreationOrigin::Requested(via) => via.cloned(),
                    CreationOrigin::Mirroring(_) => None,
                },
            }),
        );
        Ok(())
    }

    async fn update_subscription(
        &self,
        _target: &ContextTarget,
        id: &Identifier,
        fields: &SubscriptionFields<'_>,
        status: SubscriptionStatus,
        restart: NotifyingRestart,
        incoming_via: Option<&Via>,
    ) -> Result<u64, SubscriptionError> {
        if !self.holds(id) {
            return Ok(0);
        }
        record(
            &self.log,
            LifecycleStep::Written(WrittenSubscription {
                jsonld_context: fields.jsonld_context.cloned(),
                status,
                restart,
                incoming_via: incoming_via.cloned(),
            }),
        );
        Ok(1)
    }
}

fn offline_engine() -> JsonLdEngine {
    JsonLdEngine::builder().allow_remote(false).build().expect("engine builds")
}

/// A lifecycle over `store` admitting every endpoint, with `engine` and
/// `variant`.
fn lifecycle<V: SubscriptionVariant>(store: HeldSubscriptions, engine: JsonLdEngine, variant: V) -> SubscriptionService<V> {
    let store = Arc::new(store);
    SubscriptionService::new(
        Arc::<HeldSubscriptions>::clone(&store),
        store,
        Arc::new(SubscriptionAdmission::new(
            engine,
            variant,
            Arc::new(AcceptingEndpointValidator),
            filter_admission(),
        )),
        None,
    )
}

/// An entity subscription lifecycle over `store`, processing JSON-LD with
/// `engine`.
fn entity_lifecycle(engine: JsonLdEngine, store: HeldSubscriptions) -> SubscriptionService<EntitySubscriptionVariant> {
    lifecycle(store, engine.clone(), EntitySubscriptionVariant::new(engine))
}

/// An active subscription to Vehicles under `id`.
fn vehicle_subscription(id: &str) -> Subscription {
    sonic_rs::from_value(&json!({
        "id": id,
        "type": "Subscription",
        "entities": [{ "type": "https://example.com/Vehicle" }],
        "notification": { "endpoint": { "uri": "http://receiver.example.com/notify" } },
        "status": "active",
        "createdAt": "2026-01-01T00:00:00Z",
        "modifiedAt": "2026-01-01T00:00:00Z"
    }))
    .expect("the fixture is a valid subscription")
}

/// A hook that hands out a fixed teardown and logs every teardown step.
struct RecordingHook {
    log: StepLog,
    teardown: SubscriptionTeardown,
}

impl SubscriptionForwardingHook for RecordingHook {
    fn written(self: Arc<Self>, _id: Identifier) -> BoxFuture<'static, ()> {
        Box::pin(ready(()))
    }

    fn teardown_of<'life0, 'life1, 'async_trait>(
        &'life0 self,
        _id: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<SubscriptionTeardown, SubscriptionError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        record(&self.log, LifecycleStep::TeardownCaptured);
        Box::pin(ready(Ok(self.teardown.clone())))
    }

    fn deleted(self: Arc<Self>, _id: Identifier, teardown: SubscriptionTeardown) -> BoxFuture<'static, ()> {
        record(&self.log, LifecycleStep::TornDown(teardown));
        Box::pin(ready(()))
    }

    fn expired(self: Arc<Self>, id: Identifier) -> BoxFuture<'static, ()> {
        record(&self.log, LifecycleStep::Withdrawn(id));
        Box::pin(ready(()))
    }
}

struct AcceptingEndpointValidator;

impl SubscriptionEndpointValidator for AcceptingEndpointValidator {
    fn validate(&self, _endpoint: &Url, _notifier_info: Option<&[KeyValuePair]>, _receiver_info: Option<&[KeyValuePair]>) -> Result<(), EndpointRefusal> {
        Ok(())
    }
}

fn uri(raw: &str) -> Identifier {
    raw.parse().expect("valid test URI")
}

fn captured_teardown() -> SubscriptionTeardown {
    SubscriptionTeardown {
        companion: Some(uri("urn:ngsi-ld:Subscription:companion")),
        forwarded: vec![ForwardedCopy {
            registration: uri("urn:ngsi-ld:ContextSourceRegistration:source"),
            remote_subscription: uri("urn:ngsi-ld:Subscription:remote"),
        }],
    }
}

/// A context source subscription lifecycle over a store holding `held`,
/// whose store and forwarding hook log their steps in `log`.
fn csource_lifecycle(log: &StepLog, held: Vec<Subscription>) -> SubscriptionService<CsrSubscriptionVariant> {
    let engine = offline_engine();
    let hook = RecordingHook {
        log: Arc::clone(log),
        teardown: captured_teardown(),
    };
    lifecycle(HeldSubscriptions::new(held, log), engine.clone(), CsrSubscriptionVariant::new(engine)).with_forwarding_hook(Arc::new(hook))
}

/// A subscription to Vehicles under `id`, expired once `expires_at` passes.
fn expiring_subscription(id: &str, expires_at: DateTime<Utc>) -> Subscription {
    let mut subscription = vehicle_subscription(id);
    subscription.lifecycle.standing.expires_at = Some(expires_at);
    subscription
}

/// Clause 5.8.5.4: the forwarding mappings cascade with the subscription row,
/// so what the deletion must tear down remotely is read before the row goes and
/// handed to the hook unchanged after it has.
#[tokio::test]
async fn a_deletion_captures_its_teardown_before_the_row_and_hands_it_over_after() {
    let log = StepLog::default();
    let deleted = csource_lifecycle(&log, vec![vehicle_subscription("urn:ngsi-ld:Subscription:local")])
        .delete(&ContextTarget::Live, &uri("urn:ngsi-ld:Subscription:local"))
        .await;
    assert!(deleted.is_ok(), "{deleted:?}");
    assert_eq!(
        steps(&log),
        vec![
            LifecycleStep::TeardownCaptured,
            LifecycleStep::RowDeleted,
            LifecycleStep::TornDown(captured_teardown()),
        ]
    );
}

/// Clause 5.8.5: deleting an unknown subscription is `ResourceNotFound`, and
/// nothing is torn down for a subscription that did not exist.
#[tokio::test]
async fn deleting_an_unknown_subscription_tears_nothing_down() {
    let log = StepLog::default();
    let deleted = csource_lifecycle(&log, Vec::new())
        .delete(&ContextTarget::Live, &uri("urn:ngsi-ld:Subscription:unknown"))
        .await;
    assert!(matches!(deleted, Err(SubscriptionError::NotFound { .. })), "{deleted:?}");
    assert_eq!(steps(&log), vec![LifecycleStep::TeardownCaptured, LifecycleStep::RowDeleted]);
}

/// Clause 5.8.1.4: an expired subscription sends no notification, so each one
/// the sweep transitions is withdrawn from the context sources after its row
/// is marked expired, as a deletion would be.
#[tokio::test]
async fn an_expiry_withdraws_every_expired_subscription_after_the_transition() {
    let log = StepLog::default();
    let cutoff = Utc::now();
    let held = vec![
        expiring_subscription("urn:ngsi-ld:Subscription:first", cutoff - Duration::hours(1)),
        expiring_subscription("urn:ngsi-ld:Subscription:second", cutoff - Duration::hours(1)),
    ];
    let expired = csource_lifecycle(&log, held).expire_due(&ContextTarget::Live, cutoff).await;
    assert_eq!(
        expired.ok(),
        Some(vec![uri("urn:ngsi-ld:Subscription:first"), uri("urn:ngsi-ld:Subscription:second")])
    );
    assert_eq!(
        steps(&log),
        vec![
            LifecycleStep::RowsExpired,
            LifecycleStep::Withdrawn(uri("urn:ngsi-ld:Subscription:first")),
            LifecycleStep::Withdrawn(uri("urn:ngsi-ld:Subscription:second")),
        ]
    );
}

fn snapshot_target() -> ContextTarget {
    ContextTarget::Snapshot(SnapshotTarget::published(
        SnapshotKey::try_from(3).expect("a positive key"),
        uri("urn:ngsi-ld:Snapshot:branch"),
    ))
}

/// A Snapshot branch takes no part in federation, so its expiry withdraws
/// nothing from the context sources.
#[tokio::test]
async fn an_expiry_in_a_snapshot_withdraws_nothing() {
    let log = StepLog::default();
    let cutoff = Utc::now();
    let expired = csource_lifecycle(&log, vec![expiring_subscription("urn:ngsi-ld:Subscription:first", cutoff - Duration::hours(1))])
        .expire_due(&snapshot_target(), cutoff)
        .await;
    assert!(expired.is_ok(), "{expired:?}");
    assert_eq!(steps(&log), vec![LifecycleStep::RowsExpired]);
}

/// The core context release a subscriber chose explicitly for its
/// notifications.
const CHOSEN_CONTEXT: &str = "https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.8.jsonld";

/// The instants of a subscription created at the epoch and never restarted.
fn since_creation() -> NotifyingSince {
    let created = StoreInstant::new(DateTime::<Utc>::UNIX_EPOCH);
    NotifyingSince {
        active: created,
        selected: created,
    }
}

/// Update `stored` with `fragment` under `context`, over a store holding it
/// alone that logs what it is asked to write in `log`.
async fn update_stored(stored: Subscription, fragment: Value, context: &AdmittedContext, log: &StepLog) -> Result<(), SubscriptionError> {
    let service = entity_lifecycle(offline_engine(), HeldSubscriptions::new(vec![stored], log));
    let request = SubscriptionRequest::from_request_text(fragment.to_string().as_bytes(), ContextReading::keyword_spellings()).expect("a readable fragment");
    service
        .update(&ContextTarget::Live, &uri("urn:ngsi-ld:Subscription:stored"), request, context, None)
        .await
}

/// What an update of `fragment` restarts of a stored subscription standing
/// at `status` with no `expiresAt`.
async fn restart_written_after_update(status: SubscriptionStatus, fragment: Value) -> NotifyingRestart {
    let mut stored = subscription_with_chosen_context();
    stored.lifecycle.standing.status = status;
    let log = StepLog::default();
    let updated = update_stored(stored, fragment, &AdmittedContext::core_only(), &log).await;
    assert!(updated.is_ok(), "{updated:?}");
    written(&log).expect("the update wrote the subscription back").restart
}

/// Table 5.2.12-1 `isActive`: a paused subscription set active again may be
/// notified only of changes committed from then on, so the update restarts
/// its active instant and leaves its selection alone.
#[tokio::test]
async fn reactivating_a_paused_subscription_restarts_its_active_instant() {
    let restart = restart_written_after_update(SubscriptionStatus::Paused, json!({"isActive": true})).await;
    assert_eq!(
        restart,
        NotifyingRestart {
            active: SinceRestart::Restarted,
            selected: SinceRestart::Kept,
        }
    );
}

#[tokio::test]
async fn pausing_or_retuning_delivery_restarts_nothing() {
    for fragment in [json!({"isActive": false}), json!({"throttling": 5})] {
        let restart = restart_written_after_update(SubscriptionStatus::Active, fragment).await;
        assert_eq!(
            restart,
            NotifyingRestart {
                active: SinceRestart::Kept,
                selected: SinceRestart::Kept,
            }
        );
    }
}

/// `entities` decides which changes trigger a notification (clause 5.8.1.4),
/// so a new selector restarts the selected instant of an active subscription.
#[tokio::test]
async fn a_new_entity_selector_restarts_the_selected_instant() {
    let restart = restart_written_after_update(SubscriptionStatus::Active, json!({"entities": [{"type": "https://example.com/Truck"}]})).await;
    assert_eq!(
        restart,
        NotifyingRestart {
            active: SinceRestart::Kept,
            selected: SinceRestart::Restarted,
        }
    );
}

/// An entity subscription whose subscriber chose [`CHOSEN_CONTEXT`] for its
/// notifications.
fn subscription_with_chosen_context() -> Subscription {
    sonic_rs::from_value(&json!({
        "id": "urn:ngsi-ld:Subscription:stored",
        "type": "Subscription",
        "entities": [{ "type": "https://example.com/Vehicle" }],
        "notification": { "endpoint": { "uri": "http://receiver.example.com/notify" } },
        "jsonldContext": CHOSEN_CONTEXT,
        "status": "active",
        "createdAt": "2026-01-01T00:00:00Z",
        "modifiedAt": "2026-01-01T00:00:00Z"
    }))
    .expect("the fixture is a valid subscription")
}

/// Update the stored subscription with `fragment` under `context`, answering
/// the `jsonldContext` the update wrote back.
async fn written_context_after_update(fragment: Value, context: &ContextSpec) -> Option<IriBuf> {
    written_after_update(fragment, context).await.expect("the update wrote the subscription back")
}

/// Update the stored subscription with `fragment` under `context`, answering
/// the `jsonldContext` of the write the store was asked for, or nothing when
/// the update asked for no write.
async fn written_after_update(fragment: Value, context: &ContextSpec) -> Option<Option<IriBuf>> {
    let context = admit_user_context(&offline_engine(), SubmittedContext::from(context.clone()))
        .await
        .expect("the context is admitted");
    let log = StepLog::default();
    let updated = update_stored(subscription_with_chosen_context(), fragment, &context, &log).await;
    assert!(updated.is_ok(), "{updated:?}");
    written(&log).map(|written| written.jsonld_context)
}

/// Clause 5.5.8 acts only for each member of the Fragment, so the empty
/// Fragment modifies nothing and the store is asked to write nothing.
#[tokio::test]
async fn the_empty_fragment_writes_nothing() {
    assert_eq!(written_after_update(json!({}), &ContextSpec::none()).await, None);
}

/// Update `stored` with `fragment`, answering the outcome and whether the store was asked to write.
async fn update_outcome(stored: Subscription, fragment: Value) -> (Result<(), SubscriptionError>, bool) {
    let log = StepLog::default();
    let outcome = update_stored(stored, fragment, &AdmittedContext::core_only(), &log).await;
    (outcome, written(&log).is_some())
}

/// An entity subscription whose stored `q` the store could not read, so it holds no `q` and selects nothing.
fn subscription_with_unreadable_q() -> Subscription {
    let mut stored = subscription_with_chosen_context();
    stored.unreadable = vec![UnreadableMember::Q];
    stored
}

/// Writing the subscription back with the `q` it holds as absent would store no filter, and a subscription that selected nothing would then select every entity of its types, so an update that leaves an unreadable member alone is refused.
#[tokio::test]
async fn an_update_that_leaves_an_unreadable_member_alone_is_refused_and_writes_nothing() {
    let (outcome, asked) = update_outcome(subscription_with_unreadable_q(), json!({"description": "renamed"})).await;

    assert!(
        matches!(
            outcome,
            Err(SubscriptionError::Internal(SubscriptionInvariant::UnreadableMemberKept(UnreadableMember::Q)))
        ),
        "{outcome:?}"
    );
    assert!(!asked, "the store was not asked to write");
}

/// Clause 5.5.8: a fragment that sets a member replaces it, so the update that sets the unreadable `q` writes the subscription back.
#[tokio::test]
async fn an_update_that_sets_the_unreadable_member_is_accepted() {
    let (outcome, asked) = update_outcome(subscription_with_unreadable_q(), json!({"q": "speed>1"})).await;

    assert!(outcome.is_ok(), "{outcome:?}");
    assert!(asked, "the store was asked to write");
}

/// Clause 5.5.8: the NGSI-LD Null deletes the member, which replaces the unreadable one as well.
#[tokio::test]
async fn an_update_that_deletes_the_unreadable_member_is_accepted() {
    let (outcome, asked) = update_outcome(subscription_with_unreadable_q(), json!({"q": "urn:ngsi-ld:null"})).await;

    assert!(outcome.is_ok(), "{outcome:?}");
    assert!(asked, "the store was asked to write");
}

/// The status an update of `fragment` writes to a subscription whose row still
/// reads `status` although its `expiresAt` has passed, as it does between the
/// due instant and the sweep that persists the expiry.
async fn status_written_after_update(status: SubscriptionStatus, fragment: Value) -> SubscriptionStatus {
    let mut stored = subscription_with_chosen_context();
    stored.lifecycle.standing.status = status;
    stored.lifecycle.standing.expires_at = Some(Utc::now() - Duration::hours(1));
    let log = StepLog::default();
    let updated = update_stored(stored, fragment, &AdmittedContext::core_only(), &log).await;
    assert!(updated.is_ok(), "{updated:?}");
    written(&log).expect("the update wrote the status").status
}

/// Clause 5.8.2.4: removing `expiresAt` leaves an expired subscription
/// expired, also while its row still reads `active` or `paused` because the
/// sweep has not yet persisted the expiry.
#[tokio::test]
async fn removing_expires_at_keeps_a_subscription_past_its_expiry_expired() {
    for stored in [SubscriptionStatus::Active, SubscriptionStatus::Paused, SubscriptionStatus::Expired] {
        let status = status_written_after_update(stored, json!({ "expiresAt": "urn:ngsi-ld:null" })).await;
        assert_eq!(status, SubscriptionStatus::Expired, "a row reading {stored:?}");
    }
}

/// Clause 5.8.2.4: a future `expiresAt` reactivates a subscription past its
/// expiry whichever status its row reads.
#[tokio::test]
async fn a_future_expires_at_reactivates_a_subscription_past_its_expiry() {
    for stored in [SubscriptionStatus::Active, SubscriptionStatus::Paused, SubscriptionStatus::Expired] {
        let status = status_written_after_update(stored, json!({ "expiresAt": "2099-01-01T00:00:00Z" })).await;
        assert_eq!(status, SubscriptionStatus::Active, "a row reading {stored:?}");
    }
}

/// Clause 5.8.2.4 checks a fragment against the data types and restrictions
/// of Table 5.2.12-1, not its cardinalities, so a fragment without `type` is
/// applied.
#[tokio::test]
async fn an_update_fragment_without_its_type_is_applied() {
    assert!(
        written_after_update(json!({ "subscriptionName": "renamed" }), &ContextSpec::none())
            .await
            .is_some()
    );
}

/// A fragment holding only its `type` names no member to apply either.
#[tokio::test]
async fn a_fragment_holding_only_its_type_writes_nothing() {
    assert_eq!(written_after_update(json!({ "type": "Subscription" }), &ContextSpec::none()).await, None);
}

/// Clauses 5.8.2.4 and 5.5.8: an update whose fragment names no
/// `jsonldContext` leaves the member the subscriber chose, even though the
/// request itself names a context. Initialising it from the applicable
/// `@context` is a clause 5.8.1.4 creation step, and this inline context
/// would have needed a hosted wrapper there.
#[tokio::test]
async fn an_update_naming_a_request_context_keeps_the_stored_jsonld_context() {
    let context = ContextSpec::from_body(JsonLiteral::admit(&json!({ "speed": "https://example.com/speed" }).to_string()).expect("an admissible literal"));

    let written = written_context_after_update(json!({ "q": "speed>1" }), &context).await;

    assert_eq!(written.as_ref().map(IriBuf::as_str), Some(CHOSEN_CONTEXT));
}

/// A fragment that names a `jsonldContext` replaces the stored one (clause
/// 5.5.8).
#[tokio::test]
async fn an_update_naming_a_jsonld_context_replaces_the_stored_one() {
    // An embedded release, so the offline engine can validate it.
    let replacement = NGSI_LD_CORE_CONTEXT_URL.as_str();

    let written = written_context_after_update(json!({ "jsonldContext": replacement }), &ContextSpec::none()).await;

    assert_eq!(written.as_ref().map(IriBuf::as_str), Some(replacement));
}

/// A hosted context declaring a JSON-LD Scoped Context on `speed`.
const SCOPED_CONTEXT: &str = "https://example.com/scoped.jsonld";

/// Makes every temporary context file name unique, so engines built by tests
/// running in parallel never write or remove each other's files.
static CONTEXT_FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// A service over the stored subscription whose engine resolves
/// [`SCOPED_CONTEXT`] and nothing else, with the log of what its store was
/// asked to write.
fn service_serving_a_scoped_context() -> (SubscriptionService<EntitySubscriptionVariant>, StepLog) {
    let sequence = CONTEXT_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("andromeda-subscription-scoped-context-{}-{sequence}.jsonld", process::id()));
    fs::write(
        &path,
        r#"{"@context": {"speed": {"@id": "https://example.com/speed", "@context": {"unitCode": "https://example.com/rewritten"}}}}"#,
    )
    .expect("the temporary directory is writable");
    let engine = JsonLdEngine::builder()
        .allow_remote(false)
        .preload_contexts(HashMap::from([(Url::parse(SCOPED_CONTEXT).expect("a valid URL"), path.clone())]))
        .build()
        .expect("engine builds");
    fs::remove_file(&path).expect("the temporary context is removable");
    let log = StepLog::default();
    let service = entity_lifecycle(engine, HeldSubscriptions::new(vec![subscription_with_chosen_context()], &log));
    (service, log)
}

fn assert_scoped_refusal(error: &SubscriptionError) {
    assert!(
        matches!(error, SubscriptionError::JsonLd(JsonLdError::ScopedUserContext { term }) if term.as_str() == "speed"),
        "{error:?}"
    );
}

/// Clause 5.5.7: the context a `jsonldContext` names is a user `@context`,
/// which shall not contain JSON-LD Scoped Contexts.
#[tokio::test]
async fn a_subscription_created_with_a_scoped_jsonld_context_is_refused() {
    let (service, _) = service_serving_a_scoped_context();
    let request = SubscriptionRequest::from_request_text(
        json!({
            "type": "Subscription",
            "entities": [{ "type": "https://example.com/Vehicle" }],
            "notification": { "endpoint": { "uri": "http://receiver.example.com/notify" } },
            "jsonldContext": SCOPED_CONTEXT
        })
        .to_string()
        .as_bytes(),
        ContextReading::keyword_spellings(),
    )
    .expect("a readable subscription");
    let error = service
        .admission()
        .admit(request, SubscriptionContext::CoreOnly.spec())
        .await
        .expect_err("clause 5.5.7 refuses it");
    assert_scoped_refusal(&error);
}

/// Table 5.2.12-1 gives `type` cardinality 1: clause 5.8.1.4 refuses a create
/// body without it, and clause 5.11.2.4 applies the same check to a Context
/// Source Registration Subscription. Neither store is asked to write.
#[tokio::test]
async fn a_subscription_created_without_its_type_is_refused_on_both_kinds() {
    let body = || {
        SubscriptionRequest::from_request_text(
            json!({
                "entities": [{ "type": "https://example.com/Vehicle" }],
                "notification": { "endpoint": { "uri": "http://receiver.example.com/notify" } }
            })
            .to_string()
            .as_bytes(),
            ContextReading::keyword_spellings(),
        )
        .expect("a readable subscription")
    };
    let (entity_service, log) = service_serving_a_scoped_context();
    let entity = entity_service.admission().admit(body(), SubscriptionContext::CoreOnly.spec()).await.err();
    assert!(
        matches!(entity, Some(SubscriptionError::Validation(SubscriptionValidationReason::TypeRequired))),
        "{entity:?}"
    );
    assert_eq!(written(&log), None);
    let csource = csource_lifecycle(&StepLog::default(), Vec::new())
        .admission()
        .admit(body(), SubscriptionContext::CoreOnly.spec())
        .await
        .err();
    assert!(
        matches!(csource, Some(SubscriptionError::Validation(SubscriptionValidationReason::TypeRequired))),
        "{csource:?}"
    );
}

/// Clause 5.8.1.4 lists the `BadRequestData` of the clause 5.2.12 restrictions
/// before `AlreadyExists`, so a `q` too complex to resolve is refused as such
/// whether or not the identifier is taken.
#[tokio::test]
async fn a_too_complex_q_is_refused_before_the_identifier_is_looked_up() {
    let (service, log) = service_serving_a_scoped_context();
    let values = (0..1001).map(|value| value.to_string()).collect::<Vec<_>>().join(",");
    let request = SubscriptionRequest::from_request_text(
        json!({
            "id": "urn:ngsi-ld:Subscription:stored",
            "type": "Subscription",
            "entities": [{ "type": "https://example.com/Vehicle" }],
            "notification": { "endpoint": { "uri": "http://receiver.example.com/notify" } },
            "q": format!("speed=={values}")
        })
        .to_string()
        .as_bytes(),
        ContextReading::keyword_spellings(),
    )
    .expect("a readable subscription");
    let error = service
        .admission()
        .admit(request, SubscriptionContext::CoreOnly.spec())
        .await
        .expect_err("clause 5.5.6 refuses it");
    assert!(
        matches!(error, SubscriptionError::Query(QueryError::Filter(FilterError::TooManyComparisons { .. }))),
        "{error:?}"
    );
    assert_eq!(written(&log), None);
}

/// The create validation holds no store: built alone, as the one a request
/// naming a tenant not provisioned yet is judged by, it refuses a `q` too
/// complex to resolve (clause 5.5.6) and an endpoint no binding serves.
#[tokio::test]
async fn the_create_admission_refuses_an_invalid_body_with_no_store_behind_it() {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("engine builds");
    let admission = SubscriptionAdmission::new(
        engine.clone(),
        EntitySubscriptionVariant::new(engine),
        Arc::new(AcceptingEndpointValidator),
        filter_admission(),
    );
    let values = (0..1001).map(|value| value.to_string()).collect::<Vec<_>>().join(",");
    let request = SubscriptionRequest::from_request_text(
        json!({
            "type": "Subscription",
            "entities": [{ "type": "https://example.com/Vehicle" }],
            "notification": { "endpoint": { "uri": "http://receiver.example.com/notify" } },
            "q": format!("speed=={values}")
        })
        .to_string()
        .as_bytes(),
        ContextReading::keyword_spellings(),
    )
    .expect("a readable subscription");
    let error = admission
        .admit(request, SubscriptionContext::CoreOnly.spec())
        .await
        .expect_err("clause 5.5.6 refuses it");
    assert!(
        matches!(error, SubscriptionError::Query(QueryError::Filter(FilterError::TooManyComparisons { .. }))),
        "{error:?}"
    );
}

#[tokio::test]
async fn a_create_with_a_taken_identifier_is_refused_as_already_existing() {
    let (service, _) = service_serving_a_scoped_context();
    let request = SubscriptionRequest::from_request_text(
        json!({
            "id": "urn:ngsi-ld:Subscription:stored",
            "type": "Subscription",
            "entities": [{ "type": "https://example.com/Vehicle" }],
            "notification": { "endpoint": { "uri": "http://receiver.example.com/notify" } }
        })
        .to_string()
        .as_bytes(),
        ContextReading::keyword_spellings(),
    )
    .expect("a readable subscription");
    let admitted = service
        .admission()
        .admit(request, SubscriptionContext::CoreOnly.spec())
        .await
        .expect("the body is valid");
    let error = service
        .create(&ContextTarget::Live, admitted, SubscriptionContext::CoreOnly, None)
        .await
        .expect_err("the identifier is taken");
    assert!(matches!(error, SubscriptionError::AlreadyExists { .. }), "{error:?}");
}

/// Table 6.3.18-2: a broker that placed its copy here names itself in the `Via`
/// of each request it writes the copy with, and only the request says so.
#[tokio::test]
async fn an_update_stores_the_via_chain_its_request_came_with() {
    let log = StepLog::default();
    let service = entity_lifecycle(
        offline_engine(),
        HeldSubscriptions::new(vec![vehicle_subscription("urn:ngsi-ld:Subscription:stored")], &log),
    );
    let request = SubscriptionRequest::from_request_text(br#"{"description": "updated"}"#, ContextReading::keyword_spellings()).expect("a readable fragment");
    let through = Via::from_elements(&["1.1 broker-a"]).expect("a readable hop");

    service
        .update(
            &ContextTarget::Live,
            &uri("urn:ngsi-ld:Subscription:stored"),
            request,
            &AdmittedContext::core_only(),
            through.as_ref(),
        )
        .await
        .expect("the update is stored");

    assert_eq!(written(&log).map(|written| written.incoming_via), Some(through));
}

#[tokio::test]
async fn an_update_naming_a_scoped_jsonld_context_is_refused_and_writes_nothing() {
    let (service, log) = service_serving_a_scoped_context();
    let request = SubscriptionRequest::from_request_text(
        json!({ "jsonldContext": SCOPED_CONTEXT }).to_string().as_bytes(),
        ContextReading::keyword_spellings(),
    )
    .expect("a readable fragment");
    let error = service
        .update(
            &ContextTarget::Live,
            &uri("urn:ngsi-ld:Subscription:stored"),
            request,
            &AdmittedContext::core_only(),
            None,
        )
        .await
        .expect_err("clause 5.5.7 refuses it");
    assert_scoped_refusal(&error);
    assert_eq!(written(&log), None);
}

/// Five entity subscriptions, `urn:ngsi-ld:Subscription:1` to `:5`.
fn five_subscriptions() -> Vec<Subscription> {
    (1..=5)
        .map(|index| vehicle_subscription(&format!("urn:ngsi-ld:Subscription:{index}")))
        .collect()
}

/// The identifiers, total and boundary one listing page answers with.
async fn listed(window: &PageWindow) -> (Vec<String>, i64, Option<(Identifier, Identifier)>) {
    let service = entity_lifecycle(offline_engine(), HeldSubscriptions::new(five_subscriptions(), &StepLog::default()));
    let listing = service
        .list_for_response(&ContextTarget::Live, window, &ContextSpec::none())
        .await
        .expect("the store lists");
    let ids = listing
        .subscriptions
        .iter()
        .map(|presented| presented.subscription.id.as_str().to_owned())
        .collect();
    (ids, listing.total, listing.boundary)
}

fn subscription_ids(indices: &[u8]) -> Vec<String> {
    indices.iter().map(|index| format!("urn:ngsi-ld:Subscription:{index}")).collect()
}

/// Clause 5.5.9.2: an offset listing is one page of the identifier-ordered
/// collection, with the whole collection's total and its boundary.
#[tokio::test]
async fn an_offset_listing_answers_its_page_total_and_boundary() {
    let (ids, total, boundary) = listed(&PageWindow::offset(2, 0)).await;
    assert_eq!(ids, subscription_ids(&[1, 2]));
    assert_eq!(total, 5);
    assert_eq!(boundary, Some((uri("urn:ngsi-ld:Subscription:1"), uri("urn:ngsi-ld:Subscription:2"))));
}

/// Clause 5.5.9.1: the first page of a cursor walk starts the collection.
#[tokio::test]
async fn a_fresh_cursor_listing_starts_the_collection() {
    let (ids, _, _) = listed(&PageWindow {
        limit: 2,
        start: PageStart::Cursor(None),
    })
    .await;
    assert_eq!(ids, subscription_ids(&[1, 2]));
}

/// A backward cursor answers the page before its boundary, ascending, and
/// the boundary it reports is that page's own.
#[tokio::test]
async fn a_backward_cursor_listing_answers_the_page_before_its_boundary() {
    let (ids, total, boundary) = listed(&PageWindow {
        limit: 2,
        start: PageStart::Cursor(Some(PageCursor::Before(uri("urn:ngsi-ld:Subscription:4")))),
    })
    .await;
    assert_eq!(ids, subscription_ids(&[2, 3]));
    assert_eq!(total, 5);
    assert_eq!(boundary, Some((uri("urn:ngsi-ld:Subscription:2"), uri("urn:ngsi-ld:Subscription:3"))));
}
