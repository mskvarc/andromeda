//! Reading entities: clause 5.6.3 retrieval and clause 5.7.2 query.

use crate::{
    error::EntityError,
    port::retrieved_entity::RetrievedEntity,
    query::{
        EntityQueryService,
        entity_versions::held_version,
        projection_remainder::state_remainder,
        state_projection::{keeps_a_standing_attribute, narrow_state},
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_jsonld::{context_spec::ContextSpec, term_expansion::ContextualExpander};
use andromeda_linked_retrieval::narrowing::list::ListInForce;
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_query::{
    dataset_selector::DatasetSelector,
    entity::compiled::CompiledEntityQuery,
    name_stage::{Expanded, Written},
    page_window::PageWindow,
    projection::{expanded_projection::ExpandedProjection, instance_system_times::InstanceSystemTimes, returned_attributes::ReturnedAttributes},
    type_selection::{TypeSelection, expansion::expand_type_selection},
};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use andromeda_telemetry::entity::{self, EntityOperation};
use chrono::{DateTime, Utc};
use iri_rs::IriBuf;
use std::sync::Arc;

/// What a clause 5.6.3 retrieval narrows the retrieved entity down to.
///
/// The members are the request's selection parameters, applied in the order
/// the clauses stack: `type` (clause 5.7.1.4) decides whether the stored entity
/// is the target at all, `attrs` (clause 5.7.2) picks the attributes,
/// `pick`/`omit` (clause 4.21) project what is left, `datasetId`
/// (clause 4.5.5) narrows the surviving instances, and `sysAttrs`
/// decides whether the clause 4.8 timestamps come along.
///
/// Whether the Attribute instances are read with their own clause 4.8 times
/// is the caller's choice beside them: a response without `sysAttrs` still
/// needs them when a Context Source answer is merged into the entity
/// (clause 4.5.5.3).
pub struct RetrievalNarrowing<'a> {
    /// The clause 4.17 selector the entity's types must satisfy, absent when
    /// the request named no `type` (Table 6.5.3.1-1).
    pub entity_type: Option<&'a TypeSelection<Written>>,
    /// The attributes the response is narrowed to; empty selects all.
    pub attrs: &'a [AttributeName],
    /// Whether the clause 4.8 system timestamps are included.
    pub sys_attrs: SysAttrsInclusion,
    /// The attribute instances the response is narrowed to; empty selects all.
    pub dataset_ids: &'a [DatasetSelector],
    /// The clause 4.21 projection, absent when the request named neither
    /// `pick` nor `omit`.
    pub projection: Option<&'a ExpandedProjection>,
    /// Whether the Attribute instances are read with their clause 4.8
    /// system times.
    pub instance_times: InstanceSystemTimes,
}

impl EntityQueryService {
    /// Read the entity this broker holds for a single-entity retrieval
    /// (clause 5.6.3), narrowed to what the request selected, as the version
    /// a distributed retrieval merges what its sources answer onto.
    ///
    /// # Errors
    ///
    /// Returns [`EntityError::not_found`] when no entity with that identifier
    /// exists or it is past its `expiresAt` (clause 4.22), when its types fall
    /// outside the requested type selector, or when
    /// `attrs` or the clause 4.21 projection selected none of the members it
    /// has, and otherwise whatever the store or the context expansion failed
    /// with.
    pub async fn read_held(
        &self,
        target: &ContextTarget,
        id: &Identifier,
        narrowing: &RetrievalNarrowing<'_>,
        context: &ContextSpec,
    ) -> Result<ReceivedState, EntityError> {
        let timer = entity::start(EntityOperation::Retrieve);
        let result: Result<ReceivedState, EntityError> = async {
            let wanted_iris = self.expand_attribute_names(narrowing.attrs, context).await?;
            let unprojected = ExpandedProjection::default();
            let returned = ReturnedAttributes::of(narrowing.projection.unwrap_or(&unprojected), &wanted_iris);
            // Clause 4.8: the entity-level system times sit on the stored row
            // beside the state, so they are read with it rather than asked for
            // in a second read.
            let Some(RetrievedEntity { state, sys_attrs }) = self
                .retrieved_entities
                .get_with_sys_attrs(target, id, &returned, narrowing.instance_times)
                .await?
            else {
                return Err(EntityError::not_found(id));
            };
            let now = Utc::now();
            // Clause 4.22: an Entity past its `expiresAt` is invalid, though
            // the expiry sweep has yet to delete it.
            if state.expired_at(now) {
                return Err(EntityError::not_found(id));
            }
            // Clause 5.7.1.4: the target is the entity "whose id (URI), and
            // where specified type, is equivalent", so an entity outside the
            // selector is not held locally for this retrieval.
            if let Some(raw) = narrowing.entity_type {
                let selector = self.expand_type_selector(raw, context).await?;
                if !selector.matches(state.types().as_slice()) {
                    return Err(EntityError::not_found(id));
                }
            }

            let state = narrow_to_selection(state, id, narrowing, &wanted_iris, now)?;
            // Tables 6.4.3.2-1 and 5.2.14.1-1 make `attrs` "a synonym for
            // pick", so the clause 5.7.1.4 rule `attrs` obeys is the same rule here,
            // and clause 5.7.1.5 reduces the Entity "down to only contain the
            // defined Entity members", an Entity left with none of them is an
            // Entity the retrieval cannot answer with.
            if let Some(projection) = narrowing.projection
                && state_remainder(&state, projection, now).is_nothing()
            {
                return Err(EntityError::not_found(id));
            }
            Ok(held_version(RetrievedEntity { state, sys_attrs }))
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

/// Narrow a retrieved state to the `attrs` list (clause 5.7.2), expanded to
/// `wanted_iris`, and the clause 4.21 projection the request selected, before
/// it is compacted.
///
/// # Errors
///
/// Returns [`EntityError::not_found`] when `attrs` leaves the entity with no
/// attribute standing at `now`.
fn narrow_to_selection(
    state: Arc<EntityState>,
    id: &Identifier,
    narrowing: &RetrievalNarrowing<'_>,
    wanted_iris: &[IriBuf],
    now: DateTime<Utc>,
) -> Result<Arc<EntityState>, EntityError> {
    if narrowing.attrs.is_empty() && narrowing.projection.is_none() {
        return Ok(state);
    }
    let mut narrowed = Arc::unwrap_or_clone(state);
    // Clause 4.21 is applied before the clause 4.5.23 traversal reads the
    // entity's Relationships, matching the query path, where the projection
    // runs inside the query and the join follows it.
    narrow_state(&mut narrowed, ListInForce::of(narrowing.projection, wanted_iris));

    // Clause 5.7.1.4: "If the optional Attribute list is present and the
    // NGSI-LD endpoint does know about a matching Entity for the Entity
    // ID, but this Entity does not have any of the Attributes in the
    // Attribute list, then an error of type ResourceNotFound shall be
    // raised." An attribute whose every instance expired is not one the
    // entity has (clause 4.22).
    if !wanted_iris.is_empty() && !keeps_a_standing_attribute(&narrowed, now) {
        return Err(EntityError::not_found(id));
    }
    Ok(Arc::new(narrowed))
}
