//! Sending one forwarded request and reading what it answered with, beside
//! the registration's clause 5.2.34 health members the attempt is recorded on.

use crate::{
    FederationService,
    acted_on_answer::ActedOnAnswer,
    answer_limits::{AnswerContent, AnswerText},
    cooldown::{AnswerKind, FailureScope},
    forwarding_client::ForwardingClient,
    guarded_send::GuardedSendError,
    outcome::TransportFailure,
    partial_page::PartialPage,
    shared_answers::AnswerReader,
};
use andromeda_http_headers::{
    link::{header::Link, relation_type::RelationType},
    ngsild_content_range::NgsiLdContentRange,
    ngsild_entity_map::NgsiLdEntityMap,
    ngsild_warning::{NgsiLdWarning, NgsiLdWarningHeader},
    preference_applied::PreferenceApplied,
    warning::Warning,
};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, spec_version::SpecVersion};
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_outbound_http::endpoint_refusal::EndpointRefusal;
use andromeda_registration::store::forwarding_outcome::ForwardingOutcome;
use andromeda_telemetry::federation_ops::record_upstream_status;
use chrono::Utc;
use iri_rs::IriRefBuf;
use std::{sync::Arc, time::Duration};
use tokio::time;
use tracing::warn;

/// What a forwarded request answered with, before the caller reads the body.
#[derive(Clone)]
pub(crate) struct SentResponse {
    /// The HTTP status.
    pub(crate) status: reqwest::StatusCode,
    /// The IANA `Warning` header the source sent, if any.
    pub(crate) warning: Option<Warning>,
    /// The clause 6.3.17 warnings the source itself reported about the
    /// sources behind it, relayed to the client as part of this response.
    pub(crate) ngsild_warnings: Vec<NgsiLdWarning>,
    /// The specification version the source says its payload conforms to
    /// (clause 4.3.6.8 `Preference-Applied`), when it said.
    pub(crate) returned_version: Option<SpecVersion>,
    /// The `EntityMap` the source used (clause 5.5.14 `NGSILD-EntityMap`), when
    /// it returned one.
    pub(crate) entity_map: Option<Identifier>,
    /// The target of the source's `Link rel="next"` (clause 6.3.10), as the
    /// source wrote it: the reference to the page following this one, still to
    /// be resolved against the URL it answered.
    pub(crate) next_page: Option<IriRefBuf>,
    /// How the source cut a 206 answer short (clause 6.3.10): the temporal
    /// `Content-Range` saying how far into each entity's history the answer
    /// reaches, or none it could be read from. `None` for any other status.
    pub(crate) partial_page: Option<PartialPage>,
    /// The raw body, or why it was not read.
    pub(crate) body: AnswerText,
}

/// Why an exchange brought no answer, whichever registration it was made for.
#[derive(Clone)]
pub(crate) enum ExchangeFailure {
    /// The guard refused the endpoint; nothing was sent.
    Refused(EndpointRefusal),
    /// The request could not be built or sent, or its answer not read.
    Failed(Arc<reqwest::Error>),
}

impl From<reqwest::Error> for ExchangeFailure {
    /// The URL is the registration's endpoint, which the warning names by its
    /// registration instead.
    fn from(error: reqwest::Error) -> ExchangeFailure {
        ExchangeFailure::Failed(Arc::new(error.without_url()))
    }
}

impl From<GuardedSendError> for ExchangeFailure {
    fn from(error: GuardedSendError) -> ExchangeFailure {
        match error {
            GuardedSendError::Refused(refusal) => ExchangeFailure::Refused(refusal),
            GuardedSendError::Send(error) => ExchangeFailure::from(error),
        }
    }
}

impl ExchangeFailure {
    /// The clause 6.3.17 failure of a registration that waits `timeout` for an
    /// answer.
    fn within(self, timeout: Duration) -> TransportFailure {
        match self {
            ExchangeFailure::Refused(refusal) => TransportFailure::Refused(refusal),
            ExchangeFailure::Failed(error) if error.is_timeout() => TransportFailure::TimedOut { after: timeout },
            ExchangeFailure::Failed(error) => TransportFailure::Undelivered(error),
        }
    }
}

/// What one exchange with a Context Source ended in.
pub(crate) type Exchanged = Result<SentResponse, ExchangeFailure>;

/// Send `request`, which asks for `content`, through `client` and read its answer,
/// as much of it as the client's limits allow.
pub(crate) async fn exchange(client: &ForwardingClient, request: reqwest::Request, content: AnswerContent) -> Exchanged {
    let response = client.send_guarded(request).await?;
    let status = response.status();
    record_upstream_status(status.as_u16());
    let warning = headers::HeaderMapExt::typed_get::<Warning>(response.headers());
    let ngsild_warnings = headers::HeaderMapExt::typed_get::<NgsiLdWarningHeader>(response.headers()).map_or_default(NgsiLdWarningHeader::into_warnings);
    let returned_version = headers::HeaderMapExt::typed_get::<PreferenceApplied>(response.headers()).and_then(|applied| applied.applied_version());
    let entity_map = headers::HeaderMapExt::typed_get::<NgsiLdEntityMap>(response.headers()).map(NgsiLdEntityMap::into_inner);
    let next_page = headers::HeaderMapExt::typed_get::<Link>(response.headers())
        .and_then(|link| link.find_by_rel(RelationType::Next).next().map(|value| value.link().clone())); // clone: the answer outlives the header map it was read from
    let partial_page = (status == reqwest::StatusCode::PARTIAL_CONTENT)
        .then(|| headers::HeaderMapExt::typed_get::<NgsiLdContentRange>(response.headers()).map_or(PartialPage::Unranged, PartialPage::Ranged));
    let body = client.answers.read(response, content).await?;
    Ok(SentResponse {
        status,
        warning,
        ngsild_warnings,
        returned_version,
        entity_map,
        next_page,
        partial_page,
        body,
    })
}

/// What one forwarded attempt does to the cooldown registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RegistryEffect {
    /// The source answered with an HTTP status.
    Answered(AnswerKind),
    /// The source gave no usable answer: the endpoint failed.
    Failed,
}

/// Sort an attempt's outcome for the cooldown registry: a 404 is an answer
/// clause 6.3.17 does not count as abnormal, neither is the error answer
/// `acted_on` the operation follows up, and a transport failure is the
/// endpoint's. An answer whose body was not read is one all the same: its size
/// follows from what was asked for, and another request may ask for less.
fn registry_effect(outcome: &Result<SentResponse, TransportFailure>, acted_on: ActedOnAnswer) -> RegistryEffect {
    match outcome {
        Ok(sent) if sent.status.is_success() || sent.status == reqwest::StatusCode::NOT_FOUND || acted_on.covers(sent.status) => {
            RegistryEffect::Answered(AnswerKind::Succeeded)
        }
        Ok(_) => RegistryEffect::Answered(AnswerKind::ErrorStatus),
        Err(_) => RegistryEffect::Failed,
    }
}

impl FederationService {
    /// Send a request to `registration` and return its status, `Warning` and raw body. It
    /// stands for one of each registration of `beside` as well, waits as long as the most
    /// patient of them all, and is recorded for each.
    ///
    /// Every attempt is recorded on the registration's clause 5.2.9 health
    /// members and on the cooldown registry. A 404 is not a failure: clause
    /// 6.3.17 says a source answering 404 is not behaving abnormally, so it
    /// neither flips `status` nor opens a cooldown window, and neither does
    /// the error answer `acted_on` the operation follows up.
    pub(crate) async fn send_request(
        &self,
        registration: &ContextSourceRegistration,
        beside: &[&ContextSourceRegistration],
        request: reqwest::RequestBuilder,
        acted_on: ActedOnAnswer,
    ) -> Result<SentResponse, TransportFailure> {
        let patient = beside.iter().map(|other| self.timeout_for(other));
        let timeout = patient.fold(self.timeout_for(registration), Duration::max);
        let outcome = self.send_request_within(registration, request, acted_on, timeout, AnswerContent::Data).await;
        for other in beside {
            self.record_attempt(other, &outcome, acted_on).await;
        }
        outcome
    }

    /// Send a request for `content` as [`Self::send_request`] does, waiting
    /// `timeout` for the answer.
    pub(crate) async fn send_request_within(
        &self,
        registration: &ContextSourceRegistration,
        request: reqwest::RequestBuilder,
        acted_on: ActedOnAnswer,
        timeout: Duration,
        content: AnswerContent,
    ) -> Result<SentResponse, TransportFailure> {
        let exchanged = match request.timeout(timeout).build() {
            Ok(request) => exchange(&self.client, request, content).await,
            Err(error) => Err(ExchangeFailure::from(error)),
        };
        let outcome = exchanged.map_err(|failure| failure.within(timeout));
        self.record_attempt(registration, &outcome, acted_on).await;
        outcome
    }

    /// Send a read to `registration` as [`Self::send_request`] does, or read the
    /// answer another registration of the group `answers` belongs to has asked
    /// for.
    ///
    /// The answer counts for `registration` as one it was sent itself, so a
    /// failure is recorded and reported for each registration of the group. The
    /// request runs as long as the most patient of them waits, and one that waits
    /// less gives up on its own.
    pub(crate) async fn send_read(
        &self,
        registration: &ContextSourceRegistration,
        beside: &[&ContextSourceRegistration],
        request: reqwest::RequestBuilder,
        acted_on: ActedOnAnswer,
        answers: Option<&AnswerReader>,
    ) -> Result<SentResponse, TransportFailure> {
        let Some(answers) = answers else {
            return self.send_request(registration, beside, request, acted_on).await;
        };
        let timeout = self.timeout_for(registration);
        let outcome = match request.timeout(answers.longest_timeout()).build() {
            Ok(request) => match time::timeout(timeout, answers.answer_to(&self.client, request)).await {
                Ok(exchanged) => exchanged
                    .map(|sent| SentResponse {
                        body: sent.body.and_then(|body| self.client.answers.for_one_reader(&body)),
                        ..sent
                    })
                    .map_err(|failure| failure.within(timeout)),
                Err(_elapsed) => Err(TransportFailure::TimedOut { after: timeout }),
            },
            Err(error) => Err(ExchangeFailure::from(error).within(timeout)),
        };
        self.record_attempt(registration, &outcome, acted_on).await;
        outcome
    }

    /// Record what a request sent for `registration` ended in on its cooldown
    /// and its health members.
    async fn record_attempt(&self, registration: &ContextSourceRegistration, outcome: &Result<SentResponse, TransportFailure>, acted_on: ActedOnAnswer) {
        let health = match registry_effect(outcome, acted_on) {
            RegistryEffect::Answered(AnswerKind::Succeeded) => {
                self.cooldowns.record_answer(registration, AnswerKind::Succeeded);
                ForwardingOutcome::Succeeded
            }
            RegistryEffect::Answered(AnswerKind::ErrorStatus) => {
                self.cooldowns.record_answer(registration, AnswerKind::ErrorStatus);
                self.cooldowns.record_failure(registration, FailureScope::Registration);
                ForwardingOutcome::Failed
            }
            RegistryEffect::Failed => {
                self.cooldowns.record_failure(registration, FailureScope::Endpoint);
                ForwardingOutcome::Failed
            }
        };
        self.record_health(&registration.id, health).await;
    }

    /// Record one attempt on the registration's health members (clause
    /// 5.2.34) before the response is handed back, so a client reading the
    /// registration right after the forwarded call observes the attempt.
    async fn record_health(&self, registration: &Identifier, outcome: ForwardingOutcome) {
        if let Err(error) = self.routing.record_forwarding_outcome(registration, outcome, Utc::now()).await {
            warn!(%registration, %error, "failed to record the forwarding outcome on the registration");
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        acted_on_answer::ActedOnAnswer,
        answer_refusal::AnswerRefusal,
        cooldown::AnswerKind,
        outcome::TransportFailure,
        source_exchange::{ExchangeFailure, RegistryEffect, SentResponse, registry_effect},
    };
    use andromeda_outbound_http::response_body::ResponseBody;
    use std::{net::TcpListener, time::Duration};

    fn answered(status: reqwest::StatusCode) -> SentResponse {
        SentResponse {
            status,
            warning: None,
            ngsild_warnings: Vec::new(),
            returned_version: None,
            entity_map: None,
            next_page: None,
            partial_page: None,
            body: Ok(ResponseBody::default()),
        }
    }

    #[tokio::test]
    async fn a_refused_connection_cools_down_the_endpoint() {
        let port = TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .expect("a free port")
            .port();
        let timeout = Duration::from_secs(5);
        let refused = reqwest::Client::new()
            .get(format!("http://127.0.0.1:{port}/"))
            .timeout(timeout)
            .send()
            .await
            .expect_err("nothing listens on the released port");
        let outcome: Result<SentResponse, TransportFailure> = Err(ExchangeFailure::from(refused).within(timeout));
        pretty_assertions::assert_eq!(registry_effect(&outcome, ActedOnAnswer::NoErrorAnswer), RegistryEffect::Failed);
    }

    #[test]
    fn a_500_cools_down_only_the_registration() {
        pretty_assertions::assert_eq!(
            registry_effect(&Ok(answered(reqwest::StatusCode::INTERNAL_SERVER_ERROR)), ActedOnAnswer::NoErrorAnswer),
            RegistryEffect::Answered(AnswerKind::ErrorStatus)
        );
    }

    /// The size of an answer follows from what was asked for, so a source whose
    /// answer was not read has answered as its status says.
    #[test]
    fn an_answer_not_read_records_what_its_status_says() {
        for (status, kind) in [
            (reqwest::StatusCode::OK, AnswerKind::Succeeded),
            (reqwest::StatusCode::BAD_GATEWAY, AnswerKind::ErrorStatus),
        ] {
            let unread = SentResponse {
                body: Err(AnswerRefusal::TooLarge { limit: 1 }),
                ..answered(status)
            };
            pretty_assertions::assert_eq!(registry_effect(&Ok(unread), ActedOnAnswer::NoErrorAnswer), RegistryEffect::Answered(kind));
        }
    }

    #[test]
    fn a_404_records_success() {
        pretty_assertions::assert_eq!(
            registry_effect(&Ok(answered(reqwest::StatusCode::NOT_FOUND)), ActedOnAnswer::NoErrorAnswer),
            RegistryEffect::Answered(AnswerKind::Succeeded)
        );
    }

    #[test]
    fn an_already_exists_the_upsert_follows_up_records_success() {
        pretty_assertions::assert_eq!(
            registry_effect(&Ok(answered(reqwest::StatusCode::CONFLICT)), ActedOnAnswer::AlreadyExists),
            RegistryEffect::Answered(AnswerKind::Succeeded)
        );
    }

    #[test]
    fn an_already_exists_to_a_plain_forwarded_create_records_a_failure() {
        pretty_assertions::assert_eq!(
            registry_effect(&Ok(answered(reqwest::StatusCode::CONFLICT)), ActedOnAnswer::NoErrorAnswer),
            RegistryEffect::Answered(AnswerKind::ErrorStatus)
        );
    }

    #[test]
    fn another_error_status_records_a_failure_even_where_already_exists_is_acted_on() {
        pretty_assertions::assert_eq!(
            registry_effect(&Ok(answered(reqwest::StatusCode::INTERNAL_SERVER_ERROR)), ActedOnAnswer::AlreadyExists),
            RegistryEffect::Answered(AnswerKind::ErrorStatus)
        );
    }
}
