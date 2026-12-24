//! Context-source registration update policy (ETSI GS CIM 009 clause 5.9.3).
//!
//! Clause 5.5.8 compares the Fragment against the current content of the
//! registration, so the Fragment is merged into the registration as the write
//! that replaces it holds it. An update of the same registration sent
//! meanwhile waits for this one to end and merges into what it left, so each
//! keeps the members the other wrote.

use crate::{
    RegistrationService,
    context_source_properties::expand_context_source_properties,
    error::RegistrationError,
    geometry::admit_registration_geometries,
    mode_rules::claim_conflict_free,
    registration_body::RegistrationBody,
    resolved_update::apply_fragment,
    store::{held_registration::HeldRegistration, removed_registration::RemovedRegistration},
    validation::{RegistrationShape, context_source_info_of, validate_shape},
};
use andromeda_jsonld::user_context_admission::AdmittedContext;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::notification::{CsrChange, CsrChangeEvent};
use std::{mem::take, sync::Arc};

impl RegistrationService {
    /// Merge an update fragment into an existing registration.
    ///
    /// # Errors
    ///
    /// Returns [`RegistrationError::Validation`] when the fragment nulls a
    /// member clause 5.5.8 does not allow to be removed, writes a
    /// `contextSourceInfo` outside clause 4.3.6.6, or leaves the merged
    /// registration outside Table 5.2.9-1,
    /// [`RegistrationError::GeometryTooLarge`] when a geometry holds more than
    /// the broker accepts, [`RegistrationError::NotFound`] when no unexpired
    /// registration carries `id`, [`RegistrationError::Conflict`] when the
    /// merged footprint overlaps an existing registration or local context
    /// data (clause 5.9.3.4), [`RegistrationError::JsonLd`] when the fragment
    /// cannot be expanded or the `jsonldContext` of the `contextSourceInfo` it
    /// names cannot be retrieved or processed, and
    /// [`RegistrationError::Persistence`] when the store rejects the read or
    /// the write.
    pub async fn update(&self, id: &Identifier, body: RegistrationBody, context: &AdmittedContext) -> Result<(), RegistrationError> {
        // Counted before the fragment is expanded.
        admit_registration_geometries(body.geometries(), self.admission.geometry_limits)?;
        let mut body = body;
        let properties = expand_context_source_properties(self.engine(), take(&mut body.additional_properties), context).await?;
        if let Some(information) = body.information.as_set_mut() {
            self.admission.expand_information(information, context).await?;
        }

        let mut fragment = body.into_update_fragment()?;
        fragment.additional_properties = properties;
        // Nothing is modified, so `modifiedAt` stays and no change is announced (clause 4.8).
        if fragment.is_empty() {
            return self.directory.get(id).await?.map(drop).ok_or_else(|| RegistrationError::not_found(id));
        }
        // A stored `jsonldContext` the fragment leaves in place was admitted
        // when it was written; an update touching nothing else is not refused
        // because that context went away since. One the fragment writes is
        // admitted before the write holds the registration, since admitting it
        // may retrieve it.
        if !fragment.context_source_info.is_absent() {
            let source_info = context_source_info_of(fragment.context_source_info.as_set().map(Vec::as_slice))?;
            self.admission.admit_forwarding_context(&source_info).await?;
        }
        let HeldRegistration {
            registration: before,
            mut write,
        } = self.records.begin_update(id).await?.ok_or_else(|| RegistrationError::not_found(id))?;
        let resolved = apply_fragment(before.clone(), &fragment);
        // Clause 5.9.3.4 evaluates the rules against the registration as it
        // will be after the merge, not against the fragment alone.
        validate_shape(&RegistrationShape {
            mode: resolved.mode,
            information: &resolved.information,
            operations: &resolved.operations,
            context_source_info: resolved.context_source_info.as_deref(),
            expires_at: resolved.expires_at,
        })?;
        claim_conflict_free(write.as_mut(), self.engine(), resolved.mode, &resolved.information, id).await?;
        let written = write.update(id, &resolved).await?.require_applied(id)?;
        if let Some(hook) = self.removal_hook.as_ref().filter(|_| !written.left_behind.is_empty()) {
            Arc::clone(hook)
                .moved(RemovedRegistration {
                    registration: before.clone(), // clone: the announced change names the registration too
                    forwarded: written.left_behind,
                })
                .await;
        }

        self.emit_csr_change(CsrChangeEvent {
            csr_id: id.clone(),
            change: CsrChange::Updated {
                before: Box::new(before),
                written: Box::new(written.registration),
            },
            revision: written.revision,
        })
        .await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        RegistrationChangeSink,
        RegistrationService,
        error::RegistrationError,
        fixed_store::{FixedStore, registration},
        registration_body::RegistrationBody,
        removal_hook::RegistrationRemovalHook,
        service_fixture::{RecordingSink, offline_engine, service_over},
        store::removed_registration::RemovedRegistration,
    };
    use andromeda_json_literal::JsonLiteral;
    use andromeda_jsonld::{
        context_spec::ContextSpec,
        user_context_admission::{AdmittedContext, SubmittedContext, admit_user_context},
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::{
        notification::CsrChange,
        registration::{ContextSourceRegistration, info::RegistrationInfo},
        request_body::RequestBody,
    };
    use andromeda_ngsi_ld_representation::compact_node::context_reading::ContextReading;
    use futures::future::BoxFuture;
    use sonic_rs::{Value, json};
    use std::sync::{Arc, Mutex};

    const REGISTRATION_ID: &str = "urn:ngsi-ld:ContextSourceRegistration:update";

    /// A service over `store`, with remote context fetching disabled so a
    /// remote context can only fail to load.
    fn service(store: &Arc<FixedStore>) -> RegistrationService {
        service_publishing_to(store, None)
    }

    /// A service over `store` publishing its change events to `sink`.
    fn service_publishing_to(store: &Arc<FixedStore>, sink: Option<Arc<dyn RegistrationChangeSink>>) -> RegistrationService {
        service_over(Arc::clone(store), offline_engine(), sink)
    }

    /// `context` as the request handler admits it.
    async fn admitted(service: &RegistrationService, context: ContextSpec) -> AdmittedContext {
        admit_user_context(service.engine(), SubmittedContext::from(context))
            .await
            .expect("the context is admitted")
    }

    fn registration_id() -> Identifier {
        REGISTRATION_ID.parse().expect("valid URI")
    }

    /// The body a request carrying `document` is decoded to.
    fn body_of(document: &Value) -> RegistrationBody {
        RegistrationBody::from_request_text(document.to_string().as_bytes(), ContextReading::keyword_spellings()).expect("a registration body")
    }

    fn baseline_store() -> Arc<FixedStore> {
        Arc::new(FixedStore::new(vec![registration(
            REGISTRATION_ID,
            "inclusive",
            &json!([{"entities": [{"type": "https://example.org/Vehicle"}]}]),
        )]))
    }

    /// Clause 5.9.3 with clause 5.5.7: the short names of an update fragment
    /// expand under the request's context and the expanded IRIs are what the
    /// store is asked to write.
    #[tokio::test]
    async fn shorthand_names_in_the_fragment_expand_under_the_request_context() {
        let store = baseline_store();
        let service = service(&store);
        let context = ContextSpec::from_body(
            JsonLiteral::admit(
                &json!({
                    "Vehicle": "https://example.org/Vehicle",
                    "speed": "https://example.org/speed"
                })
                .to_string(),
            )
            .expect("an admissible literal"),
        );
        let fragment = json!({ "information": [ { "entities": [ { "type": "Vehicle" } ], "propertyNames": ["speed"] } ] });
        let context = admitted(&service, context).await;

        service
            .update(&registration_id(), body_of(&fragment), &context)
            .await
            .expect("the fragment applies");

        let written = store.updated_information();
        pretty_assertions::assert_eq!(written.len(), 1);
        let names: Vec<String> = written[0][0].property_names.iter().flatten().map(ToString::to_string).collect();
        pretty_assertions::assert_eq!(names, vec!["https://example.org/speed".to_string()]);
        let types: Vec<String> = written[0][0]
            .entities
            .iter()
            .flatten()
            .filter_map(|entity| entity.type_.as_type_selection())
            .map(|selection| selection.to_string())
            .collect();
        pretty_assertions::assert_eq!(types, vec!["https://example.org/Vehicle".to_string()]);
    }

    /// A hook that logs the endpoint each registration handed over as moved named,
    /// with the copies left there.
    #[derive(Default)]
    struct MoveLog(Mutex<Vec<(String, Vec<Identifier>)>>);

    impl RegistrationRemovalHook for MoveLog {
        fn removed(self: Arc<Self>, _removed: RemovedRegistration) -> BoxFuture<'static, ()> {
            panic!("an update removes no registration")
        }

        fn moved(self: Arc<Self>, left: RemovedRegistration) -> BoxFuture<'static, ()> {
            let endpoint = left.registration.access.endpoint.to_string();
            self.0.lock().expect("move log").push((endpoint, left.forwarded));
            Box::pin(async {})
        }
    }

    /// Clause 5.9.3 with clause 5.8.1.4: the copies stay at the endpoint the
    /// registration named before, so the hook is handed that one. An update that
    /// keeps the endpoint leaves none behind.
    #[tokio::test]
    async fn an_update_that_names_another_endpoint_hands_the_hook_the_one_before() {
        let copy: Identifier = "urn:ngsi-ld:Subscription:remote".parse().expect("valid URI");
        let stored = registration(REGISTRATION_ID, "inclusive", &json!([{"entities": [{"type": "https://example.org/Vehicle"}]}]));
        let store = Arc::new(FixedStore::new(vec![stored]).forwarding(vec![copy.clone()]));
        let hook = Arc::new(MoveLog::default());
        let service = service(&store).with_removal_hook(Arc::clone(&hook) as Arc<dyn RegistrationRemovalHook>);

        for fragment in [json!({"description": "renamed"}), json!({"endpoint": "https://other.example.org"})] {
            service
                .update(&registration_id(), body_of(&fragment), &AdmittedContext::core_only())
                .await
                .expect("the fragment applies");
        }

        pretty_assertions::assert_eq!(*hook.0.lock().expect("move log"), vec![("https://peer.example.org".to_owned(), vec![copy])]);
    }

    /// The entity type the first selector of `registration` names.
    fn covered_type(registration: &ContextSourceRegistration) -> Option<String> {
        registration
            .coverage
            .information
            .first()
            .and_then(|info| info.entities.as_ref())
            .and_then(|entities| entities.first())
            .and_then(|entity| entity.type_.as_type_selection())
            .map(|selection| selection.to_string())
    }

    /// Clause 5.11.7 notifies each change as it was made, so the update's
    /// event carries the registration it replaced and the one the store
    /// reports it wrote, not one read when the event is evaluated.
    #[tokio::test]
    async fn the_update_event_carries_the_registration_replaced_and_the_one_written() {
        let store = baseline_store();
        let sink = Arc::new(RecordingSink::default());
        let service = service_publishing_to(&store, Some(Arc::clone(&sink) as Arc<dyn RegistrationChangeSink>));
        let fragment = json!({ "information": [ { "entities": [ { "type": "https://example.org/Bus" } ] } ] });
        let context = admitted(&service, ContextSpec::none()).await;

        service
            .update(&registration_id(), body_of(&fragment), &context)
            .await
            .expect("the fragment applies");

        let events = sink.0.lock().expect("event log");
        pretty_assertions::assert_eq!(events.len(), 1);
        let CsrChange::Updated { before, written } = &events[0].change else {
            panic!("an update event, got {:?}", events[0].change);
        };
        pretty_assertions::assert_eq!(covered_type(before), Some("https://example.org/Vehicle".to_owned()));
        pretty_assertions::assert_eq!(covered_type(written), Some("https://example.org/Bus".to_owned()));
    }

    /// Clause 5.5.8 compares the Fragment against the current content of the
    /// registration, so an update merges into the registration its write
    /// holds, which another update may have renamed since a read made before
    /// the write, and keeps that name beside the description it writes.
    #[tokio::test]
    async fn an_update_merges_into_the_registration_its_write_holds() {
        let read_before = registration(REGISTRATION_ID, "inclusive", &json!([{"entities": [{"type": "https://example.org/Vehicle"}]}]));
        let mut renamed = read_before.clone();
        renamed.registration_name = Some("first".parse().expect("a non-empty name"));
        let store = Arc::new(FixedStore::new(vec![read_before]).changed_meanwhile(vec![renamed]));
        let sink = Arc::new(RecordingSink::default());
        let service = service_publishing_to(&store, Some(Arc::clone(&sink) as Arc<dyn RegistrationChangeSink>));
        let context = admitted(&service, ContextSpec::none()).await;

        service
            .update(&registration_id(), body_of(&json!({"description": "second"})), &context)
            .await
            .expect("the fragment applies");

        let events = sink.0.lock().expect("event log");
        let [event] = events.as_slice() else {
            panic!("one change event, got {events:?}");
        };
        let CsrChange::Updated { before, written } = &event.change else {
            panic!("an update event, got {:?}", event.change);
        };
        pretty_assertions::assert_eq!(before.registration_name.as_ref().map(ToString::to_string), Some("first".to_owned()));
        pretty_assertions::assert_eq!(written.registration_name.as_ref().map(ToString::to_string), Some("first".to_owned()));
        pretty_assertions::assert_eq!(written.description.as_ref().map(ToString::to_string), Some("second".to_owned()));
    }

    /// The fragment is expanded before the registration is looked up, so an
    /// unknown identifier under a loadable context is a plain not-found.
    #[tokio::test]
    async fn an_unknown_registration_under_a_loadable_context_is_not_found() {
        let service = service(&Arc::new(FixedStore::new(Vec::new())));
        let fragment = json!({ "information": [ { "entities": [ { "type": "Vehicle" } ], "propertyNames": ["speed"] } ] });

        let context = admitted(&service, ContextSpec::none()).await;
        let error = service
            .update(&registration_id(), body_of(&fragment), &context)
            .await
            .expect_err("the registration is unknown");

        assert!(matches!(error, RegistrationError::NotFound { .. }), "{error:?}");
    }

    /// Clause 5.5.8 acts only for each member of the Fragment, so the empty
    /// Fragment modifies nothing and the store is asked to write nothing.
    #[tokio::test]
    async fn the_empty_fragment_writes_nothing() {
        let store = baseline_store();
        let service = service(&store);
        let context = admitted(&service, ContextSpec::none()).await;

        service
            .update(&registration_id(), body_of(&json!({})), &context)
            .await
            .expect("the empty fragment applies");

        pretty_assertions::assert_eq!(store.updated_information(), Vec::<Vec<RegistrationInfo>>::new());
    }

    #[tokio::test]
    async fn the_empty_fragment_on_an_unknown_registration_is_not_found() {
        let service = service(&Arc::new(FixedStore::new(Vec::new())));
        let context = admitted(&service, ContextSpec::none()).await;

        let error = service
            .update(&registration_id(), body_of(&json!({})), &context)
            .await
            .expect_err("the registration is unknown");

        assert!(matches!(error, RegistrationError::NotFound { .. }), "{error:?}");
    }
}
