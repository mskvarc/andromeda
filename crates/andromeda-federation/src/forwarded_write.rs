//! Sending forwarded writes (POST/PUT/PATCH/DELETE) to context sources and
//! classifying their answers (clauses 4.3.6, 6.3.17).
//!
//! The single-entity provision, the batch operations and the purge each plan
//! their writes; every one of them is sent from here, with its body written in
//! the registration's forwarding context (clause 4.3.6.6).

use crate::{
    FederationService,
    acted_on_answer::ActedOnAnswer,
    error::FederationError,
    forwarded_content::{AttributeWrite, ForwardedContent},
    forwarded_payload::{ItemBody, ItemReading, OutgoingBody, build_identifiers_payload},
    forwarding_context::BodyPresence,
    multi_status_body::MultiStatusBody,
    outcome::{ForwardedWriteOutcome, ForwardedWriteResult, TransportFailure},
    registration_payload::forwarding_decision,
    request::TriggeringRequest,
    transport::ForwardedRequest,
    write_answer::{with_batch_result, with_full_update_result_names},
};
use andromeda_fan_out::bounded::fan_out_unordered;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_entity::document::{EntityDocument, instance_document::InstanceDocument};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_ngsi_ld_render::version::adapted_payload::AdaptedPayload;
use futures::StreamExt;
use std::borrow::Cow;
use tracing::{debug, warn};
use url::Url;

/// One write to forward to one registration, decided before it is sent.
pub(crate) struct PlannedWrite<'a> {
    /// The registration to contact.
    pub(crate) registration: ContextSourceRegistration,
    /// The other registrations of the same source it carries out a part of.
    pub(crate) beside: Vec<&'a ContextSourceRegistration>,
    /// The forwarded URL.
    pub(crate) url: Result<Url, FederationError>,
    /// The HTTP method.
    pub(crate) method: reqwest::Method,
    /// The body narrowed to what the registration covers.
    pub(crate) body: Option<PlannedBody<'a>>,
    /// The attributes of the write the registration covers, by their expanded
    /// names.
    pub(crate) attributes: Vec<AttributeName>,
    /// The context of the triggering request.
    pub(crate) context: &'a ContextSpec,
    /// The triggering request.
    pub(crate) triggering: TriggeringRequest<'a>,
    /// The `NGSILD-EntityMap` this forwarded write carries: the map the source
    /// is linked to under the Entity Map in use (clause 5.5.14), or `None` when
    /// the write runs under no map.
    pub(crate) linked_map: Option<Identifier>,
    /// How the body of a 207 answer to the write is read.
    pub(crate) multi_status: MultiStatusBody,
}

/// The body of one planned write.
pub(crate) struct PlannedBody<'a> {
    /// The admitted content, narrowed to what the registration covers.
    pub(crate) content: PlannedContent<'a>,
    /// Which NGSI-LD Element the content's Entity data is, which decides how
    /// the clause 4.3.6.8 fallback reads it.
    pub(crate) element: AdaptedPayload,
}

/// The admitted content of one planned write: borrowed as admitted when the
/// registration covers all of it, its own narrowed copy otherwise.
pub(crate) enum PlannedContent<'a> {
    /// An entity or an entity-shaped fragment, boxed because it is the widest
    /// member of a planned write.
    Entity(Box<Cow<'a, EntityDocument>>),
    /// The fragment of a Merge Entity, narrowed as an entity is.
    Merge(Box<Cow<'a, EntityDocument>>),
    /// A Temporal Evolution with a reified Scope: the narrowed instances, and
    /// the Scope history, which narrowing leaves whole.
    Evolution {
        /// The instances, narrowed to what the registration covers.
        document: Box<Cow<'a, EntityDocument>>,
        /// The reified Scope instances.
        scope_history: &'a EntityDocument,
    },
    /// The one attribute instance a request path names.
    Attribute {
        /// The attribute's expanded name.
        name: &'a AttributeName,
        /// The admitted instance.
        instance: &'a InstanceDocument,
        /// What the instance writes of the attribute.
        write: AttributeWrite,
    },
}

impl PlannedContent<'_> {
    /// The content as the forwarding reads it.
    fn forwarded(&self) -> ForwardedContent<'_> {
        match self {
            PlannedContent::Entity(document) => ForwardedContent::Entity(document),
            PlannedContent::Merge(document) => ForwardedContent::Merge(document),
            PlannedContent::Evolution { document, scope_history } => ForwardedContent::Evolution { document, scope_history },
            PlannedContent::Attribute { name, instance, write } => ForwardedContent::Attribute { name, instance, write: *write },
        }
    }
}

/// What one forwarded write carries, and the context each part of it was
/// submitted under.
pub(crate) enum WritePayload<'a> {
    /// A body-less write (a DELETE), triggered under `context`.
    Empty(&'a ContextSpec),
    /// One admitted content, already narrowed to what the registration
    /// covers, submitted under `context`.
    Document {
        /// The admitted content.
        content: ForwardedContent<'a>,
        /// Which NGSI-LD Element its Entity data is.
        element: AdaptedPayload,
        /// The context it was submitted under.
        context: &'a ContextSpec,
    },
    /// A batch array whose entities each carry the context they were
    /// submitted under, its attributes written as `reading` says.
    Items {
        /// The entities of the array.
        items: Vec<ItemBody<'a>>,
        /// How their attributes are written.
        reading: ItemReading,
    },
    /// The bare Entity IDs of a batch deletion (clause 5.6.10.3), which name
    /// no term and so are read under no context.
    Identifiers(&'a [Identifier]),
}

/// One forwarded write request, as [`FederationService::forward_write`] sends it.
///
/// The fields are what the transport needs to build and classify one request;
/// they travel as a struct rather than a long argument list.
pub(crate) struct ForwardWrite<'a> {
    /// The registration being contacted.
    pub(crate) registration: &'a ContextSourceRegistration,
    /// The other registrations of the same source the write carries out a part of.
    pub(crate) beside: &'a [&'a ContextSourceRegistration],
    /// The forwarded URL, or the failure that stops it being built.
    pub(crate) url: Result<Url, FederationError>,
    /// The HTTP method.
    pub(crate) method: reqwest::Method,
    /// What the request carries.
    pub(crate) payload: WritePayload<'a>,
    /// The request that triggered the forwarding.
    pub(crate) triggering: TriggeringRequest<'a>,
    /// The `NGSILD-EntityMap` the forwarded request carries (clause 5.5.14).
    pub(crate) linked_map: Option<&'a Identifier>,
    /// The error answer the operation follows up instead of counting it a
    /// failure of the source.
    pub(crate) acted_on: ActedOnAnswer,
    /// How the body of a 207 answer is read; a batch array is always answered
    /// in entity identifiers, kept as the source wrote them.
    pub(crate) multi_status: MultiStatusBody,
}

impl FederationService {
    /// Send every planned write, at most `csr_concurrency` at a time.
    pub(crate) async fn execute_writes(&self, planned: Vec<PlannedWrite<'_>>) -> Vec<ForwardedWriteResult> {
        fan_out_unordered(planned, self.csr_concurrency.get(), |write| self.execute_write(write))
            .collect()
            .await
    }

    /// Send one planned write and classify what came back.
    pub(crate) async fn execute_write(&self, write: PlannedWrite<'_>) -> ForwardedWriteResult {
        let PlannedWrite {
            registration,
            beside,
            url,
            method,
            body,
            attributes,
            context,
            triggering,
            linked_map,
            multi_status,
        } = write;
        let mode = registration.access.mode.unwrap_or_default();
        let payload = match &body {
            Some(PlannedBody { content, element }) => WritePayload::Document {
                content: content.forwarded(),
                element: *element,
                context,
            },
            None => WritePayload::Empty(context),
        };
        let outcome = self
            .forward_write(ForwardWrite {
                registration: &registration,
                beside: &beside,
                url,
                method,
                payload,
                triggering,
                linked_map: linked_map.as_ref(),
                acted_on: ActedOnAnswer::NoErrorAnswer,
                multi_status,
            })
            .await;
        if let ForwardedWriteOutcome::Transport(failure) = &outcome {
            warn!("Failed to forward to context source {}: {}", registration.id, failure);
        }
        ForwardedWriteResult {
            registration_id: registration.id,
            mode,
            outcome,
            attributes,
        }
    }

    /// Make a write request (POST/PUT/PATCH/DELETE) to a context source endpoint.
    pub(crate) async fn forward_write(&self, write: ForwardWrite<'_>) -> ForwardedWriteOutcome {
        let ForwardWrite {
            registration,
            beside,
            url,
            method,
            payload,
            triggering,
            linked_map,
            acted_on,
            multi_status,
        } = write;
        if self.registration_loops(registration, triggering.via) {
            return ForwardedWriteOutcome::LoopDetected;
        }
        let unreachable = |error: FederationError| ForwardedWriteOutcome::Transport(TransportFailure::unprepared(error));
        let url = match url {
            Ok(url) => url,
            Err(error) => return unreachable(error),
        };
        if let Some(failure) = self.cooldowns.holding_back_any(registration, beside) {
            return ForwardedWriteOutcome::Transport(failure);
        }
        debug!("CS forwarding {} {}", method, url);
        // An attribute write answers a partial success with an `UpdateResult`
        // whose names are spelled in the context the request was written in;
        // every other write answers with entity identifiers alone.
        let (payload, naming) = match payload {
            WritePayload::Empty(context) => (
                self.payload_for(registration, context, None).await,
                update_result_naming(multi_status, registration, context, BodyPresence::Absent),
            ),
            WritePayload::Document { content, element, context } => (
                self.payload_for(registration, context, Some(outgoing_body(content, element))).await,
                update_result_naming(multi_status, registration, context, BodyPresence::Present),
            ),
            WritePayload::Items { items, reading } => (self.payload_for_items(registration, items, reading).await, Ok(None)),
            WritePayload::Identifiers(ids) => (build_identifiers_payload(ids), Ok(None)),
        };
        let (payload, naming) = match (payload, naming) {
            (Ok(payload), Ok(naming)) => (payload, naming),
            (Err(error), _) | (_, Err(error)) => return unreachable(error),
        };
        let request = match self.build_request(ForwardedRequest {
            method,
            url,
            payload: &payload,
            registration,
            triggering,
            linked_map,
        }) {
            Ok(request) => request,
            Err(error) => return unreachable(error),
        };

        let sent = match self.send_request(registration, beside, request, acted_on).await {
            Ok(sent) => sent,
            Err(failure) => return ForwardedWriteOutcome::Transport(failure),
        };

        let outcome = ForwardedWriteOutcome::of_sent(&registration.id, &sent);
        match (naming, multi_status) {
            (Some(naming), _) => with_full_update_result_names(&self.engine, &naming, outcome).await,
            (None, MultiStatusBody::BatchResult) => with_batch_result(outcome),
            (None, MultiStatusBody::UpdateResult | MultiStatusBody::AsWritten) => outcome,
        }
    }
}

/// The body `content` of an `element` payload is forwarded as.
const fn outgoing_body(content: ForwardedContent<'_>, element: AdaptedPayload) -> OutgoingBody<'_> {
    match content {
        ForwardedContent::Entity(document) => OutgoingBody::Entity { document, element },
        ForwardedContent::Merge(document) => OutgoingBody::Merge { document },
        ForwardedContent::Evolution { document, scope_history } => OutgoingBody::Evolution {
            document,
            scope_history,
            element,
        },
        ForwardedContent::Attribute { name, instance, write } => OutgoingBody::Attribute { name, instance, write },
    }
}

/// The context the names of a 207 `UpdateResult` answering a write to
/// `registration` are spelled in, or `None` when the write's 207 carries no
/// `UpdateResult`.
fn update_result_naming(
    multi_status: MultiStatusBody,
    registration: &ContextSourceRegistration,
    inbound: &ContextSpec,
    presence: BodyPresence,
) -> Result<Option<ContextSpec>, FederationError> {
    match multi_status {
        MultiStatusBody::UpdateResult => Ok(Some(forwarding_decision(registration, inbound, presence)?.context.naming(inbound))),
        MultiStatusBody::BatchResult | MultiStatusBody::AsWritten => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use crate::{forwarded_write::update_result_naming, forwarding_context::BodyPresence, multi_status_body::MultiStatusBody};
    use andromeda_jsonld::context_spec::ContextSpec;
    use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
    use sonic_rs::json;

    fn registration() -> ContextSourceRegistration {
        sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:csr:1",
            "type": "ContextSourceRegistration",
            "endpoint": "https://peer.example.org",
            "information": [{"entities": [{"type": "https://example.org/Vehicle"}]}],
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("valid registration")
    }

    /// Clause 6.3.6: only the 207 of an attribute write is an `UpdateResult`
    /// whose names are read back in the forwarding context; an entity-level
    /// write's 207 is kept as the source wrote it.
    #[test]
    fn only_a_write_answering_an_update_result_reads_its_names_back() {
        let inbound = ContextSpec::none();
        let read = update_result_naming(MultiStatusBody::UpdateResult, &registration(), &inbound, BodyPresence::Present).expect("a forwarding decision");
        assert!(read.is_some());
        let kept = update_result_naming(MultiStatusBody::AsWritten, &registration(), &inbound, BodyPresence::Present).expect("no decision needed");
        assert!(kept.is_none());
    }
}
