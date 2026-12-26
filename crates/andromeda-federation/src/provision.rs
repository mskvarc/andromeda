//! Federated single-entity provision operations (clauses 4.3.6, 5.6, 6.3.17),
//! on the current entity or on its temporal evolution.

use crate::{
    FederationService,
    attribute_coverage::{matching_attributes, narrowed_document},
    error::FederationError,
    forwarded_content::ForwardedContent,
    forwarded_names::ForwardedNames,
    forwarded_write::{PlannedBody, PlannedContent, PlannedWrite},
    forwarding_context::BodyPresence,
    forwarding_url::forwarding_url,
    multi_status_body::MultiStatusBody,
    operation::ProvisionResource,
    outcome::{ForwardedWriteOutcome, ForwardedWriteResult},
    provision_plan::{ProvisionPlan, RegistrationSelection},
    registration_payload::forwarding_decision,
    request::ForwardProvisionRequest,
    term_resolver::TermResolver,
    written_part::WrittenPart,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName};
use andromeda_ngsi_ld_model::registration::{ContextSourceRegistration, forwarding_mode::ForwardingMode};
use andromeda_ngsi_ld_render::version::adapted_payload::AdaptedPayload;
use std::borrow::Cow;
use url::Url;

/// What decides which attributes of one write a registration covers.
#[derive(Clone, Copy)]
struct WriteCoverage<'a> {
    /// The entity types the registrations were matched on.
    entity_types: &'a [EntityTypeName],
    /// The attribute the request path names, by its expanded name.
    expanded_attribute: Option<&'a AttributeName>,
    /// The expanded names of the attributes the content writes.
    requested: &'a [AttributeName],
}

impl FederationService {
    /// Forward a single NGSI-LD provision operation whose local part stores
    /// nothing, a deletion, carrying `content`.
    ///
    /// An operation whose local part stores current Entity data plans with
    /// [`FederationService::plan_provision`], whose fence its local part is
    /// committed under, and runs the plan with
    /// [`FederationService::execute_provision`].
    ///
    /// # Errors
    ///
    /// As [`FederationService::plan_provision`]. A source that rejects the
    /// write does not fail the call: its rejection is reported as one of the
    /// returned [`ForwardedWriteResult`]s.
    pub async fn forward_removal(
        &self,
        target: &ContextTarget,
        request: ForwardProvisionRequest<'_>,
        content: Option<ForwardedContent<'_>>,
    ) -> Result<Vec<ForwardedWriteResult>, FederationError> {
        let plan = self.plan_removal(target, &request).await?;
        self.execute_provision(plan, &request, content).await
    }

    /// Send a planned provision operation whose admitted content is `content`.
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::JsonLd`] when the request's own names cannot
    /// be spelled for a registration. A source that rejects the write does
    /// not fail the call: its rejection is reported as one of the returned
    /// [`ForwardedWriteResult`]s.
    pub async fn execute_provision(
        &self,
        plan: ProvisionPlan,
        request: &ForwardProvisionRequest<'_>,
        content: Option<ForwardedContent<'_>>,
    ) -> Result<Vec<ForwardedWriteResult>, FederationError> {
        let ProvisionPlan { timer, selection, .. } = plan;
        let result = self.send_provision(selection, request, content).await;
        timer.finish_result(&result);
        result
    }

    /// Send `request` to every registration of `selection`.
    async fn send_provision(
        &self,
        selection: RegistrationSelection,
        request: &ForwardProvisionRequest<'_>,
        content: Option<ForwardedContent<'_>>,
    ) -> Result<Vec<ForwardedWriteResult>, FederationError> {
        let RegistrationSelection {
            looped,
            receiving,
            not_advertising,
            entity_types,
            expanded_attribute,
        } = selection;
        if looped.is_empty() && receiving.is_empty() && not_advertising.is_empty() {
            return Ok(Vec::new());
        }
        let resolver = TermResolver::new(&self.engine, request.context);
        let requested = content.as_ref().map_or_default(ForwardedContent::written_attributes);
        // Clauses 4.3.6.3 and 5.6.1.4 and following: a proxied registration
        // owns its attributes whether or not the write can be sent to it, so a
        // looped-back one, and one that does not support the operation, fail
        // the write for them instead of letting them land here.
        let unsent = looped
            .into_iter()
            .map(|csr| (csr, ForwardedWriteOutcome::LoopDetected))
            .chain(not_advertising.into_iter().map(|csr| (csr, ForwardedWriteOutcome::NotAdvertised)));
        let mut settled = unsent
            .map(|(csr, outcome)| {
                let attributes = matching_attributes(&csr, &entity_types, request.entity_id, expanded_attribute.as_ref(), &requested);
                let mode = proxied_mode(&csr);
                ForwardedWriteResult {
                    registration_id: csr.id,
                    mode,
                    outcome,
                    attributes,
                }
            })
            .collect::<Vec<_>>();

        let mut planned: Vec<PlannedWrite<'_>> = Vec::new();
        for csr in receiving {
            let coverage = WriteCoverage {
                entity_types: &entity_types,
                expanded_attribute: expanded_attribute.as_ref(),
                requested: &requested,
            };
            if let Some(write) = self.plan_write(csr, request, content, coverage, &resolver).await {
                planned.push(write);
            }
        }

        settled.extend(self.execute_writes(planned).await);
        Ok(settled)
    }

    /// Plan the one forwarded write to `csr` for `request`, whose admitted
    /// content is `content`, or `None` when the registration covers nothing of
    /// the content once it is narrowed to what the registration declares
    /// (clause 4.3.6.1).
    async fn plan_write<'a>(
        &self,
        csr: ContextSourceRegistration,
        request: &ForwardProvisionRequest<'a>,
        content: Option<ForwardedContent<'a>>,
        coverage: WriteCoverage<'_>,
        resolver: &TermResolver<'_>,
    ) -> Option<PlannedWrite<'a>> {
        let presence = match content {
            Some(_) => BodyPresence::Present,
            None => BodyPresence::Absent,
        };
        let url = self.write_url(&csr, request, presence, resolver).await;

        let attributes = matching_attributes(&csr, coverage.entity_types, request.entity_id, coverage.expanded_attribute, coverage.requested);

        let planned = match content {
            None => None,
            Some(ForwardedContent::Entity(document)) if request.part.attribute().is_none() => Some(PlannedContent::Entity(Box::new(narrowed_document(
                document,
                &csr,
                coverage.entity_types,
                request.entity_id,
            )?))),
            Some(ForwardedContent::Merge(document)) => Some(PlannedContent::Merge(Box::new(narrowed_document(
                document,
                &csr,
                coverage.entity_types,
                request.entity_id,
            )?))),
            // The Scope history follows the evolution to every registration
            // that receives it, as the Scope paths of an entity do.
            Some(ForwardedContent::Evolution { document, scope_history }) => Some(PlannedContent::Evolution {
                document: Box::new(narrowed_document(document, &csr, coverage.entity_types, request.entity_id)?),
                scope_history,
            }),
            // The attribute a request path names is written alone (clauses 5.6.4, 5.6.14 and 5.6.19).
            Some(ForwardedContent::Entity(document)) => Some(PlannedContent::Entity(Box::new(Cow::Borrowed(document)))),
            Some(ForwardedContent::Attribute { name, instance, write }) => Some(PlannedContent::Attribute { name, instance, write }),
        };
        // A temporal body's attribute arrays are the clause 4.5.7 sequences of
        // instances in time, which the clause 4.3.6.8 fallback reads apart
        // from an entity's sets of instances.
        let element = match request.resource {
            ProvisionResource::Entities => AdaptedPayload::Entity,
            ProvisionResource::TemporalEntities => AdaptedPayload::TemporalEvolution,
        };
        Some(PlannedWrite {
            registration: csr,
            beside: Vec::new(),
            url,
            method: request.method.clone(),
            body: planned.map(|content| PlannedBody { content, element }),
            attributes,
            context: request.context,
            triggering: request.triggering,
            // A single-entity provision runs under no Entity Map.
            linked_map: None,
            multi_status: MultiStatusBody::of(request.operation),
        })
    }

    /// The URL one forwarded write to `csr` is sent to, with the attribute its
    /// path names and every name-bearing query parameter spelled in the
    /// registration's forwarding context (clause 4.3.6.6), or the failure to
    /// prepare it, which the write then reports as its own.
    async fn write_url(
        &self,
        csr: &ContextSourceRegistration,
        request: &ForwardProvisionRequest<'_>,
        presence: BodyPresence,
        resolver: &TermResolver<'_>,
    ) -> Result<Url, FederationError> {
        let decision = forwarding_decision(csr, request.context, presence)?;
        let naming = decision.context.naming(request.context);
        let names = ForwardedNames::prepare(&self.engine, resolver, &naming, decision.context.rewording()).await?;
        let spelled_attribute = match request.part.attribute() {
            Some(attribute) => Some(names.attr(attribute).await?),
            None => None,
        };
        // A POST below the bare resource creates (clauses 6.4.3.1 and
        // 6.18.3.1); every other write addresses the entity itself, and the
        // attribute segment of its path is spelled for the source.
        let mut path = request.resource.segments().to_vec();
        if !(request.method == reqwest::Method::POST && matches!(request.part, WrittenPart::Whole)) {
            path.push(request.entity_id.as_str());
            path.extend(request.part.segments(spelled_attribute.as_ref()));
        }
        let query_string = match request.query_string {
            Some(raw) => Some(names.query_string(raw).await?),
            None => None,
        };
        forwarding_url(csr.access.endpoint.url(), &path, query_string.as_deref())
    }
}

/// Whether a registration is proxied (clause 4.3.6.3): its data is held
/// outside this broker, so the attributes it covers never stay local.
pub(crate) const fn is_proxied(csr: &ContextSourceRegistration) -> bool {
    matches!(csr.access.mode, Some(ForwardingMode::Exclusive | ForwardingMode::Redirect))
}

/// The mode of a proxied registration; inclusive is the clause 5.2.9 default
/// and never proxied, so it is only reached for a registration `is_proxied`
/// already accepted.
pub(crate) fn proxied_mode(csr: &ContextSourceRegistration) -> ForwardingMode {
    csr.access.mode.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use crate::{
        FederationService,
        fixed_registration_store::offline_service,
        forwarded_content::ForwardedContent,
        operation::{ForwardingOperation, ProvisionResource},
        outcome::{ForwardedWriteOutcome, ForwardedWriteResult},
        provision::WriteCoverage,
        request::{ForwardProvisionRequest, TriggeringRequest},
        term_resolver::TermResolver,
        written_part::WrittenPart,
    };
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_http_headers::{received_protocol::ReceivedProtocol, via::Via};
    use andromeda_jsonld::context_spec::ContextSpec;
    use andromeda_ngsi_ld_entity::document::{EntityDocument, attribute_member::AttributeMember, instance_document::InstanceDocument};
    use andromeda_ngsi_ld_lexicon::{
        attribute_name::AttributeName,
        context_source_pseudonym::ContextSourcePseudonym,
        entity_type_name::EntityTypeName,
        identifier::Identifier,
    };
    use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
    use indexmap::IndexMap;
    use sonic_rs::json;

    const SPEED: &str = "https://example.org/speed";

    const ENTITY_ID: &str = "urn:ngsi-ld:Vehicle:1";

    /// An exclusive registration covering the fixture entity that advertises
    /// no write, so the forwarding answers it without contacting it.
    fn exclusive_registration_advertising_no_write() -> ContextSourceRegistration {
        sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:csr:exclusive",
            "type": "ContextSourceRegistration",
            "endpoint": "https://peer.example.org",
            "mode": "exclusive",
            "information": [{"entities": [{"id": ENTITY_ID, "type": "https://example.org/Vehicle"}]}],
            "operations": ["retrieveEntity"],
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("valid registration")
    }

    /// The admitted document of a Vehicle carrying one `speed` instance.
    fn vehicle_document() -> EntityDocument {
        let speed: AttributeName = SPEED.parse().expect("an attribute name");
        EntityDocument::new(
            Some(ENTITY_ID.parse().expect("valid identifier")),
            Vec::new(),
            None,
            None,
            IndexMap::from([(speed, AttributeMember::Instances(vec![InstanceDocument::builder().build()]))]),
        )
    }

    /// A redirect registration covering the fixture entity that advertises
    /// Create Entity.
    fn redirect_registration_advertising_create() -> ContextSourceRegistration {
        sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:csr:redirect",
            "type": "ContextSourceRegistration",
            "endpoint": "https://peer.example.org",
            "mode": "redirect",
            "information": [{"entities": [{"id": ENTITY_ID, "type": "https://example.org/Vehicle"}]}],
            "operations": ["createEntity"],
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("valid registration")
    }

    /// A `Via` chain naming the offline service itself, as a request this
    /// broker forwarded carries when it comes back.
    fn looped_back_via() -> Via {
        Via::with_entry(
            ReceivedProtocol::new("1.1").expect("a valid protocol"),
            ContextSourcePseudonym::new("andromeda-test").expect("a valid alias"),
        )
    }

    /// Forward a create of the fixture entity whose admitted content is
    /// `document`, triggered by a request carrying `via`.
    async fn forward_create(service: &FederationService, document: &EntityDocument, via: Option<&Via>) -> Vec<ForwardedWriteResult> {
        let entity_id: Identifier = ENTITY_ID.parse().expect("valid identifier");
        let context = ContextSpec::none();
        let request = ForwardProvisionRequest {
            resource: ProvisionResource::Entities,
            entity_id: &entity_id,
            entity_type_selector: None,
            part: WrittenPart::Whole,
            dataset: None,
            method: reqwest::Method::POST,
            context: &context,
            operation: ForwardingOperation::CreateEntity,
            query_string: None,
            triggering: TriggeringRequest { via, headers: None },
        };
        let plan = service.plan_provision(&ContextTarget::Live, &request).await.expect("the plan is made");
        service
            .execute_provision(plan, &request, Some(ForwardedContent::Entity(document)))
            .await
            .expect("the forwarding completes")
    }

    /// Clause 5.12: a write no registration matches is not forwarded.
    #[tokio::test]
    async fn a_write_no_registration_matches_is_not_forwarded() {
        let results = forward_create(&offline_service(Vec::new()), &vehicle_document(), None).await;
        assert!(results.is_empty(), "{:?}", results.iter().map(|result| &result.outcome).collect::<Vec<_>>());
    }

    /// Clauses 5.6.1.4 and following: a proxied registration that advertises
    /// no write still claims the attributes the content writes, by their
    /// expanded names.
    #[tokio::test]
    async fn a_matched_registration_claims_the_expanded_names_of_the_content() {
        let results = forward_create(&offline_service(vec![exclusive_registration_advertising_no_write()]), &vehicle_document(), None).await;
        let [result] = results.as_slice() else {
            panic!("exactly the one registration answers: {}", results.len());
        };
        assert!(matches!(result.outcome, ForwardedWriteOutcome::NotAdvertised), "{:?}", result.outcome);
        pretty_assertions::assert_eq!(result.proxied_attrs(), [SPEED.parse::<AttributeName>().expect("an attribute name")]);
    }

    /// Clauses 4.3.6.3 and 6.3.17: a create that looped back is not sent to a
    /// redirect registration, which still claims every attribute it covers,
    /// so none of them is created here.
    #[tokio::test]
    async fn a_looped_back_create_leaves_a_redirect_registration_every_attribute_it_covers() {
        let via = looped_back_via();
        let results = forward_create(
            &offline_service(vec![redirect_registration_advertising_create()]),
            &vehicle_document(),
            Some(&via),
        )
        .await;
        let [result] = results.as_slice() else {
            panic!("exactly the one registration answers: {}", results.len());
        };
        assert!(matches!(result.outcome, ForwardedWriteOutcome::LoopDetected), "{:?}", result.outcome);
        pretty_assertions::assert_eq!(result.proxied_attrs(), [SPEED.parse::<AttributeName>().expect("an attribute name")]);
    }

    /// Clause 4.3.6.1: an inclusive registration is sent the attributes it
    /// covers, and the planned write names them for the operation's answer.
    #[tokio::test]
    async fn an_inclusive_registration_is_planned_with_the_attributes_it_covers() {
        let service = offline_service(Vec::new());
        let registration: ContextSourceRegistration = sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:csr:inclusive",
            "type": "ContextSourceRegistration",
            "endpoint": "https://peer.example.org",
            "information": [{"entities": [{"id": ENTITY_ID, "type": "https://example.org/Vehicle"}]}],
            "operations": ["createEntity"],
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("valid registration");
        let entity_id: Identifier = ENTITY_ID.parse().expect("valid identifier");
        let context = ContextSpec::none();
        let request = ForwardProvisionRequest {
            resource: ProvisionResource::Entities,
            entity_id: &entity_id,
            entity_type_selector: None,
            part: WrittenPart::Whole,
            dataset: None,
            method: reqwest::Method::POST,
            context: &context,
            operation: ForwardingOperation::CreateEntity,
            query_string: None,
            triggering: TriggeringRequest { via: None, headers: None },
        };
        let document = vehicle_document();
        let written = ForwardedContent::Entity(&document);
        let requested = written.written_attributes();
        let entity_types = ["https://example.org/Vehicle".parse::<EntityTypeName>().expect("valid type name")];
        let coverage = WriteCoverage {
            entity_types: &entity_types,
            expanded_attribute: None,
            requested: &requested,
        };
        let resolver = TermResolver::new(&service.engine, &context);

        let planned = service
            .plan_write(registration, &request, Some(written), coverage, &resolver)
            .await
            .expect("the registration covers the content");

        pretty_assertions::assert_eq!(planned.attributes, [SPEED.parse::<AttributeName>().expect("an attribute name")]);
    }
}
