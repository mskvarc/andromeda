//! Reading entities: clause 5.7.1 retrieval and clause 5.7.2 query.

use crate::{
    error::EntityError,
    query::{EntityQueryService, answer_list::AnswerList, entity_versions::held_version},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_jsonld::{context_spec::ContextSpec, term_expansion::ContextualExpander};
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::{
    entity::compiled::CompiledEntityQuery,
    name_stage::{Expanded, Written},
    page_window::PageWindow,
    projection::instance_system_times::InstanceSystemTimes,
    type_selection::{TypeSelection, expansion::expand_type_selection},
};
use andromeda_telemetry::entity::{self, EntityOperation};
use chrono::Utc;

/// What a clause 5.7.1 retrieval narrows the entity this broker holds down to.
///
/// `type` (clause 5.7.1.4) decides whether the stored entity is the target at
/// all, and the list which of its members the read brings. The `datasetId`s and
/// the entity's own clause 4.8 times are read when the entity is written
/// (`VersionRead`), once every holder's version is merged.
///
/// Whether the Attribute instances are read with their own clause 4.8 times
/// is the caller's choice beside them: a response without `sysAttrs` still
/// needs them when a Context Source answer is merged into the entity
/// (clause 4.5.5.3).
pub struct RetrievalNarrowing<'a> {
    /// The clause 4.17 selector the entity's types must satisfy, absent when
    /// the request named no `type` (Table 6.5.3.1-1).
    pub entity_type: Option<&'a TypeSelection<Written>>,
    /// The `attrs`, `pick` or `omit` the request retrieves the entity by.
    pub list: AnswerList<'a>,
    /// Whether the Attribute instances are read with their clause 4.8
    /// system times.
    pub instance_times: InstanceSystemTimes,
}

impl EntityQueryService {
    /// Read the entity this broker holds for a single-entity retrieval
    /// (clause 5.7.1), narrowed to what the request selected, as the version
    /// a distributed retrieval merges what its sources answer onto.
    ///
    /// # Errors
    ///
    /// Returns [`EntityError::not_found`] when no entity with that identifier
    /// exists or it is past its `expiresAt` (clause 4.22), when its types fall
    /// outside the requested type selector, or when the list leaves it
    /// unanswered, and otherwise whatever the store or the context expansion
    /// failed with.
    pub async fn read_held(
        &self,
        target: &ContextTarget,
        id: &Identifier,
        narrowing: &RetrievalNarrowing<'_>,
        context: &ContextSpec,
    ) -> Result<ReceivedState, EntityError> {
        let timer = entity::start(EntityOperation::Retrieve);
        let result: Result<ReceivedState, EntityError> = async {
            // Clause 4.8: the entity-level system times sit on the stored row
            // beside the state, so they are read with it rather than asked for
            // in a second read.
            let Some(retrieved) = self
                .retrieved_entities
                .get_with_sys_attrs(target, id, &narrowing.list.returned_attributes(), narrowing.instance_times)
                .await?
            else {
                return Err(EntityError::not_found(id));
            };
            let now = Utc::now();
            // Clause 4.22: an Entity past its `expiresAt` is invalid, though
            // the expiry sweep has yet to delete it.
            if retrieved.state.expired_at(now) {
                return Err(EntityError::not_found(id));
            }
            // Clause 5.7.1.4: the target is the entity "whose id (URI), and
            // where specified type, is equivalent", so an entity outside the
            // selector is not held locally for this retrieval.
            if let Some(raw) = narrowing.entity_type {
                let selector = self.expand_type_selector(raw, context).await?;
                if !selector.matches(retrieved.state.types().as_slice()) {
                    return Err(EntityError::not_found(id));
                }
            }
            // The list is applied before the clause 4.5.23 traversal reads the
            // entity's Relationships, as the query path applies it before its
            // join.
            narrowing
                .list
                .answered_entity(held_version(retrieved), now)
                .ok_or_else(|| EntityError::not_found(id))
        }
        .await;
        timer.finish_result(&result);
        result
    }

    /// Expand the clause 4.17 type selector of a request against the active
    /// context.
    ///
    /// # Errors
    ///
    /// Returns [`EntityError`] when a type name cannot be expanded through the
    /// context.
    pub async fn expand_type_selector(&self, selector: &TypeSelection<Written>, context: &ContextSpec) -> Result<TypeSelection<Expanded>, EntityError> {
        let prepared = self.engine().prepare_term_context(context);
        Ok(expand_type_selection(selector, &ContextualExpander::new(self.engine(), &prepared)).await?)
    }

    /// Execute a compiled query returning only the identifiers of the matching
    /// entities `window` selects (clause 5.2.39 entity maps, and the
    /// operations that act on every match).
    ///
    /// # Errors
    ///
    /// Reports [`EntityError::Persistence`] when the store could not answer
    /// the query.
    pub async fn query_ids(&self, target: &ContextTarget, compiled: &CompiledEntityQuery, window: &PageWindow) -> Result<Vec<Identifier>, EntityError> {
        self.query_store.query_ids(target, compiled, window).await
    }
}
