//! The queries one information block of a registration is forwarded a client's
//! query as (clause 4.3.6.3).

use crate::{
    error::FederationError,
    forwarded_names::ForwardedNames,
    forwarded_parameter::ForwardedParameter,
    forwarded_query::{
        ForwardedQuery,
        block_footprint::{BlockSelection, Overreach, block_attrs},
        client_query::{ClientQuery, TemporalTraversal},
        covered_types::CoveredTypes,
    },
    source_paging::{SourcePage, TemporalAnswer},
    split_entities::SplitEntities,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    registration::{dataset_overlap::DatasetOverlap, info::RegistrationInfo},
    registration_matching::entity_specification::EntitySpecification,
};
use andromeda_ngsi_ld_query::{entity_constraint::EntityConstraint, name_stage::Written};
use andromeda_ngsi_ld_request::{
    entity::GetEntityParams,
    query::{entity::parameters::EntityQueryParameters, temporal::TemporalQueryParameters},
};

/// What every information block of one registration forwards alike: the
/// client's query, the `datasetId`s the registration is asked for, and how its
/// answer is paged and represented.
pub(super) struct RegistrationForwarding<'a, 'n> {
    /// The client's query.
    pub(super) client: ClientQuery<'a>,
    /// How the client's `datasetId`s meet the ones the registration lists
    /// (clauses 4.3.6.1 and 5.12). Every block of the registration is asked
    /// for the same ones, since the `datasetId` is a member of the
    /// registration rather than of a block.
    pub(super) datasets: DatasetOverlap<'a>,
    /// Whether a source is assumed to hold whole Entities.
    pub(super) split: SplitEntities,
    /// The page a durable range consumer asks each source for.
    pub(super) source_page: Option<SourcePage>,
    /// The representation a temporal source is asked for.
    pub(super) answer: TemporalAnswer,
    /// The names spelled in the registration's forwarding context.
    pub(super) names: &'a ForwardedNames<'n>,
}

impl RegistrationForwarding<'_, '_> {
    /// The forwarded queries one information block produces for one selector of
    /// the client's union (clause 5.2.33), none when the block covers none of the
    /// entities or attributes that selector asked for (clause 4.3.6.3). A
    /// retrieval has one selector and takes its entity from the operation.
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::JsonLd`] when a client type or attribute
    /// cannot be expanded against the request context.
    pub(super) async fn for_block(&self, selector: &EntityConstraint<Written>, block: &RegistrationInfo) -> Result<Vec<ForwardedQuery>, FederationError> {
        let mut queries = Vec::new();
        match self.client {
            ClientQuery::EntityQuery(params) => {
                for selection in self.selections(selector, block).await? {
                    queries.extend(self.entity_query(params, selection, block).await?);
                }
            }
            ClientQuery::LinkedEntityQuery(params) => {
                for selection in self.selections(selector, block).await? {
                    if let Some(mut query) = self.entity_query(params, selection, block).await? {
                        query.push_traversal(params.join.map(|join| join.to_string()), params.join_level, params.contained_by.as_deref());
                        queries.push(query);
                    }
                }
            }
            ClientQuery::EntityRetrieve { id, params } => queries.extend(self.entity_retrieval(id, params, block).await?),
            ClientQuery::TemporalQuery(params) => {
                for selection in self.selections(selector, block).await? {
                    queries.extend(self.temporal_query(params, selection, block).await?);
                }
            }
            ClientQuery::TemporalRetrieve { id, params, traversal } => {
                queries.extend(self.temporal_retrieval(id, params, traversal, block).await?);
            }
        }
        Ok(queries)
    }

    /// The parts of one selector of the client's union (clause 5.2.33) that an
    /// information block covers, none when it covers none of the entities that
    /// selector asked for (clause 4.3.6.3).
    ///
    /// # Errors
    ///
    /// Returns the errors of [`BlockSelection::of`].
    async fn selections(&self, selector: &EntityConstraint<Written>, block: &RegistrationInfo) -> Result<Vec<BlockSelection>, FederationError> {
        BlockSelection::of(block, selector, Overreach::Harmless, self.names).await
    }

    /// The query for the entities of `selection`, or `None` when the block covers
    /// none of the attributes the client asked for.
    ///
    /// # Errors
    ///
    /// As [`RegistrationForwarding::for_block`].
    async fn entity_query(
        &self,
        params: &EntityQueryParameters,
        selection: BlockSelection,
        block: &RegistrationInfo,
    ) -> Result<Option<ForwardedQuery>, FederationError> {
        let mut query = ForwardedQuery::default();
        query.push_selection(selection);
        query.push_source_page(self.source_page);
        match self.split {
            SplitEntities::Complete => {
                if !query.push_block_attrs(block_attrs(block, params.attrs.as_deref(), self.names).await?) {
                    return Ok(None);
                }
                query.push_q(params.q.as_ref(), params.json_keys.as_deref(), self.names).await?;
                query.push_q_join(params.q.as_ref(), params.join_level);
                query.push_geo(params.geo.0.as_ref(), self.names).await?;
                query.push_optional(ForwardedParameter::ScopeQ, params.scope_q.as_ref().map(ToString::to_string));
            }
            // Clause 5.7.2.4: the client's attribute filter is applied to
            // the aggregated entities, never by a source holding a part.
            // The block's declared attribute names are a registration
            // constraint, not a client filter, so they still travel.
            SplitEntities::Split => {
                if !query.push_block_attrs(block_attrs(block, None, self.names).await?) {
                    return Ok(None);
                }
            }
        }
        query.push_csf(params.csf.as_ref(), self.names).await?;
        query.push_dataset_ids(self.datasets);
        query.push_system_attributes();
        Ok(Some(query))
    }

    /// The retrieval of the entity `id`, or `None` when the block does not cover it
    /// or none of the attributes the client asked for. The entity is named by the
    /// caller, so the block contributes only its attribute constraint.
    ///
    /// # Errors
    ///
    /// As [`RegistrationForwarding::for_block`].
    async fn entity_retrieval(&self, id: &Identifier, params: &GetEntityParams, block: &RegistrationInfo) -> Result<Option<ForwardedQuery>, FederationError> {
        if !EntitySpecification::of_entity(&[], id).matches_entity_axis(block) {
            return Ok(None);
        }
        let mut query = ForwardedQuery::default();
        // Clause 5.7.1.4: where the client specified a type, the target
        // is the entity whose id "and, where specified type, is
        // equivalent", so a block covering none of the selected types
        // does not hold it, and the source is told the part it covers.
        if let Some(entity_type) = params.entity_type.as_ref() {
            let covered = CoveredTypes::of_client(entity_type, block, self.names).await?;
            let Some(covered) = covered.and_then(|covered| covered.into_selection().0) else {
                return Ok(None);
            };
            query.push(ForwardedParameter::Type, covered.to_string());
        }
        if !query.push_block_attrs(block_attrs(block, params.attrs.as_deref(), self.names).await?) {
            return Ok(None);
        }
        query.push_dataset_ids(self.datasets);
        query.push_system_attributes();
        query.push_traversal(params.join.map(|join| join.to_string()), params.join_level, params.contained_by.as_deref());
        Ok(Some(query))
    }

    /// The temporal query for the entities of `selection`, or `None` when the block
    /// covers none of the attributes the client asked for.
    ///
    /// # Errors
    ///
    /// As [`RegistrationForwarding::for_block`].
    async fn temporal_query(
        &self,
        params: &TemporalQueryParameters,
        selection: BlockSelection,
        block: &RegistrationInfo,
    ) -> Result<Option<ForwardedQuery>, FederationError> {
        let mut query = ForwardedQuery::default();
        query.push_selection(selection);
        query.push_source_page(self.source_page);
        match self.split {
            SplitEntities::Complete => {
                if !query.push_block_attrs(block_attrs(block, params.attrs.as_deref(), self.names).await?) {
                    return Ok(None);
                }
                query.push_q(params.q.as_ref(), params.json_keys.as_deref(), self.names).await?;
                query.push_temporal_q_join(params.q.as_ref());
                query.push_geo(params.geo.0.as_ref(), self.names).await?;
                query.push_optional(ForwardedParameter::ScopeQ, params.scope_q.as_ref().map(ToString::to_string));
            }
            // Clause 5.7.4.4: as for entities, the attribute-reading
            // filters wait for the aggregation; the block's declared
            // attribute names still travel as a registration constraint.
            SplitEntities::Split => {
                if !query.push_block_attrs(block_attrs(block, None, self.names).await?) {
                    return Ok(None);
                }
            }
        }
        query.push_csf(params.csf.as_ref(), self.names).await?;
        query.push_dataset_ids(self.datasets);
        query.push_temporal_parameters(params, self.answer);
        Ok(Some(query))
    }

    /// The temporal retrieval of the entity `id`, or `None` when the block does not
    /// cover it or none of the attributes the client asked for.
    ///
    /// Table 6.19.3.1-1: the entity is named by the path and one history is no
    /// collection clause 4.12 pages, so the block contributes neither a selection
    /// nor a page, only its attribute constraint.
    ///
    /// # Errors
    ///
    /// As [`RegistrationForwarding::for_block`].
    async fn temporal_retrieval(
        &self,
        id: &Identifier,
        params: &TemporalQueryParameters,
        traversal: TemporalTraversal,
        block: &RegistrationInfo,
    ) -> Result<Option<ForwardedQuery>, FederationError> {
        if !EntitySpecification::of_entity(&[], id).matches_entity_axis(block) {
            return Ok(None);
        }
        let mut query = ForwardedQuery::default();
        if !query.push_block_attrs(block_attrs(block, params.attrs.as_deref(), self.names).await?) {
            return Ok(None);
        }
        query.push_dataset_ids(self.datasets);
        query.push_temporal_parameters(params, self.answer);
        // Clause 4.5.23: only a continuation asks its holder to walk
        // Linked Entities; a client's own retrieval has them walked
        // here, and a holder not serving the extension refuses the
        // parameters.
        match traversal {
            TemporalTraversal::Continued => {
                query.push_traversal(params.join.map(|join| join.to_string()), params.join_level, params.contained_by.as_deref());
            }
            TemporalTraversal::WalkedHere => {}
        }
        Ok(Some(query))
    }
}
