//! Expanding a write request: the typed walk first, the JSON-LD processor for
//! what the walk declines.
//!
//! Both paths read the request under the same processed context and end in
//! the same assembly; the processor starts from that context rather than
//! processing the request's `@context` once more.

use crate::{
    attribute_fragment::AttributeFragment,
    error::ExpansionError,
    expanded_tree::ExpandedNode,
    model_census::{ModelCensus, output_members::DocumentOrigin},
    normalization::Normalization,
    processor_decoding::{decode_attribute_fragment, decode_entity, decode_temporal, top_level_node},
    processor_request::{attribute_text, entity_text, patch_text},
    typed_expander::TypedExpander,
    typed_expansion::TypedExpansion,
    written_member::WrittenMember,
};
use andromeda_jsonld::{
    context_spec::ContextSpec,
    engine::{expansion_context::ExpansionContext, processor::JsonLdEngine},
};
use andromeda_ngsi_ld_entity::{document::EntityDocument, refusal::EntityRefusal};
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_model::{
    entity::{Entity, EntityPatch},
    temporal::{temporal_document::TemporalDocument, temporal_entity::TemporalEntity},
};
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use iri_rs::IriBuf;
use jsonld::ExpandedDocument;
use rdfx::BlankIdBuf;
use std::sync::Arc;

/// Expands the write requests of one operation under its request context.
#[derive(Clone, Debug)]
pub struct EntityExpansion<'e> {
    /// The engine the processor resolves contexts through.
    engine: &'e JsonLdEngine,
    /// The request's processed context.
    context: Arc<ExpansionContext>,
    /// The entity value limit the typed walk counts a written document's
    /// values against; `None` counts nothing.
    value_limit: Option<JsonValueLimit>,
    /// The position limit a geometry held as written for the processor is
    /// held to before the processor expands it; `None` holds it to nothing.
    geometry_positions: Option<GeometryPositionLimit>,
    /// Who wrote the documents, which decides what a count finds in them.
    origin: DocumentOrigin,
}

impl<'e> EntityExpansion<'e> {
    /// Process the context `spec` selects.
    ///
    /// # Errors
    ///
    /// Returns [`ExpansionError::Context`] for a context that does not
    /// resolve or does not process.
    pub async fn prepare(engine: &'e JsonLdEngine, spec: &ContextSpec) -> Result<EntityExpansion<'e>, ExpansionError> {
        let context = engine.expansion_context(spec).await.map_err(ExpansionError::Context)?;
        Ok(EntityExpansion::from_context(engine, context))
    }

    /// Expand under a context already processed, so requests sharing one
    /// `@context` are expanded without processing it again.
    #[must_use]
    pub const fn from_context(engine: &'e JsonLdEngine, context: Arc<ExpansionContext>) -> EntityExpansion<'e> {
        EntityExpansion {
            engine,
            context,
            value_limit: None,
            geometry_positions: None,
            origin: DocumentOrigin::Written,
        }
    }

    /// The same expansion, refusing a document whose Property values and
    /// `valueList` items expand to more than `limit` values before the rest of
    /// it is expanded (clause 6.3.2). The JSON-LD processor, which expands
    /// what the typed walk declines, counts nothing, so a request the walk
    /// declines is counted from the typed model before the processor is handed
    /// it, each attribute the walk reads as the walk counts it
    /// ([`crate::model_census`]); the payload budget of the written document
    /// still decides what it expanded.
    #[must_use]
    pub fn bounded_by(self, limit: JsonValueLimit) -> EntityExpansion<'e> {
        EntityExpansion {
            value_limit: Some(limit),
            ..self
        }
    }

    /// The same expansion of documents a peer sent, refusing one as
    /// [`EntityExpansion::bounded_by`] refuses a write: an entity whose values
    /// pass `limit`, its output-only members among them, and a Temporal
    /// Evolution one of whose instances does.
    #[must_use]
    pub fn bounded_as_received(self, limit: JsonValueLimit) -> EntityExpansion<'e> {
        EntityExpansion {
            value_limit: Some(limit),
            origin: DocumentOrigin::Received,
            ..self
        }
    }

    /// The same expansion, refusing a request the typed walk declines whose
    /// geometry held as written for the processor holds more than `limit`
    /// positions, before the processor expands it (clause 6.3.2). A geometry
    /// the typed model reads is held to the limit as the request is read.
    #[must_use]
    pub fn holding_geometries_to(self, limit: GeometryPositionLimit) -> EntityExpansion<'e> {
        EntityExpansion {
            geometry_positions: Some(limit),
            ..self
        }
    }

    /// The typed walk under this expansion's context and value limit.
    fn expander(&self) -> TypedExpander<'_> {
        let expander = TypedExpander::new(&self.context);
        match self.value_limit {
            Some(limit) => expander.bounded_by(limit),
            None => expander,
        }
    }

    /// The processed context requests are expanded under.
    #[must_use]
    pub fn context(&self) -> &ExpansionContext {
        &self.context
    }

    /// Expand an entity decoded into the typed compact model.
    ///
    /// # Errors
    ///
    /// Returns [`ExpansionError::Refused`] for an expanded document that is no
    /// write, [`ExpansionError::PayloadBudget`] once the typed walk's values
    /// pass the limit the expansion is bounded by, and the processor's failure
    /// for a request it expanded.
    pub async fn entity<M: WrittenMember>(&self, entity: &Entity<M>, normalization: Normalization) -> Result<EntityDocument, ExpansionError> {
        match self.expander().entity(entity, normalization)? {
            TypedExpansion::Expanded(document) => Ok(document),
            TypedExpansion::Declined(_) => {
                self.admit_declined(|census| census.entity(entity))?;
                self.processor_entity(&entity_text(entity, normalization)?).await
            }
        }
    }

    /// Expand an entity fragment decoded into the typed compact model.
    ///
    /// # Errors
    ///
    /// As [`EntityExpansion::entity`].
    pub async fn entity_patch<M: WrittenMember>(&self, patch: &EntityPatch<M>, normalization: Normalization) -> Result<EntityDocument, ExpansionError> {
        match self.expander().entity_patch(patch, normalization)? {
            TypedExpansion::Expanded(document) => Ok(document),
            TypedExpansion::Declined(_) => {
                self.admit_declined(|census| census.entity_patch(patch))?;
                self.processor_entity(&patch_text(patch, normalization)?).await
            }
        }
    }

    /// Expand the attribute fragment of clauses 5.6.4 and 5.6.19 the transport
    /// decoded into the typed compact model, written for the attribute the
    /// request path names.
    ///
    /// # Errors
    ///
    /// As [`EntityExpansion::entity`].
    pub async fn attribute<M: WrittenMember>(&self, attribute: &AttributeName, member: &M) -> Result<AttributeFragment, ExpansionError> {
        match self.expander().attribute(attribute, member)? {
            TypedExpansion::Expanded(expanded) => Ok(expanded),
            TypedExpansion::Declined(_) => {
                self.admit_declined(|census| census.attribute(attribute, member))?;
                let text = attribute_text(attribute, member)?;
                Ok(decode_attribute_fragment(attribute, self.processor(&text).await?)?)
            }
        }
    }

    /// Expand the Temporal Evolution of an entity a peer answered with, read
    /// into the compact model, into the context-independent document the
    /// histories of every holder are gathered in.
    ///
    /// # Errors
    ///
    /// As [`EntityExpansion::entity`].
    pub async fn temporal(&self, entity: TemporalEntity) -> Result<TemporalDocument, ExpansionError> {
        let (entity, system_times) = entity
            .into_entity()
            .map_err(|source| ExpansionError::Refused(EntityRefusal::ExpandedAttributeName(source)))?;
        match self.expander().temporal(&entity, system_times)? {
            TypedExpansion::Expanded(document) => Ok(document),
            TypedExpansion::Declined(_) => {
                self.admit_declined(|census| census.temporal(&entity))?;
                let text = entity_text(&entity, Normalization::Entity)?;
                Ok(decode_temporal(self.processor(&text).await?, system_times)?)
            }
        }
    }

    /// The processor's expansion of an entity holding a member the typed walk
    /// declines, as the expanded tree the assembly reads.
    ///
    /// # Errors
    ///
    /// As [`EntityExpansion::entity`].
    pub(crate) async fn processor_entity_node<M: WrittenMember>(
        &self,
        entity: &Entity<M>,
        normalization: Normalization,
    ) -> Result<Option<ExpandedNode>, ExpansionError> {
        self.admit_declined(|census| census.entity(entity))?;
        let document = self.processor(&entity_text(entity, normalization)?).await?;
        Ok(top_level_node(document)?)
    }

    /// Count a request the typed walk declined with `count`, when the
    /// expansion is bounded, before the processor expands it.
    fn admit_declined(&self, count: impl FnOnce(&ModelCensus<'_>) -> Result<(), ExpansionError>) -> Result<(), ExpansionError> {
        self.value_limit
            .map(|limit| ModelCensus::new(limit, self.geometry_positions, &self.context).of(self.origin))
            .map_or(Ok(()), |census| count(&census))
    }

    /// Expand an entity document with the processor and read it.
    async fn processor_entity(&self, text: &[u8]) -> Result<EntityDocument, ExpansionError> {
        Ok(decode_entity(self.processor(text).await?)?)
    }

    /// Expand a compact document with the processor, handed to it as the
    /// JSON text it is written to.
    async fn processor(&self, text: &[u8]) -> Result<ExpandedDocument<IriBuf, BlankIdBuf>, ExpansionError> {
        self.context.expand_text(self.engine, text).await.map_err(ExpansionError::Processor)
    }
}
