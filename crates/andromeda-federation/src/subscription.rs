//! Forwarding subscription operations to a registered context source
//! (clauses 5.8.1.4, 5.8.2.4 and 5.8.5.4).
//!
//! A reduced copy of a local subscription is placed at, updated at, or removed
//! from a context source whose registration advertises the matching clause 4.20
//! operation. The representation rules are the ones every forwarded request
//! obeys (`forwarded_payload`), and the outcome is the typed write outcome the
//! provision paths use, so a source's answer is read the same way everywhere.

use crate::{
    FederationService,
    acted_on_answer::ActedOnAnswer,
    answer_limits::AnswerContent,
    error::FederationError,
    forward_deadline::ForwardDeadline,
    forwarded_payload::OutgoingBody,
    forwarding_url::forwarding_url,
    operation::ForwardingOperation,
    outcome::{ForwardedWriteOutcome, TransportFailure},
    registration_payload::context_source_info,
    remote_answer::RemoteAnswer,
    request::TriggeringRequest,
    subscription_forward_failure::SubscriptionForwardFailure,
    transport::ForwardedRequest,
};
use andromeda_http_headers::via::Via;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{registration::ContextSourceRegistration, subscription_request::SubscriptionRequest};
use andromeda_ngsi_ld_render::version::{
    deletion::{DeletionEncoding, DeletionSite},
    filter_feature::FilterFeature,
};
use serde::Deserialize;
use tracing::debug;

/// One subscription operation to forward to a context source.
pub enum SubscriptionForward<'a> {
    /// `POST /subscriptions` with the reduced copy (clause 5.8.1.4).
    Create {
        /// The reduced subscription.
        body: &'a SubscriptionRequest,
        /// The context the subscription's terms are expressed in.
        context: &'a ContextSpec,
        /// The chain the subscription came here with, which the copy's extends
        /// (clause 6.3.18), absent for one created here.
        via: Option<&'a Via>,
    },
    /// `PATCH /subscriptions/{id}` with the reduced copy (clause 5.8.2.4).
    Update {
        /// The subscription the source assigned when the copy was created.
        remote_id: &'a Identifier,
        /// The reduced subscription fragment.
        body: &'a SubscriptionRequest,
        /// The context the fragment's terms are expressed in.
        context: &'a ContextSpec,
        /// As for the creation, so a source that did not store the chain then
        /// learns it.
        via: Option<&'a Via>,
    },
    /// `DELETE /subscriptions/{id}` (clause 5.8.5.4). It names this broker alone:
    /// a deletion ends where nothing is left to delete, and one may have to reach
    /// a source the subscription came through.
    Delete {
        /// The subscription the source assigned when the copy was created.
        remote_id: &'a Identifier,
    },
}

impl SubscriptionForward<'_> {
    /// The clause 4.20 operation the registration has to advertise.
    const fn operation(&self) -> ForwardingOperation {
        match self {
            SubscriptionForward::Create { .. } => ForwardingOperation::CreateSubscription,
            SubscriptionForward::Update { .. } => ForwardingOperation::UpdateSubscription,
            SubscriptionForward::Delete { .. } => ForwardingOperation::DeleteSubscription,
        }
    }

    /// Whether `registration` advertises the operation this forward needs
    /// (clause 5.8.1.4: "if the Context Source Registration indicates support
    /// for ..."), so a caller can tell before the forward whether it is sent.
    #[must_use]
    pub fn admission(&self, registration: &ContextSourceRegistration) -> SubscriptionForwardAdmission {
        SubscriptionForwardAdmission::of(self.operation(), registration)
    }
}

/// Whether a registration advertises the operation a forward needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubscriptionForwardAdmission {
    /// The registration advertises the operation; the forward was attempted.
    Forwarded,
    /// The registration does not advertise the operation; nothing was sent.
    NotAdvertised,
}

impl SubscriptionForwardAdmission {
    /// Whether `registration` advertises the creation of subscriptions, so a
    /// caller can tell before it builds a copy whether one would be sent.
    #[must_use]
    pub fn of_creation(registration: &ContextSourceRegistration) -> SubscriptionForwardAdmission {
        SubscriptionForwardAdmission::of(ForwardingOperation::CreateSubscription, registration)
    }

    /// Whether `registration` advertises the update of subscriptions, so a
    /// caller can tell before it builds a fragment whether one would be sent.
    #[must_use]
    pub fn of_update(registration: &ContextSourceRegistration) -> SubscriptionForwardAdmission {
        SubscriptionForwardAdmission::of(ForwardingOperation::UpdateSubscription, registration)
    }

    /// Whether `registration` advertises the deletion of subscriptions, so a
    /// caller can tell before it places a further copy whether the one it
    /// replaces can be deleted.
    #[must_use]
    pub fn of_deletion(registration: &ContextSourceRegistration) -> SubscriptionForwardAdmission {
        SubscriptionForwardAdmission::of(ForwardingOperation::DeleteSubscription, registration)
    }

    /// Whether `registration` advertises `operation` (clause 5.8.1.4, "if the
    /// Context Source Registration indicates support for ...").
    fn of(operation: ForwardingOperation, registration: &ContextSourceRegistration) -> SubscriptionForwardAdmission {
        if operation.matches(registration) {
            SubscriptionForwardAdmission::Forwarded
        } else {
            SubscriptionForwardAdmission::NotAdvertised
        }
    }
}

/// Whether the source of `registration` reads the deletion of a Subscription
/// member, as the version it declares does or, when it declares none, the
/// version this broker conforms to (clause 4.3.6.6). An update sent to a source
/// that reads none goes out without its deletions.
///
/// # Errors
///
/// Returns [`FederationError::Internal`] when the registration's admitted
/// `contextSourceInfo` does not read as admitted.
pub fn reads_member_deletions(registration: &ContextSourceRegistration) -> Result<bool, FederationError> {
    let conformance = context_source_info(registration)?.ngsild_conformance;
    Ok(DeletionEncoding::for_target(conformance, DeletionSite::MergedMember).is_some())
}

/// Whether the source of `registration` knows `feature` of the filters a
/// Subscription holds, as the version it declares does or, when it declares
/// none, the version this broker conforms to (clause 4.3.6.6).
///
/// # Errors
///
/// As [`reads_member_deletions`].
pub fn reads_filter_feature(registration: &ContextSourceRegistration, feature: FilterFeature) -> Result<bool, FederationError> {
    let conformance = context_source_info(registration)?.ngsild_conformance;
    Ok(feature.is_known_to(conformance))
}

/// The identity a source answers a created subscription with, when it echoes
/// the document (clause 5.2.12 `id`).
#[derive(Deserialize)]
struct AssignedIdentity {
    /// The subscription identifier the source holds the copy under.
    id: Identifier,
}

/// What one subscription forward produced.
pub struct ForwardedSubscription {
    /// Whether the source was contacted at all.
    pub admission: SubscriptionForwardAdmission,
    /// The source's answer, when it was contacted.
    pub outcome: Option<ForwardedWriteOutcome>,
}

impl ForwardedSubscription {
    /// The subscription identifier the source assigned on a create, read from
    /// its `Location` is not available here, so from the 201 response body's
    /// `id` when the source echoes the document, else the one the request named.
    #[must_use]
    pub fn assigned_id(&self, requested: &Identifier) -> Identifier {
        match &self.outcome {
            Some(ForwardedWriteOutcome::Completed { body, .. }) => body.decoded::<AssignedIdentity>().map_or_else(|| requested.clone(), |assigned| assigned.id), // clone: the caller keeps the id it minted
            Some(
                ForwardedWriteOutcome::RemoteHttpFailure { .. }
                | ForwardedWriteOutcome::Transport(_)
                | ForwardedWriteOutcome::LoopDetected
                | ForwardedWriteOutcome::NotAdvertised
                | ForwardedWriteOutcome::UpsertFollowUpNotAdvertised
                | ForwardedWriteOutcome::PurgeNotSupported(_),
            )
            | None => requested.clone(),
        }
    }

    /// Why the source did not complete the operation; `None` when it did.
    #[must_use]
    pub fn failure(&self) -> Option<SubscriptionForwardFailure> {
        match &self.outcome {
            Some(ForwardedWriteOutcome::Completed { .. }) => None,
            Some(ForwardedWriteOutcome::RemoteHttpFailure { status, body }) => Some(SubscriptionForwardFailure::Answered(RemoteAnswer {
                status: *status,
                problem: body.problem(),
            })),
            Some(ForwardedWriteOutcome::Transport(failure)) => Some(SubscriptionForwardFailure::Transport(failure.clone())), // clone: the failure outlives the outcome it reports
            Some(ForwardedWriteOutcome::LoopDetected) => Some(SubscriptionForwardFailure::LoopDetected),
            Some(ForwardedWriteOutcome::NotAdvertised | ForwardedWriteOutcome::UpsertFollowUpNotAdvertised | ForwardedWriteOutcome::PurgeNotSupported(_))
            | None => Some(SubscriptionForwardFailure::NotAdvertised),
        }
    }
}

impl FederationService {
    /// Forward one subscription operation to `registration`, when it
    /// advertises the operation ([`SubscriptionForward::admission`]), waiting for
    /// the answer as `deadline` says.
    pub async fn forward_subscription(
        &self,
        registration: &ContextSourceRegistration,
        forward: SubscriptionForward<'_>,
        deadline: ForwardDeadline,
    ) -> ForwardedSubscription {
        match forward.admission(registration) {
            SubscriptionForwardAdmission::NotAdvertised => ForwardedSubscription {
                admission: SubscriptionForwardAdmission::NotAdvertised,
                outcome: None,
            },
            SubscriptionForwardAdmission::Forwarded => ForwardedSubscription {
                admission: SubscriptionForwardAdmission::Forwarded,
                outcome: Some(self.send_subscription_forward(registration, forward, deadline).await),
            },
        }
    }

    /// Send the forward and read the source's answer.
    async fn send_subscription_forward(
        &self,
        registration: &ContextSourceRegistration,
        forward: SubscriptionForward<'_>,
        deadline: ForwardDeadline,
    ) -> ForwardedWriteOutcome {
        let unreachable = |error: FederationError| ForwardedWriteOutcome::Transport(TransportFailure::unprepared(error));
        let via = match &forward {
            SubscriptionForward::Create { via, .. } | SubscriptionForward::Update { via, .. } => *via,
            SubscriptionForward::Delete { .. } => None,
        };
        let triggering = TriggeringRequest { via, headers: None };
        if self.registration_loops(registration, triggering.via) {
            return ForwardedWriteOutcome::LoopDetected;
        }
        if let Some(failure) = self.cooldowns.holding_back(registration) {
            return ForwardedWriteOutcome::Transport(failure);
        }
        let (method, path, body, context) = match &forward {
            SubscriptionForward::Create { body, context, .. } => (reqwest::Method::POST, vec!["subscriptions"], Some(*body), *context),
            SubscriptionForward::Update { remote_id, body, context, .. } => {
                (reqwest::Method::PATCH, vec!["subscriptions", remote_id.as_str()], Some(*body), *context)
            }
            SubscriptionForward::Delete { remote_id } => (reqwest::Method::DELETE, vec!["subscriptions", remote_id.as_str()], None, &CORE_CONTEXT),
        };
        let url = match forwarding_url(registration.access.endpoint.url(), &path, None) {
            Ok(url) => url,
            Err(error) => return unreachable(error),
        };
        debug!("CS forwarding subscription {} {}", method, url);
        // A reduced subscription is respelled member by member, so its shape
        // survives a configured forwarding context (clause 4.3.6.6).
        let payload = match self.payload_for(registration, context, body.map(OutgoingBody::Subscription)).await {
            Ok(payload) => payload,
            Err(error) => return unreachable(error),
        };
        let request = match self.build_unscoped_request(ForwardedRequest {
            method,
            url,
            payload: &payload,
            registration,
            triggering,
            linked_map: None,
        }) {
            Ok(request) => request,
            Err(error) => return unreachable(error),
        };
        let timeout = self.time_given(registration, deadline);
        // `timeout` may be the registration's own, which nothing caps, so a source
        // that stalls holds little of the budget meanwhile.
        let sent = self.send_request_within(registration, request, ActedOnAnswer::NoErrorAnswer, timeout, AnswerContent::Acknowledgement);
        match sent.await {
            Ok(sent) => ForwardedWriteOutcome::of_sent(&registration.id, sent),
            Err(failure) => ForwardedWriteOutcome::Transport(failure),
        }
    }
}

/// The context a body-less forward is expressed against.
static CORE_CONTEXT: ContextSpec = ContextSpec::core_only();

#[cfg(test)]
mod tests {
    use crate::{
        answer_body::AnswerBody,
        outcome::ForwardedWriteOutcome,
        subscription::{ForwardedSubscription, SubscriptionForwardAdmission, reads_member_deletions},
    };
    use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
    use bytes::Bytes;
    use sonic_rs::json;

    fn registration_advertising(operations: &[&str]) -> ContextSourceRegistration {
        sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:ContextSourceRegistration:peer",
            "type": "ContextSourceRegistration",
            "endpoint": "https://peer.example.org",
            "operations": operations,
            "information": [{"entities": [{"type": "https://example.org/Vehicle"}]}],
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("valid registration")
    }

    /// V1.5.1 clause 5.5.4 refuses any null member value and its clause 5.5.8
    /// deletes nothing, so a 1.5 source alone reads no deletion.
    #[test]
    fn only_a_1_5_source_reads_no_member_deletion() {
        for (conformance, reads) in [(None, true), (Some("1.4"), true), (Some("1.5"), false), (Some("1.6"), true)] {
            let mut registration = registration_advertising(&["updateSubscription"]);
            registration.access.context_source_info =
                conformance.map(|version| vec![sonic_rs::from_value(&json!({"key": "ngsildConformance", "value": version})).expect("a key-value pair")]);
            pretty_assertions::assert_eq!(reads_member_deletions(&registration).ok(), Some(reads), "{conformance:?}");
        }
    }

    /// Clause 5.8.1.4: a copy is updated only at a source whose registration
    /// indicates support for the Update Subscription operation.
    #[test]
    fn the_update_admission_follows_the_update_subscription_operation() {
        pretty_assertions::assert_eq!(
            SubscriptionForwardAdmission::of_update(&registration_advertising(&["createSubscription", "updateSubscription"])),
            SubscriptionForwardAdmission::Forwarded
        );
        pretty_assertions::assert_eq!(
            SubscriptionForwardAdmission::of_update(&registration_advertising(&["createSubscription", "deleteSubscription"])),
            SubscriptionForwardAdmission::NotAdvertised
        );
    }

    fn forwarded(outcome: ForwardedWriteOutcome) -> ForwardedSubscription {
        ForwardedSubscription {
            admission: SubscriptionForwardAdmission::Forwarded,
            outcome: Some(outcome),
        }
    }

    #[test]
    fn a_completed_forward_reports_no_failure() {
        let completed = forwarded(ForwardedWriteOutcome::Completed {
            status: 201,
            body: AnswerBody::Absent,
        });
        assert!(completed.failure().is_none());
    }

    /// Clause 6.3.17: a refused copy is reported with the problem detail the
    /// source answered, which names what it refused.
    #[test]
    fn a_refused_forward_reports_the_status_and_the_problem_detail_of_the_source() {
        let refused = forwarded(ForwardedWriteOutcome::RemoteHttpFailure {
            status: 400,
            body: AnswerBody::Text(
                Bytes::from_static(
                    br#"{"type":"https://uri.etsi.org/ngsi-ld/errors/BadRequestData","detail":"entities or watchedAttributes must be present"}"#,
                )
                .into(),
            ),
        });
        pretty_assertions::assert_eq!(
            refused.failure().map(|failure| failure.to_string()).as_deref(),
            Some("context source answered HTTP 400: entities or watchedAttributes must be present")
        );
    }

    #[test]
    fn a_forward_never_sent_reports_the_operation_as_not_advertised() {
        let unsent = ForwardedSubscription {
            admission: SubscriptionForwardAdmission::NotAdvertised,
            outcome: None,
        };
        pretty_assertions::assert_eq!(
            unsent.failure().map(|failure| failure.to_string()).as_deref(),
            Some("the registration does not advertise the operation")
        );
    }
}
