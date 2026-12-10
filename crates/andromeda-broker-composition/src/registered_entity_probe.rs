//! The entity store answering registration policy's admission questions
//! (clauses 5.9.2.4 and 5.9.3.4).
//!
//! Registration policy asks whether this broker already holds context data a
//! proxied registration claims; the entity crate owns the reads that answer it.
//! Neither crate may name the other for this, so the adapter lives here, beside
//! the other cross-service joins the runtime composes.
//!
//! Both questions are identifier-only store queries narrowed by `attrs`
//! (clause 5.7.2: an entity holding at least one of the attributes), so no
//! entity payload is read to answer them.

use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::{error::EntityError, port::query::EntityQueryStore};
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine, term_expansion::ContextualExpander};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::entity_info::EntityInfo;
use andromeda_ngsi_ld_query::{
    entity::compiled::CompiledEntityQuery,
    entity_constraint::EntityConstraint,
    entity_selection::EntitySelection,
    name_stage::Expanded,
    page_window::PageWindow,
    type_selection::expansion::expand_type_selection,
};
use andromeda_registration::{
    entity_probe::{EntityPresence, RegisteredEntityProbe},
    error::RegistrationError,
    registration_invariant::RegistrationInvariant,
};
use futures::future::BoxFuture;
use iri_rs::IriBuf;
use std::sync::Arc;

/// Answers registration admission questions from the tenant's entity store.
pub(crate) struct EntityStoreRegistrationProbe {
    /// Runs compiled identifier queries.
    query: Arc<dyn EntityQueryStore>,
    /// Compiles a registration's type selection, whose leaves are already
    /// expanded IRIs, into the query form.
    engine: JsonLdEngine,
    /// Tenant live branch registration admission inspects.
    live_target: ContextTarget,
}

impl EntityStoreRegistrationProbe {
    /// Create a probe over the tenant's entity query store.
    pub(crate) const fn new(query: Arc<dyn EntityQueryStore>, engine: JsonLdEngine, live_target: ContextTarget) -> EntityStoreRegistrationProbe {
        EntityStoreRegistrationProbe { query, engine, live_target }
    }

    /// Compile one registration selector into the query form.
    ///
    /// Registration `information` is expanded before policy sees it (clause
    /// 5.5.7), so the selector's type leaves are absolute IRIs; expanding them
    /// against the core context leaves them unchanged and yields the typed
    /// expression the store evaluates.
    async fn compile_selector(&self, selector: &EntityInfo) -> Result<EntityConstraint<Expanded>, RegistrationError> {
        let prepared = self.engine.prepare_term_context(&ContextSpec::core_only());
        let written = selector.type_.as_type_selection().ok_or(RegistrationInvariant::EntityInfoWithoutType)?;
        let type_expr = expand_type_selection(&written, &ContextualExpander::new(&self.engine, &prepared)).await?;
        Ok(EntityConstraint::builder()
            .ids(selector.id.iter().cloned().collect())
            .id_pattern(selector.id_pattern.clone())
            .type_selection(Some(type_expr))
            .build())
    }

    /// Whether the store holds an entity one of `selectors` admits (every
    /// entity when there is none) that has at least one of `attributes`
    /// (every entity when there is none).
    async fn presence(&self, selectors: Vec<EntityConstraint<Expanded>>, attributes: &[AttributeName]) -> Result<EntityPresence, RegistrationError> {
        let attrs = attributes
            .iter()
            .map(|name| IriBuf::new(name.to_string()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(RegistrationInvariant::EntityProbeAttributeIri)?;
        let compiled = CompiledEntityQuery::builder()
            .selection(EntitySelection::builder().selectors(selectors).attrs(attrs).build())
            .build();
        // One identifier answers whether any entity is present.
        let ids = self
            .query
            .query_ids(&self.live_target, &compiled, &PageWindow::offset(1, 0))
            .await
            .map_err(|error| probe_error(&error))?;
        Ok(if ids.is_empty() { EntityPresence::Absent } else { EntityPresence::Present })
    }
}

/// Classify an entity-store failure at the registration policy boundary:
/// backpressure and a store fault keep their categories, and any other entity
/// failure is recorded and reported as the admission check it broke.
fn probe_error(error: &EntityError) -> RegistrationError {
    match error {
        EntityError::StoreSaturated | EntityError::TransactionContended => RegistrationError::StoreSaturated,
        EntityError::StoreUnavailable => RegistrationError::StoreUnavailable,
        EntityError::Persistence(failure) => RegistrationError::from(*failure),
        other @ (EntityError::Validation(_)
        | EntityError::NotFound { .. }
        | EntityError::TypeNotFound { .. }
        | EntityError::AttributeNotFound { .. }
        | EntityError::MemberNotFound(_)
        | EntityError::AlreadyExists { .. }
        | EntityError::Contention { .. }
        | EntityError::PayloadBudget(_)
        | EntityError::AttributeNesting(_)
        | EntityError::JsonLd(_)
        | EntityError::Query(_)
        | EntityError::Request(_)
        | EntityError::Representation(_)
        | EntityError::Commit(_)
        | EntityError::Internal(_)) => {
            tracing::error!(error = %other, "the entity store could not answer a registration admission check");
            RegistrationInvariant::EntityProbe.into()
        }
    }
}

impl RegisteredEntityProbe for EntityStoreRegistrationProbe {
    fn holds_any_attribute<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        entity_id: &'life1 Identifier,
        attributes: &'life2 [AttributeName],
    ) -> BoxFuture<'async_trait, Result<EntityPresence, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            // No attribute named means none is held; an empty `attrs` would
            // instead select the entity whatever it holds.
            if attributes.is_empty() {
                return Ok(EntityPresence::Absent);
            }
            let selector = EntityConstraint::builder()
                .ids(vec![entity_id.clone()])
                .id_pattern(None)
                .type_selection(None)
                .build();
            self.presence(vec![selector], attributes).await
        })
    }

    fn any_entity_matching<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        selector: Option<&'life1 EntityInfo>,
        attributes: &'life2 [AttributeName],
    ) -> BoxFuture<'async_trait, Result<EntityPresence, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            let selectors = match selector {
                Some(selector) => vec![self.compile_selector(selector).await?],
                None => Vec::new(),
            };
            self.presence(selectors, attributes).await
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::registered_entity_probe::EntityStoreRegistrationProbe;
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_entity::{
        error::EntityError,
        port::{
            page_heads::{EntryStream, PageHead, PageHeads},
            query::{EntityQueryStore, PageRead},
        },
    };
    use andromeda_jsonld::engine::processor::JsonLdEngine;
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
    use andromeda_ngsi_ld_query::{
        count_policy::CountPolicy,
        entity::compiled::CompiledEntityQuery,
        page_window::PageWindow,
        projection::instance_system_times::InstanceSystemTimes,
    };
    use andromeda_registration::entity_probe::{EntityPresence, RegisteredEntityProbe};
    use futures::future::BoxFuture;
    use iri_rs::IriBuf;
    use std::sync::{Arc, Mutex};

    const SPEED: &str = "https://example.org/speed";
    const BRAND: &str = "https://example.org/brand";

    /// A store holding one entity with the attributes it names, answering an
    /// identifier query as the PostgreSQL store does: the entities a selector
    /// admits that hold one of the `attrs`. It records every query it is
    /// asked, and refuses to read a payload.
    struct AttributeIndex {
        entity: Identifier,
        attributes: Vec<IriBuf>,
        asked: Mutex<Vec<(CompiledEntityQuery, PageWindow)>>,
    }

    impl EntityQueryStore for AttributeIndex {
        fn query_heads<'life0, 'life1, 'life2, 'life3, 'async_trait>(
            &'life0 self,
            _target: &'life1 ContextTarget,
            _compiled: &'life2 CompiledEntityQuery,
            _window: &'life3 PageWindow,
            _count: CountPolicy,
        ) -> BoxFuture<'async_trait, Result<PageHeads, EntityError>>
        where
            'life0: 'async_trait,
            'life1: 'async_trait,
            'life2: 'async_trait,
            'life3: 'async_trait,
            Self: 'async_trait,
        {
            panic!("an admission check reads no entity page")
        }

        fn entities_of_heads<'life0, 'life1, 'life2, 'life3, 'async_trait>(
            &'life0 self,
            _target: &'life1 ContextTarget,
            _compiled: &'life2 CompiledEntityQuery,
            _heads: &'life3 [PageHead],
            _instance_times: InstanceSystemTimes,
        ) -> BoxFuture<'async_trait, Result<EntryStream, EntityError>>
        where
            'life0: 'async_trait,
            'life1: 'async_trait,
            'life2: 'async_trait,
            'life3: 'async_trait,
            Self: 'async_trait,
        {
            panic!("an admission check reads no entity payload")
        }

        fn query_page<'life0, 'life1, 'life2, 'life3, 'async_trait>(
            &'life0 self,
            target: &'life1 ContextTarget,
            compiled: &'life2 CompiledEntityQuery,
            window: &'life3 PageWindow,
            count: CountPolicy,
            instance_times: InstanceSystemTimes,
        ) -> BoxFuture<'async_trait, Result<PageRead, EntityError>>
        where
            'life0: 'async_trait,
            'life1: 'async_trait,
            'life2: 'async_trait,
            'life3: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async move {
                let heads = self.query_heads(target, compiled, &window.with_lookahead(), count).await?;
                PageRead::of_heads(self, target, compiled, window, heads, instance_times).await
            })
        }

        fn query_ids<'life0, 'life1, 'life2, 'life3, 'async_trait>(
            &'life0 self,
            _target: &'life1 ContextTarget,
            compiled: &'life2 CompiledEntityQuery,
            window: &'life3 PageWindow,
        ) -> BoxFuture<'async_trait, Result<Vec<Identifier>, EntityError>>
        where
            'life0: 'async_trait,
            'life1: 'async_trait,
            'life2: 'async_trait,
            'life3: 'async_trait,
            Self: 'async_trait,
        {
            self.asked.lock().expect("the record is not poisoned").push((compiled.clone(), window.clone()));
            let admitted = compiled.selection.selectors.iter().all(|selector| selector.ids.contains(&self.entity));
            let holds = compiled.selection.attrs.is_empty() || compiled.selection.attrs.iter().any(|attribute| self.attributes.contains(attribute));
            let rows = if admitted && holds { vec![self.entity.clone()] } else { Vec::new() };
            Box::pin(async move { Ok(rows) })
        }
    }

    fn iri(value: &str) -> IriBuf {
        IriBuf::new(value.to_owned()).expect("a valid IRI")
    }

    fn name(value: &str) -> AttributeName {
        value.parse().expect("a valid attribute name")
    }

    fn vehicle() -> Identifier {
        "urn:ngsi-ld:Vehicle:1".parse().expect("a valid identifier")
    }

    fn probe(store: &Arc<AttributeIndex>) -> EntityStoreRegistrationProbe {
        EntityStoreRegistrationProbe::new(
            Arc::clone(store) as Arc<dyn EntityQueryStore>,
            JsonLdEngine::builder().allow_remote(false).build().expect("engine builds"),
            ContextTarget::Live,
        )
    }

    fn store() -> Arc<AttributeIndex> {
        Arc::new(AttributeIndex {
            entity: vehicle(),
            attributes: vec![iri(SPEED)],
            asked: Mutex::new(Vec::new()),
        })
    }

    /// Clause 5.9.2.4: an exclusive registration claiming an attribute the
    /// entity already holds finds it present, through one identifier query
    /// narrowed to that entity and those attributes.
    #[tokio::test]
    async fn an_attribute_the_entity_holds_is_present() {
        let store = store();
        let presence = probe(&store)
            .holds_any_attribute(&vehicle(), &[name(BRAND), name(SPEED)])
            .await
            .expect("the store answers");
        pretty_assertions::assert_eq!(presence, EntityPresence::Present);
        let asked = store.asked.lock().expect("the record is not poisoned");
        pretty_assertions::assert_eq!(asked.len(), 1);
        let (compiled, window) = &asked[0];
        pretty_assertions::assert_eq!(compiled.selection.selectors.len(), 1);
        pretty_assertions::assert_eq!(compiled.selection.selectors[0].ids, vec![vehicle()]);
        pretty_assertions::assert_eq!(compiled.selection.attrs, vec![iri(BRAND), iri(SPEED)]);
        pretty_assertions::assert_eq!(window, &PageWindow::offset(1, 0));
    }

    #[tokio::test]
    async fn an_attribute_the_entity_does_not_hold_is_absent() {
        let presence = probe(&store())
            .holds_any_attribute(&vehicle(), &[name(BRAND)])
            .await
            .expect("the store answers");
        pretty_assertions::assert_eq!(presence, EntityPresence::Absent);
    }

    #[tokio::test]
    async fn an_entity_the_store_does_not_hold_holds_nothing() {
        let other: Identifier = "urn:ngsi-ld:Vehicle:2".parse().expect("a valid identifier");
        let presence = probe(&store()).holds_any_attribute(&other, &[name(SPEED)]).await.expect("the store answers");
        pretty_assertions::assert_eq!(presence, EntityPresence::Absent);
    }

    /// No attribute named is no attribute held, and the store is not asked:
    /// an empty `attrs` would select the entity whatever it holds.
    #[tokio::test]
    async fn no_attribute_named_is_absent_without_asking_the_store() {
        let store = store();
        let presence = probe(&store).holds_any_attribute(&vehicle(), &[]).await.expect("answers");
        pretty_assertions::assert_eq!(presence, EntityPresence::Absent);
        assert!(store.asked.lock().expect("the record is not poisoned").is_empty());
    }
}
