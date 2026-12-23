//! The subscription store a re-assembly test runs against: it holds the one
//! local subscription and the companions mirroring it, records what the
//! re-assembly writes back, and can hold a deletion until a test releases it.

use crate::reassembly_harness::held_moment::HeldMoment;
use andromeda_context_commit::{store_instant::StoreInstant, subscription_key::SubscriptionKey};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::{context_source_pseudonym::ContextSourcePseudonym, identifier::Identifier, time::rendering::instant_text};
use andromeda_ngsi_ld_model::subscription::{Subscription, SubscriptionStatus};
use andromeda_ngsi_ld_query::page_window::PageWindow;
use andromeda_subscription::{
    error::SubscriptionError,
    notification_slot::{NotificationSlot, NotificationSlotGate, OutcomeRecord},
    notifying_since::{NotifyingRestart, NotifyingSince},
    outcome_tally::OutcomeTally,
    store::{
        SubscriptionFields,
        notification_accounting::NotificationAccounting,
        subscription_lookup::SubscriptionLookup,
        subscription_records::SubscriptionRecords,
    },
    stored_subscription::StoredSubscription,
};
use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use sonic_rs::{JsonValueTrait, Value, json};
use std::sync::{
    Mutex,
    atomic::{AtomicU32, AtomicUsize, Ordering},
};
use tokio::task::yield_now;

/// The surrogate key every stored subscription reads back under.
const KEY: i64 = 1;

/// The instant every document the store writes was created and modified at.
const WRITTEN_AT: &str = "2020-01-01T00:00:00Z";

/// A store holding one local subscription and its companions, whose
/// notification slot is always free, whose claims and successful deliveries
/// are counted, and which records every subscription deleted from it and how
/// many companion updates were in flight at once.
pub(crate) struct RecordingSubscriptions {
    /// Every subscription stored, in the form the store keeps it.
    documents: Mutex<Vec<Value>>,
    /// How many notification slots were claimed.
    claims: AtomicUsize,
    /// How many deliveries were recorded as successful.
    successes: AtomicU32,
    /// The subscriptions deleted, in the order they were.
    deleted: Mutex<Vec<Identifier>>,
    /// The deletion a test holds between its start and its effect.
    hold: HeldMoment,
    /// How many updates are running.
    updates_in_flight: AtomicUsize,
    /// The most updates that ran at once.
    most_updates_at_once: AtomicUsize,
    /// The notification endpoint each update wrote, under the identifier of
    /// the subscription it updated, in the order the updates came.
    endpoints_written: Mutex<Vec<(Identifier, String)>>,
    /// What happens right after the next read of a subscription.
    after_read: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl RecordingSubscriptions {
    /// A store holding the subscriptions `documents` describe.
    pub(crate) fn holding(documents: Vec<Value>) -> RecordingSubscriptions {
        RecordingSubscriptions {
            documents: Mutex::new(documents),
            claims: AtomicUsize::new(0),
            successes: AtomicU32::new(0),
            deleted: Mutex::new(Vec::new()),
            hold: HeldMoment::default(),
            updates_in_flight: AtomicUsize::new(0),
            most_updates_at_once: AtomicUsize::new(0),
            endpoints_written: Mutex::new(Vec::new()),
            after_read: Mutex::new(None),
        }
    }

    /// Store `document` in place of the subscription carrying its identifier.
    pub(crate) fn replace(&self, document: Value) {
        let mut documents = self.documents.lock().expect("the documents are never poisoned");
        documents.retain(|stored| stored["id"] != document["id"]);
        documents.push(document);
    }

    /// Run `change` once the next read of a subscription has returned what it
    /// read.
    pub(crate) fn after_the_next_read(&self, change: impl FnOnce() + Send + 'static) {
        *self.after_read.lock().expect("the change is never poisoned") = Some(Box::new(change));
    }

    /// Remove the subscription stored under `id`, as the transaction of its
    /// deletion does.
    pub(crate) fn remove(&self, id: &Identifier) {
        self.documents
            .lock()
            .expect("the documents are never poisoned")
            .retain(|stored| stored["id"] != id.as_str());
    }

    /// Write the subscription stored under `id` at a later instant than before,
    /// as the transaction of an update does.
    pub(crate) fn touch(&self, id: &Identifier) {
        let mut documents = self.documents.lock().expect("the documents are never poisoned");
        for stored in documents.iter_mut().filter(|stored| stored["id"] == id.as_str()) {
            let written: DateTime<Utc> = stored["modifiedAt"]
                .as_str()
                .and_then(|raw| raw.parse().ok())
                .expect("a stored subscription names when it was written");
            stored["modifiedAt"] = json!(instant_text(written + TimeDelta::minutes(1)));
        }
    }

    /// The document stored under `id`.
    fn document(&self, id: &Identifier) -> Option<Value> {
        self.documents
            .lock()
            .expect("the documents are never poisoned")
            .iter()
            .find(|document| document["id"] == id.as_str())
            .cloned()
    }

    /// Every subscription stored, as the store reads it back.
    fn subscriptions(&self) -> Result<Vec<Subscription>, SubscriptionError> {
        self.documents
            .lock()
            .expect("the documents are never poisoned")
            .iter()
            .map(|document| sonic_rs::from_value(document).map_err(SubscriptionError::from))
            .collect()
    }

    /// Whether a subscription is stored under `id`.
    pub(crate) fn holds(&self, id: &Identifier) -> bool {
        self.document(id).is_some()
    }

    /// Hold every deletion from now on until [`Self::release_deletions`].
    pub(crate) fn hold_deletions(&self) {
        self.hold.hold();
    }

    /// Wait until a held deletion has started.
    pub(crate) async fn deletion_reached(&self) {
        self.hold.reached().await;
    }

    /// Let the held deletion finish, and the deletions after it run at once.
    pub(crate) fn release_deletions(&self) {
        self.hold.release();
    }

    /// The most updates that ran at once.
    pub(crate) fn most_updates_at_once(&self) -> usize {
        self.most_updates_at_once.load(Ordering::SeqCst)
    }

    /// The notification endpoint URIs the updates of `id` wrote, in the order
    /// they came.
    pub(crate) fn endpoints_written(&self, id: &Identifier) -> Vec<String> {
        self.endpoints_written
            .lock()
            .expect("the written endpoints are never poisoned")
            .iter()
            .filter(|(updated, _)| updated == id)
            .map(|(_, endpoint)| endpoint.clone())
            .collect()
    }

    /// The subscriptions deleted, in the order they were.
    pub(crate) fn deleted(&self) -> Vec<Identifier> {
        self.deleted.lock().expect("the deletion record is never poisoned").clone()
    }

    /// How many notification slots were claimed.
    pub(crate) fn claims(&self) -> usize {
        self.claims.load(Ordering::SeqCst)
    }

    /// How many deliveries were recorded as successful.
    pub(crate) fn successes(&self) -> u32 {
        self.successes.load(Ordering::SeqCst)
    }
}

/// `subscription` as the store reads it back, under [`KEY`] and notified of
/// every change since its creation.
fn stored(subscription: Subscription) -> Result<StoredSubscription, SubscriptionError> {
    let key = SubscriptionKey::try_from(KEY).map_err(|_unrepresentable| SubscriptionError::StoreUnavailable)?;
    let since = StoreInstant::new(subscription.lifecycle.created_at);
    Ok(StoredSubscription {
        key,
        subscription,
        notifying_since: NotifyingSince {
            active: since,
            selected: since,
        },
    })
}

#[async_trait]
impl SubscriptionLookup for RecordingSubscriptions {
    async fn get(&self, _target: &ContextTarget, id: &Identifier) -> Result<Option<StoredSubscription>, SubscriptionError> {
        let document = self.document(id);
        let change = self.after_read.lock().expect("the change is never poisoned").take();
        if let Some(change) = change {
            change();
        }
        document
            .map(|document| sonic_rs::from_value(&document).map_err(SubscriptionError::from).and_then(stored))
            .transpose()
    }

    async fn list_active(&self, _target: &ContextTarget) -> Result<Vec<StoredSubscription>, SubscriptionError> {
        self.subscriptions()?
            .into_iter()
            .filter(|subscription| subscription.lifecycle.standing.status == SubscriptionStatus::Active)
            .map(stored)
            .collect()
    }
}

#[async_trait]
impl SubscriptionRecords for RecordingSubscriptions {
    async fn list(&self, _target: &ContextTarget, window: &PageWindow) -> Result<(Vec<Subscription>, i64), SubscriptionError> {
        let mut subscriptions = self.subscriptions()?;
        subscriptions.sort_by(|left, right| left.id.as_str().cmp(right.id.as_str()));
        let total = i64::try_from(subscriptions.len()).expect("a countable store");
        Ok((window.cut(subscriptions, |subscription| subscription.id.as_str()), total))
    }

    async fn delete(&self, _target: &ContextTarget, id: &Identifier) -> Result<u64, SubscriptionError> {
        self.hold.pass().await;
        self.deleted.lock().expect("the deletion record is never poisoned").push(id.clone());
        let mut documents = self.documents.lock().expect("the documents are never poisoned");
        let before = documents.len();
        documents.retain(|document| document["id"] != id.as_str());
        Ok(u64::from(documents.len() < before))
    }

    async fn exists(&self, _target: &ContextTarget, id: &Identifier) -> Result<bool, SubscriptionError> {
        Ok(self.holds(id))
    }

    async fn expire_due(&self, _target: &ContextTarget, cutoff: DateTime<Utc>) -> Result<Vec<Identifier>, SubscriptionError> {
        let mut documents = self.documents.lock().expect("the documents are never poisoned");
        let mut expired = Vec::new();
        for document in documents.iter_mut() {
            let subscription: Subscription = sonic_rs::from_value(document)?;
            let standing = &subscription.lifecycle.standing;
            if standing.status != SubscriptionStatus::Expired && standing.expires_at.is_some_and(|expires_at| expires_at <= cutoff) {
                document["status"] = json!("expired");
                expired.push(subscription.id);
            }
        }
        Ok(expired)
    }

    /// Stores the selection and the context source filter of the
    /// subscription created, which are all a companion is matched against
    /// registrations by.
    async fn create_subscription(
        &self,
        _target: &ContextTarget,
        id: &Identifier,
        fields: &SubscriptionFields<'_>,
        _status: SubscriptionStatus,
        _encountered_sources: &[ContextSourcePseudonym],
    ) -> Result<(), SubscriptionError> {
        let mut document = json!({
            "id": id.as_str(),
            "type": "Subscription",
            "entities": fields.entities,
            "notification": {"endpoint": {"uri": "http://broker.example:1056/ngsi-ld/andromeda/v1/notifications"}},
            "status": "active",
            "createdAt": WRITTEN_AT,
            "modifiedAt": WRITTEN_AT
        });
        if let Some(watched) = fields.watched_attributes {
            document["watchedAttributes"] = json!(watched);
        }
        if let Some(csf) = fields.csf {
            document["csf"] = json!(csf);
        }
        self.replace(document);
        Ok(())
    }

    /// Counts the updates running at once, and yields once while it runs so
    /// that a second update started beside it can begin before it ends. The
    /// stored document is left as it was, and the notification endpoint the
    /// update writes is recorded.
    async fn update_subscription(
        &self,
        _target: &ContextTarget,
        id: &Identifier,
        fields: &SubscriptionFields<'_>,
        _status: SubscriptionStatus,
        _restart: NotifyingRestart,
        _encountered_sources: &[ContextSourcePseudonym],
    ) -> Result<u64, SubscriptionError> {
        if !self.holds(id) {
            return Ok(0);
        }
        if let Some(notification) = fields.notification {
            self.endpoints_written
                .lock()
                .expect("the written endpoints are never poisoned")
                .push((id.clone(), notification.endpoint.uri.as_str().to_owned()));
        }
        let running = self.updates_in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.most_updates_at_once.fetch_max(running, Ordering::SeqCst);
        yield_now().await;
        self.updates_in_flight.fetch_sub(1, Ordering::SeqCst);
        Ok(1)
    }
}

#[async_trait]
impl NotificationAccounting for RecordingSubscriptions {
    async fn claim_notification_slot(
        &self,
        _target: &ContextTarget,
        _id: &Identifier,
        _gate: NotificationSlotGate,
    ) -> Result<NotificationSlot, SubscriptionError> {
        self.claims.fetch_add(1, Ordering::SeqCst);
        Ok(NotificationSlot::Claimed(OutcomeRecord::OutcomeOnly))
    }

    async fn record_outcomes(&self, _target: &ContextTarget, _id: &Identifier, tally: OutcomeTally) -> Result<(), SubscriptionError> {
        self.successes.fetch_add(tally.successes(), Ordering::SeqCst);
        Ok(())
    }
}
