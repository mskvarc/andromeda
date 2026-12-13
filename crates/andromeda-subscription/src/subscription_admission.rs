//! The validation a subscription create runs before it reads or writes
//! anything (clauses 5.8.1.4 and 5.11.2.4).
//!
//! Every rule a create body is held to that needs no store runs here: the
//! members the other kind of subscription reserves, the clause 5.2.12
//! restrictions, the notification endpoint, the `jsonldContext` it names, and
//! the expansion of its terms under the request's `@context`. Clause 5.8.1.4
//! lists the `BadRequestData` of those rules before `AlreadyExists`, so a body
//! both invalid and naming a taken identifier is refused as invalid. Nothing
//! here reaches the store, so a request is judged by it before the tenant it
//! names is provisioned. The steps that do (the identifier lookup, the hosted
//! notification context and the write) are the service's.

use crate::{
    endpoint_admission::{SubscriptionEndpointValidator, validate_endpoint},
    error::SubscriptionError,
    expanded_terms::ExpandedTerms,
    filter_admission::SubscriptionFilterAdmission,
    request_validation,
    variant::SubscriptionVariant,
};
use andromeda_jsonld::{context_spec::ContextSpec, context_validation::admit_context_reference, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_model::subscription_request::SubscriptionRequest;
use andromeda_telemetry::subscription_ops::{self, SubscriptionOperation};
use iri_rs::IriBuf;
use std::sync::Arc;

/// The store-free validation of one kind of subscription.
pub struct SubscriptionAdmission<V: SubscriptionVariant> {
    /// Resolves the `jsonldContext` a subscription names, and every context
    /// its notifications are compacted under.
    pub(crate) engine: JsonLdEngine,
    /// What this kind of subscription does differently from the other.
    pub(crate) variant: V,
    /// Refuses an endpoint no delivery binding of this broker serves.
    pub(crate) endpoint_validator: Arc<dyn SubscriptionEndpointValidator>,
    /// What a written `geoQ`, `q` and `csf` are admitted under.
    pub(crate) filter_admission: SubscriptionFilterAdmission,
}

/// A subscription create body the validation admitted, with its terms
/// expanded.
///
/// Only [`SubscriptionAdmission::admit`] constructs one, so holding one proves
/// the body passed every rule a create needs no store for.
#[derive(Debug)]
pub struct AdmittedSubscription {
    /// The body as written.
    pub(crate) request: SubscriptionRequest,
    /// Its terms, expanded under the request's `@context`.
    pub(crate) expanded: ExpandedTerms,
}

impl<V: SubscriptionVariant> SubscriptionAdmission<V> {
    /// The validation of the kind of subscription `variant` describes,
    /// resolving contexts with `engine`, asking `endpoint_validator` about a
    /// notification endpoint, and admitting filters under `filter_admission`.
    #[must_use]
    pub const fn new(
        engine: JsonLdEngine,
        variant: V,
        endpoint_validator: Arc<dyn SubscriptionEndpointValidator>,
        filter_admission: SubscriptionFilterAdmission,
    ) -> SubscriptionAdmission<V> {
        SubscriptionAdmission {
            engine,
            variant,
            endpoint_validator,
            filter_admission,
        }
    }

    /// The JSON-LD processor the validation resolves contexts with, which also
    /// admits the request's user `@context` (clause 5.5.7).
    #[must_use]
    pub const fn engine(&self) -> &JsonLdEngine {
        &self.engine
    }

    /// Validate the create body `request`, whose terms are expanded under
    /// `context`. A refusal is counted as a failed create.
    ///
    /// # Errors
    ///
    /// Returns [`SubscriptionError::Validation`] when the body does not
    /// satisfy clause 5.8.1 or names an endpoint this broker cannot deliver
    /// over, [`SubscriptionError::Query`] when a filter is refused or a term
    /// does not expand, and [`SubscriptionError::JsonLd`] when the
    /// `jsonldContext` it names cannot be resolved or declares a JSON-LD Scoped
    /// Context.
    pub async fn admit(&self, request: SubscriptionRequest, context: &ContextSpec) -> Result<AdmittedSubscription, SubscriptionError> {
        let admitted = self.admitted(request, context).await;
        if admitted.is_err() {
            subscription_ops::record_result(SubscriptionOperation::Create, &admitted);
        }
        admitted
    }

    /// The validation of [`SubscriptionAdmission::admit`], uncounted.
    async fn admitted(&self, request: SubscriptionRequest, context: &ContextSpec) -> Result<AdmittedSubscription, SubscriptionError> {
        self.variant.validate_members(&request)?;
        let admitted_q = request_validation::validate_create_request(&request, self.filter_admission)?;
        validate_endpoint(
            request.notification.as_ref().and_then(|notification| notification.endpoint.as_ref()),
            self.endpoint_validator.as_ref(),
        )?;
        self.admit_jsonld_context(request.jsonld_context.as_set()).await?;
        // The expansion reads the selection, the notification and the filters,
        // never `jsonldContext`, so it needs no notification context yet.
        let expanded = self.variant.expand_terms(&request, context, admitted_q.as_ref()).await?;
        Ok(AdmittedSubscription { request, expanded })
    }

    /// Admit the user `@context` the `jsonldContext` a request names, if it
    /// names one: clauses 5.8.1.4 and 5.8.2.4 refuse an unavailable one with
    /// `LdContextNotAvailable` and an invalid one with `BadRequestData`, and
    /// clause 5.5.7 refuses one declaring a JSON-LD Scoped Context, which could
    /// modify Core terms while a notification is compacted under it.
    pub(crate) async fn admit_jsonld_context(&self, jsonld_context: Option<&IriBuf>) -> Result<(), SubscriptionError> {
        if let Some(reference) = jsonld_context {
            admit_context_reference(&self.engine, reference).await?;
        }
        Ok(())
    }
}
