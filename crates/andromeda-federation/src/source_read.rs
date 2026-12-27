//! Reads forwarded to one registration: sending the GET or the POST batch
//! query, interpreting the answer (clause 6.3.17) and naming the context it is
//! spelled in, which is where its reader reads it under (clause 4.3.6.6).

use crate::{
    FederationService,
    acted_on_answer::ActedOnAnswer,
    cache::{CacheKey, Cacheability, ForwardedGetCache},
    error::FederationError,
    forwarded_payload::OutgoingBody,
    forwarding_context::{BodyPresence, ForwardingDecision},
    not_found_answer::{MissingResource, NotFoundAnswer},
    outcome::{ForwardGetOutcome, ForwardedResponse, TransportFailure},
    partial_page::PartialPage,
    read_fan_out::ForwardedRead,
    registration_payload::forwarding_decision,
    request::TriggeringRequest,
    request_identity::RequestIdentity,
    shared_answers::AnswerReader,
    silent_registrations::SilentRegistrations,
    source_continuation::SourceContinuation,
    source_exchange::SentResponse,
    source_read_warning::SourceReadWarning,
    transport::ForwardedRequest,
};
use andromeda_http_headers::{
    ngsild_warning::{NgsiLdWarning, WarnCode},
    warn_text::WarnText,
    warning::Warning,
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{query::body::Query, registration::ContextSourceRegistration};
use tracing::{debug, warn};
use typed_builder::TypedBuilder;
use url::Url;

/// One read forwarded to one registration: who is asked, under which inbound
/// context, and how its answer is read back.
#[derive(Clone, Copy, TypedBuilder)]
pub(crate) struct SourceRead<'a> {
    /// The registration being contacted.
    pub(crate) registration: &'a ContextSourceRegistration,
    /// The context the triggering request resolved to.
    pub(crate) inbound: &'a ContextSpec,
    /// The request that triggered the forwarding.
    pub(crate) triggering: TriggeringRequest<'a>,
    /// The `EntityMap` the registration's context source created for this
    /// query, sent back to it in `NGSILD-EntityMap` (clause 5.5.14); none
    /// outside an Entity Map.
    #[builder(default = None)]
    pub(crate) linked_map: Option<&'a Identifier>,
    /// The error answer the read is followed up after, which counts as no
    /// failure of the source.
    #[builder(default = ActedOnAnswer::NoErrorAnswer)]
    pub(crate) acted_on: ActedOnAnswer,
    /// The answers the registration reads together with others whose request
    /// doesn't differ; none for a request of its own.
    #[builder(default = None)]
    pub(crate) answers: Option<&'a AnswerReader>,
    /// The registrations that gave the reading it belongs to no response; none for a
    /// read of its own.
    #[builder(default = None)]
    pub(crate) silent: Option<&'a SilentRegistrations>,
    /// The registrations of the same source the read stands for as well, whose reads would
    /// be the same request.
    #[builder(default = &[])]
    pub(crate) beside: &'a [&'a ContextSourceRegistration],
}

impl FederationService {
    /// Name the context a source's answer is spelled in, which its reader
    /// reads it under: the client's terms are applied when the model the answer
    /// is read into is compacted for the response (clause 4.3.6.6).
    fn name_context(outcome: ForwardGetOutcome, inbound: &ContextSpec, decision: &ForwardingDecision) -> ForwardGetOutcome {
        match outcome {
            ForwardGetOutcome::Success(mut response) => {
                response.naming = Box::new(decision.context.naming(inbound));
                ForwardGetOutcome::Success(response)
            }
            other
            @ (ForwardGetOutcome::NotFound(_) | ForwardGetOutcome::ErrorStatus(_) | ForwardGetOutcome::Transport(_) | ForwardGetOutcome::LoopDetected) => other,
        }
    }

    /// What the source sees of the request `forwarded` sends for `read`; `None`
    /// when none can be built.
    pub(crate) async fn request_identity(&self, read: SourceRead<'_>, forwarded: &ForwardedRead) -> Option<RequestIdentity> {
        let (method, url, body) = match forwarded {
            ForwardedRead::Get(url) => (reqwest::Method::GET, url, None),
            ForwardedRead::PostQuery { url, body } => (reqwest::Method::POST, url, Some(OutgoingBody::Query(body))),
        };
        let url = url.as_ref().ok()?.clone(); // clone: the request that is sent owns the URL too
        let payload = self.payload_for(read.registration, read.inbound, body).await.ok()?;
        let request = self
            .build_request(ForwardedRequest {
                method,
                url,
                payload: &payload,
                registration: read.registration,
                triggering: read.triggering,
                linked_map: read.linked_map,
            })
            .ok()?
            .build()
            .ok()?;
        Some(RequestIdentity::of(&request))
    }

    /// Make a GET request to a context source endpoint, and read its answer
    /// back in the client's terms.
    pub(crate) async fn forward_get(&self, read: SourceRead<'_>, url: Result<Url, FederationError>, cacheability: Cacheability) -> ForwardGetOutcome {
        let SourceRead {
            registration,
            inbound,
            triggering,
            linked_map,
            acted_on,
            answers,
            silent,
            beside,
        } = read;
        if self.registration_loops(registration, triggering.via) {
            return ForwardGetOutcome::LoopDetected;
        }
        let url = match url {
            Ok(url) => url,
            Err(error) => return ForwardGetOutcome::Transport(TransportFailure::unprepared(error)),
        };
        let decision = match forwarding_decision(registration, inbound, BodyPresence::Absent) {
            Ok(decision) => decision,
            Err(error) => return ForwardGetOutcome::Transport(TransportFailure::unprepared(error)),
        };
        let payload = match self.payload_for(registration, inbound, None).await {
            Ok(payload) => payload,
            Err(error) => return ForwardGetOutcome::Transport(TransportFailure::unprepared(error)),
        };
        let cache_duration = match cacheability {
            Cacheability::Cacheable => ForwardedGetCache::duration_of(registration),
            Cacheability::Uncacheable => None,
        };
        // The cache holds the answer as the source wrote it, in the forwarding
        // context the key names; each reuse reads it back in its own client's
        // terms.
        let cache_key = cache_duration.map(|_| CacheKey::new(registration, &url, payload.link_context.as_ref()));
        if let Some(key) = &cache_key
            && let Some(cached) = self.cache.lookup(key)
        {
            let reused = match self.client.answers.for_one_reader(&cached.body) {
                Ok(body) => ForwardGetOutcome::Success(ForwardedResponse { body, ..cached }),
                Err(refusal) => ForwardGetOutcome::Transport(TransportFailure::AnswerRefused(refusal)),
            };
            return FederationService::name_context(reused, inbound, &decision);
        }
        let unanswered = |failure| {
            ForwardGetOutcome::Transport(match silent {
                Some(silent) => silent.failure_of(&registration.id, failure),
                None => failure,
            })
        };
        if silent.is_some_and(|silent| silent.contains(&registration.id)) {
            return ForwardGetOutcome::Transport(TransportFailure::PassedOver);
        }
        let (registration, beside) = match self.cooldowns.contactable(registration, beside) {
            Ok(contactable) => contactable,
            Err(failure) => return unanswered(failure),
        };
        debug!("CS forwarding GET {}", url);

        let answered = url.clone(); // clone: the next-page pointer resolves against the URL the request consumes
        let request = match self.build_request(ForwardedRequest {
            method: reqwest::Method::GET,
            url,
            payload: &payload,
            registration,
            triggering,
            linked_map,
        }) {
            Ok(request) => request,
            Err(error) => return ForwardGetOutcome::Transport(TransportFailure::unprepared(error)),
        };

        let sent = match self.send_read(registration, &beside, request, acted_on, answers).await {
            Ok(sent) => sent,
            Err(failure) => return unanswered(failure),
        };

        let outcome = interpret_read_response(registration, &answered, sent);
        if let ForwardGetOutcome::Success(response) = &outcome
            && let (Some(key), Some(duration)) = (cache_key, cache_duration)
        {
            self.cache.store(key, response, duration);
        }
        FederationService::name_context(outcome, inbound, &decision)
    }

    /// Make a POST batch query (`/entityOperations/query`) to a context source
    /// (clause 6.23), sent when a registration advertises `queryBatch` but not a
    /// direct retrieve/query (clause 4.3.6.1). The batch query is not among the
    /// cacheable GET resources of clause 6.3.17, so no cache is consulted, and its
    /// array answer is read exactly as a forwarded query's (clause 5.7.2.4).
    ///
    /// `body` is the `Query` this broker wrote in the registration's forwarding
    /// context ([`crate::forwarded_names`]), so it is sent as written.
    pub(crate) async fn forward_post_query(&self, read: SourceRead<'_>, url: Result<Url, FederationError>, body: &Query) -> ForwardGetOutcome {
        let SourceRead {
            registration,
            inbound,
            triggering,
            linked_map,
            acted_on,
            answers,
            silent: _,
            beside,
        } = read;
        if self.registration_loops(registration, triggering.via) {
            return ForwardGetOutcome::LoopDetected;
        }
        let url = match url {
            Ok(url) => url,
            Err(error) => return ForwardGetOutcome::Transport(TransportFailure::unprepared(error)),
        };
        let decision = match forwarding_decision(registration, inbound, BodyPresence::Present) {
            Ok(decision) => decision,
            Err(error) => return ForwardGetOutcome::Transport(TransportFailure::unprepared(error)),
        };
        let payload = match self.payload_for(registration, inbound, Some(OutgoingBody::Query(body))).await {
            Ok(payload) => payload,
            Err(error) => return ForwardGetOutcome::Transport(TransportFailure::unprepared(error)),
        };
        let (registration, beside) = match self.cooldowns.contactable(registration, beside) {
            Ok(contactable) => contactable,
            Err(failure) => return ForwardGetOutcome::Transport(failure),
        };
        debug!("CS forwarding POST {}", url);

        let answered = url.clone(); // clone: the next-page pointer resolves against the URL the request consumes
        let request = match self.build_request(ForwardedRequest {
            method: reqwest::Method::POST,
            url,
            payload: &payload,
            registration,
            triggering,
            linked_map,
        }) {
            Ok(request) => request,
            Err(error) => return ForwardGetOutcome::Transport(TransportFailure::unprepared(error)),
        };

        let sent = match self.send_read(registration, &beside, request, acted_on, answers).await {
            Ok(sent) => sent,
            Err(failure) => return ForwardGetOutcome::Transport(failure),
        };
        let outcome = interpret_read_response(registration, &answered, sent);
        FederationService::name_context(outcome, inbound, &decision)
    }
}

/// Read a forwarded read response into its clause 6.3.17 outcome: a 404 that
/// contributes nothing, an error status, a stale/relayed warning set, a body
/// that was not read, or the body its reader parses. The GET and the POST
/// batch-query bindings answer the same way (clause 5.7.2.4), so both interpret
/// their response here. `answered` is the URL the request was sent to, which the
/// source's `next` pointer resolves against (clause 6.3.10).
fn interpret_read_response(registration: &ContextSourceRegistration, answered: &Url, sent: SentResponse) -> ForwardGetOutcome {
    let registration_id = &registration.id;
    if sent.status == reqwest::StatusCode::NOT_FOUND {
        return ForwardGetOutcome::NotFound(NotFoundAnswer {
            missing: MissingResource::of(&sent.body),
            warnings: sent.ngsild_warnings,
        });
    }
    if !sent.status.is_success() {
        return ForwardGetOutcome::ErrorStatus(sent.status.as_u16());
    }
    if let Some(version) = sent.returned_version {
        // Clause 4.3.6.8: the version the source says its payload conforms
        // to is recorded; the payload is read as the entity data it is.
        debug!(registration = %registration_id, %version, "context source answered with its conformant version");
    }
    // Propagate IANA Warning 110 (Response is Stale) from the context source (clause 6.3.17).
    let mut warnings = Vec::new();
    if let Some(Warning { code: 110, text, .. }) = sent.warning {
        warnings.push(NgsiLdWarning::new(WarnCode::ResponseIsStale, WarnText::from_quoted(&text)));
    }
    // Clause 6.3.17 applies along the whole chain: what the source could not
    // reach behind it is as missing from this response as from its own.
    warnings.extend(sent.ngsild_warnings);
    // Clause 6.3.10: a 206 says where the answer was cut short. One that does
    // not say it cannot be combined with the rest of the result, so the
    // client is told the source's part may be incomplete.
    if sent.partial_page.as_ref().is_some_and(PartialPage::is_unranged) {
        warnings.push(SourceReadWarning::UnreadableContentRange { registration: registration_id }.into_warning());
    }

    // The body is read by the answer's own reader, which says why a body that
    // is not what it expects is refused.
    let body = match sent.body {
        Ok(body) => body,
        Err(refusal) => {
            warn!(registration = %registration_id, %refusal, "a context source's answer was not read");
            return ForwardGetOutcome::Transport(TransportFailure::AnswerRefused(refusal));
        }
    };
    ForwardGetOutcome::Success(ForwardedResponse {
        body,
        naming: Box::new(ContextSpec::none()),
        warnings,
        entity_map: sent.entity_map,
        continuation: SourceContinuation::of(sent.next_page.as_ref(), answered, registration.access.endpoint.url()),
        partial_page: sent.partial_page,
    })
}
