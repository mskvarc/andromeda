//! The subscription lifecycle both kinds of subscription share (ETSI GS CIM
//! 009 clauses 5.8.1 to 5.8.5 and 5.11.2 to 5.11.6).
//!
//! `SubscriptionService<V>` owns create, retrieve, list, update, delete and
//! expiry for entity subscriptions and Context Source Registration
//! Subscriptions alike; what the two do differently is declared by
//! `crate::variant::SubscriptionVariant` and nothing else. Retrieval and
//! listing live in `read`; this module holds the service and its mutations.

use crate::{
    change::{SubscriptionChangeSink, UpsertKind},
    creation_origin::CreationOrigin,
    endpoint_admission::validate_endpoint,
    error::SubscriptionError,
    fields::SubscriptionWriteValues,
    forwarding_hook::SubscriptionForwardingHook,
    merged_validation::validate_merged_subscription,
    notification_context,
    notifying_since::{NotifyingRestart, SinceRestart},
    request_validation,
    status::{compute_updated_status, requested_status_change},
    store::{subscription_lookup::SubscriptionLookup, subscription_records::SubscriptionRecords},
    subscription_admission::{AdmittedSubscription, SubscriptionAdmission},
    subscription_context::SubscriptionContext,
    subscription_invariant::SubscriptionInvariant,
    variant::SubscriptionVariant,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_http_headers::via::Via;
use andromeda_jsonld::user_context_admission::AdmittedContext;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, ngsi_ld_urn::SubscriptionId};
use andromeda_ngsi_ld_model::{subscription::SubscriptionStatus, subscription_request::SubscriptionRequest};
use andromeda_telemetry::subscription_ops::{self, SubscriptionOperation};
use chrono::{DateTime, Utc};
use std::sync::Arc;

/// Mint the identifier of a subscription whose client named none (clause
/// 5.8.1.4).
fn generate_id() -> Result<Identifier, SubscriptionError> {
    SubscriptionId::mint()
        .map(Identifier::from)
        .map_err(|error| SubscriptionInvariant::MintedIdentifier(error).into())
}

/// Generic subscription service providing CRUD operations shared by entity and CSR subscriptions.
pub struct SubscriptionService<V: SubscriptionVariant> {
    /// Reads a subscription back for retrieval and for the merge an update
    /// writes.
    lookup: Arc<dyn SubscriptionLookup>,
    /// Lists, creates, updates, deletes and expires the subscriptions.
    records: Arc<dyn SubscriptionRecords>,
    /// The store-free validation of a create, whose engine, variant, endpoint
    /// validator and filter admission every other operation uses too.
    admission: Arc<SubscriptionAdmission<V>>,
    /// Optional sink for completed subscription changes.
    change_sink: Option<Arc<dyn SubscriptionChangeSink<V::Change>>>,
    /// The distributed side of the lifecycle (clauses 5.8.1.4, 5.8.2.4,
    /// 5.8.5.4), absent for the variants that have none.
    forwarding_hook: Option<Arc<dyn SubscriptionForwardingHook>>,
}

impl<V> SubscriptionService<V>
where
    V: SubscriptionVariant,
{
    /// Publish `change` to the change sink, when one is attached.
    async fn emit_change(&self, change: V::Change) {
        if let Some(ref sink) = self.change_sink {
            sink.publish(change).await;
        }
    }

    /// Construct subscription lifecycle policy reading subscriptions through
    /// `lookup` and writing them through `records`, validating every request
    /// with `admission`.
    pub fn new(
        lookup: Arc<dyn SubscriptionLookup>,
        records: Arc<dyn SubscriptionRecords>,
        admission: Arc<SubscriptionAdmission<V>>,
        change_sink: Option<Arc<dyn SubscriptionChangeSink<V::Change>>>,
    ) -> SubscriptionService<V> {
        SubscriptionService {
            lookup,
            records,
            admission,
            change_sink,
            forwarding_hook: None,
        }
    }

    /// The store-free validation a create body passes before
    /// [`SubscriptionService::create`] takes it.
    #[must_use]
    pub const fn admission(&self) -> &Arc<SubscriptionAdmission<V>> {
        &self.admission
    }

    /// Attach the distributed side of the lifecycle.
    #[must_use]
    pub fn with_forwarding_hook(mut self, hook: Arc<dyn SubscriptionForwardingHook>) -> SubscriptionService<V> {
        self.forwarding_hook = Some(hook);
        self
    }

    /// The distributed side of a change to `target`: only the live branch takes
    /// part in distributed operations.
    fn hook_of(&self, target: &ContextTarget) -> Option<Arc<dyn SubscriptionForwardingHook>> {
        self.forwarding_hook.as_ref().filter(|_| target.permits_federation()).map(Arc::clone)
    }

    /// Create a new subscription from the body `admitted`, which
    /// [`SubscriptionAdmission::admit`] validated under the `@context` of
    /// `subscription_context`.
    ///
    /// `incoming_via` is the `Via` chain the request came with (Table 6.3.18-2),
    /// absent for a request that passed through no context source. It is stored
    /// with the subscription, and the forwarding hook decides by it where a copy
    /// goes, so that none returns to a context source the subscription passed
    /// through, this broker among them.
    ///
    /// # Errors
    ///
    /// Returns [`SubscriptionError::AlreadyExists`] when the requested `id` is
    /// taken; [`SubscriptionError::JsonLd`] when the `@context` applicable to
    /// the request cannot be resolved; [`SubscriptionError::ContextHosting`]
    /// when that `@context` needs a hosted wrapper that cannot be stored
    /// (clause 5.8.1.4); [`SubscriptionError::Validation`] when the
    /// initialised body is no subscription the store can hold; and
    /// [`SubscriptionError::Persistence`] when the store rejects the write. What
    /// becomes of the copies at the context sources is no error: the local
    /// subscription is created either way.
    pub async fn create(
        &self,
        target: &ContextTarget,
        admitted: AdmittedSubscription,
        subscription_context: SubscriptionContext<'_>,
        incoming_via: Option<&Via>,
    ) -> Result<Identifier, SubscriptionError> {
        self.create_for(target, admitted, subscription_context, CreationOrigin::Requested(incoming_via))
            .await
    }

    /// Create the admitted subscription for `origin`, as
    /// [`SubscriptionService::create`] does for a request.
    ///
    /// # Errors
    ///
    /// As [`SubscriptionService::create`], and
    /// [`SubscriptionError::Persistence`] when the subscription it is to mirror
    /// does not exist or has a companion.
    pub async fn create_for(
        &self,
        target: &ContextTarget,
        admitted: AdmittedSubscription,
        subscription_context: SubscriptionContext<'_>,
        origin: CreationOrigin<'_>,
    ) -> Result<Identifier, SubscriptionError> {
        let AdmittedSubscription { mut request, expanded } = admitted;
        let result: Result<Identifier, SubscriptionError> = async {
            let id = match request.id.take() {
                Some(provided_id) => {
                    if self.records.exists(target, &provided_id).await? {
                        return Err(SubscriptionError::already_exists(&provided_id));
                    }
                    provided_id
                }
                None => generate_id()?,
            };

            // Clause 5.8.1.4 (and clause 5.11.2.4 "as described in clause
            // 5.8.1.4"): a subscription created without `jsonldContext` has the
            // member initialised from the `@context` applicable to it, so by the
            // time the request is read the member reflects that initialisation.
            notification_context::initialize_notification_context(&mut request.jsonld_context, subscription_context, &self.admission.engine).await?;

            let status = compute_updated_status(SubscriptionStatus::Active, &requested_status_change(&request));
            let values = SubscriptionWriteValues::from_create(request, expanded)?;
            let fields = values.to_fields();

            self.records.create_subscription(target, &id, &fields, status, origin).await?;
            self.emit_change(self.admission.variant.make_upserted(target.clone(), id.clone(), UpsertKind::Created))
                .await; // clone: the caller and change event each own the branch and identifier.
            if let Some(hook) = self.hook_of(target) {
                hook.written(id.clone()).await; // clone: the caller is answered with the identifier
            }
            Ok(id)
        }
        .await;
        subscription_ops::record_result(SubscriptionOperation::Create, &result);
        result
    }

    /// Update an existing subscription with the given fragment, whose terms
    /// are expanded under `context`.
    ///
    /// `incoming_via` is the `Via` chain the request came with, as for
    /// [`SubscriptionService::create`]. A broker that placed its copy here names
    /// itself in every update of it, so a subscription whose creation did not
    /// store the chain learns it here.
    ///
    /// The stored `jsonldContext` changes only when the fragment names one
    /// (clauses 5.8.2.4 and 5.5.8): initialising it from the applicable
    /// `@context` is a clause 5.8.1.4 creation step, so an update whose request
    /// merely names a context leaves the subscriber's choice in place and hosts
    /// nothing.
    ///
    /// # Errors
    ///
    /// Returns [`SubscriptionError::Validation`] when the fragment does not
    /// satisfy clause 5.8.2 or names an endpoint this broker cannot deliver
    /// over; [`SubscriptionError::NotFound`] when `target` holds no
    /// subscription under `id`; [`SubscriptionError::JsonLd`] when the request
    /// `@context` or the subscription's own `jsonldContext` cannot be resolved
    /// or the terms cannot be expanded; [`SubscriptionError::Persistence`]
    /// when the store rejects the write. What becomes of the copies at the
    /// context sources is no error: the local subscription is updated either
    /// way.
    pub async fn update(
        &self,
        target: &ContextTarget,
        id: &Identifier,
        request: SubscriptionRequest,
        context: &AdmittedContext,
        incoming_via: Option<&Via>,
    ) -> Result<(), SubscriptionError> {
        let result: Result<(), SubscriptionError> = async {
            let admission = self.admission.as_ref();
            validate_endpoint(
                request.notification.as_ref().and_then(|notification| notification.endpoint.as_ref()),
                admission.endpoint_validator.as_ref(),
            )?;

            admission.variant.validate_members(&request)?;
            let admitted_q = request_validation::validate_common_members(&request, admission.filter_admission)?;
            admission.variant.validate_update_extra(&request)?;
            request_validation::validate_notification_fragment(&request)?;

            admission.admit_jsonld_context(request.jsonld_context.as_set()).await?;

            let expanded = admission.variant.expand_terms(&request, context, admitted_q.as_ref()).await?;

            let existing = self.get(target, id).await?;
            // Nothing is modified, so `modifiedAt` stays and no change is announced (clause 4.8).
            if request.is_empty() {
                return Ok(());
            }
            let existing_status = existing.lifecycle.standing.reported_status(Utc::now());
            let status = compute_updated_status(existing_status, &requested_status_change(&request));
            let restart = NotifyingRestart::of_update(
                existing_status,
                status,
                SinceRestart::of_selection(&request, &expanded, &existing, self.admission.variant.registration_match_reach()),
            );
            let merged = SubscriptionWriteValues::merged(request, expanded, existing)?;
            validate_merged_subscription(&merged)?;
            let fields = merged.to_fields();

            let updated = self.records.update_subscription(target, id, &fields, status, restart, incoming_via).await?;
            if updated == 0 {
                return Err(SubscriptionError::not_found(id));
            }

            self.emit_change(self.admission.variant.make_upserted(target.clone(), id.clone(), UpsertKind::Updated))
                .await; // clone: the change event owns the branch and identifier.
            if let Some(hook) = self.hook_of(target) {
                hook.written(id.clone()).await; // clone: the hook goes on after the caller is answered
            }
            Ok(())
        }
        .await;
        subscription_ops::record_result(SubscriptionOperation::Update, &result);
        result
    }

    /// Delete a subscription by its identifier.
    ///
    /// # Errors
    ///
    /// Returns [`SubscriptionError::NotFound`] when `target` holds no
    /// subscription under `id`, and [`SubscriptionError::Persistence`] when
    /// the store rejects the delete. What becomes of the copies at the context
    /// sources is no error: the local subscription is deleted either way.
    pub async fn delete(&self, target: &ContextTarget, id: &Identifier) -> Result<(), SubscriptionError> {
        let result: Result<(), SubscriptionError> = async {
            // Captured before the row goes: the store deletes the forwarding
            // mappings together with the subscription.
            let hook = self.hook_of(target);
            let teardown = match &hook {
                Some(hook) => hook
                    .teardown_of(id)
                    .await
                    .inspect_err(|error| tracing::warn!(subscription = %id, %error, "subscription forwarding teardown could not be captured"))
                    .ok(),
                None => None,
            };
            let deleted = self.records.delete(target, id).await?;
            if deleted == 0 {
                return Err(SubscriptionError::not_found(id));
            }

            self.emit_change(self.admission.variant.make_deleted(target.clone(), id.clone())).await; // clone: the change event owns the branch and identifier.
            if let (Some(hook), Some(teardown)) = (hook, teardown) {
                hook.deleted(id.clone(), teardown).await; // clone: the hook goes on after the caller is answered
            }
            Ok(())
        }
        .await;
        subscription_ops::record_result(SubscriptionOperation::Delete, &result);
        result
    }

    /// Transition subscriptions due at `cutoff`, publish one variant-owned
    /// deletion change for each, and withdraw what each left at the context
    /// sources. The transition stands whatever becomes of that.
    pub(crate) async fn expire_due(&self, target: &ContextTarget, cutoff: DateTime<Utc>) -> Result<Vec<Identifier>, SubscriptionError> {
        let identifiers = self.records.expire_due(target, cutoff).await?;
        for identifier in &identifiers {
            self.emit_change(self.admission.variant.make_deleted(target.clone(), identifier.clone())).await; // clone: the policy outcome and change sink each own the branch and identifier.
            if let Some(hook) = self.hook_of(target) {
                hook.expired(identifier.clone()).await; // clone: the hook goes on after the sweep has moved on
            }
        }
        Ok(identifiers)
    }
}

/// Retrieving and listing subscriptions.
mod read;
#[cfg(test)]
mod tests;
