//! Temporal retrieval and query execution policy.

use crate::{
    aggregation_eligibility::{disqualifying_shapes, ensure_aggregation_eligible},
    candidate_listing::CandidateListing,
    error::TemporalError,
    held_part::HeldPart,
    history_projection::HistoryProjection,
    port::{
        history_reader::ShapeHolders,
        read_scope::{ScopeReach, TemporalReadScope},
    },
    query_reading::QueryReading,
    service::{TemporalReadResult, TemporalService},
    temporal_invariant::TemporalInvariant,
    temporal_not_found_reason::TemporalNotFoundReason,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_compaction::entity_compactor::EntityCompactor;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, temporal_format::TemporalFormat};
use andromeda_ngsi_ld_model::temporal::temporal_document::{TemporalDocument, window_standing::WindowStanding};
use andromeda_ngsi_ld_query::{
    candidate_filters::CandidateFilters,
    count_policy::CountPolicy,
    entity_selection::ConsideredEntities,
    page_window::PageWindow,
    projection::{
        attrs_selection::AttrsAdmission,
        expanded_projection::ExpandedProjection,
        expanded_projection_term::ExpandedProjectionTerm,
        returned_attributes::ReturnedAttributes,
    },
    temporal::{compiled::CompiledTemporalQuery, instance_page::InstancePage, source_answers::SourceAnswers},
};
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use andromeda_telemetry::temporal::{self, TemporalOperation};
use std::{collections::HashMap, num::NonZeroU32, slice::from_ref};

impl TemporalService {
    /// Retrieve and render one temporal entity under the supplied admitted
    /// query parameters, beside what the Context Sources answered it with as
    /// `source_answers` says.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Request`] when the parameters name an attribute
    /// that is ineligible for a requested aggregation method (clause 5.7.4.4),
    /// [`TemporalError::NotFound`] when the
    /// entity has no Temporal Evolution or an `attrs` filter selects none of
    /// it (clause 5.7.2), and [`TemporalError::Persistence`] or
    /// [`TemporalError::Rendering`] when the history cannot be read or
    /// compacted.
    pub async fn get(
        &self,
        target: &ContextTarget,
        entity_id: &Identifier,
        params: &AdmittedTemporalRequest,
        context: &ContextSpec,
        source_answers: SourceAnswers,
    ) -> Result<TemporalReadResult, TemporalError> {
        self.held_part(target, entity_id, params, context, source_answers)
            .await?
            .decided_alone(entity_id)
    }

    /// Read the part this broker holds of one temporal entity, as
    /// [`TemporalService::get`] does, for the other holders' parts to join it: one
    /// that answers nothing on its own is told apart by what it still gives the
    /// entity.
    ///
    /// # Errors
    ///
    /// As for [`TemporalService::get`], [`TemporalError::NotFound`] of an entity
    /// without a Temporal Evolution here alone.
    pub async fn held_part(
        &self,
        target: &ContextTarget,
        entity_id: &Identifier,
        params: &AdmittedTemporalRequest,
        context: &ContextSpec,
        source_answers: SourceAnswers,
    ) -> Result<HeldPart, TemporalError> {
        let timer = temporal::start(TemporalOperation::Retrieve);
        let result = async {
            let compiled = self
                .compile_temporal_query(
                    params,
                    QueryReading {
                        context,
                        language_targeting: self.language_targeting(),
                    },
                    AttrsAdmission::AttributeNamesOnly,
                )
                .await?;
            if !requested_attributes(&compiled)?.is_empty() {
                let every = self.reader.read_scope(target, ScopeReach::Every).await?;
                self.ensure_requested_attributes_aggregable(&every, &compiled, ShapeHolders::Entity(entity_id), source_answers)
                    .await?;
            }
            let scope = self.reader.read_scope(target, ScopeReach::Entity(entity_id)).await?;

            // Clauses 4.5.1 and 4.5.6: the temporal catalogue is the authority for
            // an entity's types, so the mandatory `type` member survives the clause
            // 5.6.6 deletion that removes current state and leaves the Temporal
            // Evolution standing; an entity it records no evolution of is absent.
            let Some(entity_types) = self.reader.entity_types(&scope, from_ref(entity_id)).await?.remove(entity_id) else {
                // clone: the refusal owns the identifier it names.
                return Err(TemporalError::NotFound(TemporalNotFoundReason::Entity { id: entity_id.clone() }));
            };

            let compactor = self.engine().compactor(context);
            let rendered = self
                .render_one_temporal_entity(&scope, entity_id, &entity_types, &compiled, &EntityCompactor::new(&compactor))
                .await?;

            // Clause 5.7.3.4, step S1: "if the time series, for all the
            // concerned Attributes of an Entity, does not include data
            // corresponding to the temporal query interval, then such Entity
            // shall be removed from S, thus it shall not appear in the final
            // result set" (the concerned Attributes being those `attrs` names,
            // "or all if none are specified"). A restriction that leaves nothing
            // therefore leaves no Temporal Evolution to represent (clause
            // 5.7.3.5), which is ResourceNotFound whether or not `attrs` was
            // given. With neither a window nor `attrs` nothing is removed, so an
            // entity whose evolution holds no attribute still answers itself.
            let standing = if compiled.removes_entities_without_data() {
                self.window_standing(&scope, entity_id, &compiled, rendered.standing).await?
            } else {
                WindowStanding::Data
            };
            match standing {
                WindowStanding::Data => {}
                WindowStanding::ScopeInForce => {
                    let held = rendered.history.instances().map(TemporalDocument::scope_part);
                    let kept = held.filter(|scope| scope.instance_count() > 0);
                    return Ok(kept.map_or(HeldPart::WithoutData, HeldPart::ScopeInForce));
                }
                WindowStanding::Nothing => return Ok(HeldPart::WithoutData),
            }

            // Clause 5.7.3.5 reduces the Temporal Evolution "down to only contain
            // the defined Entity members", and Tables 6.4.3.2-1 and 5.2.14.1-1 make
            // `attrs` "a synonym for pick": a projection that leaves no member at
            // all is the same `ResourceNotFound` the `attrs` rule above raises,
            // which clause 5.7.1.4 states in full for the non-temporal twin.
            let part = if HistoryProjection::of(&compiled.projection).leaves_members(&rendered.history) {
                HeldPart::Answering
            } else {
                HeldPart::LeftNoMember
            };

            // Clause 6.3.10: a page that left instances out is a 206 carrying the
            // `Content-Range` its client resumes from.
            let range = rendered
                .cut
                .map(|cut| cut.range_owing(compiled.window.interval, rendered.time_range, rendered.owed.as_ref()));

            Ok(part(TemporalReadResult {
                history: rendered.history,
                range,
                owed: rendered.owed,
                projection: compiled.projection,
            }))
        }
        .await;
        timer.finish_result(&result);
        result
    }

    /// What clause 5.7.3.4 step S1 (the temporal window and the `attrs`
    /// selection) leaves of the entity's history, given what the rendered answer
    /// has as `rendered`.
    ///
    /// The `datasetId` step runs after S1 and removes "the complete Attribute
    /// from S1", never the Entity, and clause 5.7.3.5 reduces the Entity to
    /// the members its projection defines, so an answer either left without data
    /// is judged again without them: the entity then stands, reduced to its Scope or
    /// to no Attribute, rather than being not found. One instance of any stream
    /// settles it, read as an instance whatever representation is asked for. An
    /// aggregate is of the instances of Attributes, so no Scope is data for one, nor
    /// a member of it. An Entity that could show neither its `id` nor its `type` nor a
    /// Scope isn't read again.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Persistence`] when the history cannot be read.
    async fn window_standing(
        &self,
        scope: &TemporalReadScope<'_>,
        entity_id: &Identifier,
        compiled: &CompiledTemporalQuery,
        rendered: WindowStanding,
    ) -> Result<WindowStanding, TemporalError> {
        let aggregated = compiled.representation.format.is_aggregated();
        let reduced = !compiled.projection.is_empty() || !compiled.instances.dataset_id_filter.is_empty();
        let keeps = |term: ExpandedProjectionTerm| compiled.projection.keeps(&term);
        let keeps_a_member = keeps(ExpandedProjectionTerm::Id) || keeps(ExpandedProjectionTerm::Type) || (!aggregated && keeps(ExpandedProjectionTerm::Scope));
        if rendered == WindowStanding::Data || !reduced || !keeps_a_member {
            return Ok(rendered);
        }
        let mut window_only = compiled.clone();
        window_only.instances.dataset_id_filter.clear();
        window_only.instances.page = InstancePage::LastN { n: NonZeroU32::MIN };
        window_only.projection = if aggregated {
            ExpandedProjection::builder().omit(vec![ExpandedProjectionTerm::Scope]).build()
        } else {
            ExpandedProjection::default()
        };
        window_only.representation.format = TemporalFormat::Normalized;
        let window_only = window_only;
        Ok(self.read_history_page(scope, entity_id, &window_only).await?.standing_in(window_only.window))
    }

    /// Execute stage 1 entity ID resolution over the page `window` selects,
    /// without fetching temporal history.
    ///
    /// Used to build `EntityMaps` (clause 5.5.14) and to page the entities a
    /// Snapshot captures (clause 5.16.1.4). Runs only the lightweight stage 1
    /// statement (entity ID resolution). A map fixes the whole result set and
    /// is read with [`PageWindow::unbounded`], whatever page the request
    /// names. `listing` decides whether the value, geo and scope filters hold
    /// the listed entities (clause 5.14.5.4), and which contributed entities of
    /// a split query they do not hold (clause 5.7.4.4).
    ///
    /// The request's terms and `q` target languages are read as `reading`
    /// says.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Query`] when the query does not compile, and
    /// [`TemporalError::Persistence`] when the identifiers cannot be read.
    pub async fn query_ids(
        &self,
        target: &ContextTarget,
        params: &AdmittedTemporalRequest,
        window: &PageWindow,
        reading: QueryReading<'_>,
        listing: CandidateListing,
    ) -> Result<Vec<Identifier>, TemporalError> {
        let timer = temporal::start(TemporalOperation::QueryIds);
        let result = async {
            let CandidateListing { filters, contributed } = listing;
            let mut compiled = self.compile_temporal_query(params, reading, AttrsAdmission::ReifiedScopeAdmitted).await?;
            match filters {
                CandidateFilters::Applied => {}
                CandidateFilters::Deferred => compiled.entities.without_split_filters(),
            }
            compiled.contributed = contributed;
            let compiled = compiled;
            let scope = self.reader.read_scope(target, ScopeReach::Every).await?;
            let outcome = self.reader.query_entity_ids(&scope, &compiled, window, CountPolicy::Omit).await?;
            Ok(outcome.entity_ids)
        }
        .await;
        timer.finish_result(&result);
        result
    }
}

impl TemporalService {
    /// Clause 5.7.4.4: an aggregated representation over an attribute that is
    /// not eligible for one of the requested methods is an `InvalidRequest`,
    /// decided before any history is read for the response from the families
    /// and value shapes of the instances it would aggregate: those of the
    /// Entities `holders` names, inside the window, of the datasets the request
    /// names and up to its `lastN`. The shapes the attribute holds anywhere in the branch
    /// are read first, and only those some method refuses are looked for among
    /// the instances. Only the attributes the request named, in `attrs` or in
    /// `pick`, can be checked ahead of the read; a request over every
    /// attribute, or every one an `omit` spares, is not, which is why the
    /// statement itself must also refuse to fold a value-derived aggregate for
    /// a family Table 4.5.19.1-3 marks N/A.
    ///
    /// A query an Entity Map left no Entity to consider (clause 5.5.14)
    /// aggregates nothing, so nothing about it is judged: no source is asked
    /// whether it recorded an attribute this broker did not.
    async fn ensure_requested_attributes_aggregable(
        &self,
        scope: &TemporalReadScope<'_>,
        compiled: &CompiledTemporalQuery,
        holders: ShapeHolders<'_>,
        source_answers: SourceAnswers,
    ) -> Result<(), TemporalError> {
        match compiled.entities.considered {
            ConsideredEntities::NoEntity => return Ok(()),
            ConsideredEntities::Selected => {}
        }
        let attributes = requested_attributes(compiled)?;
        if attributes.is_empty() {
            return Ok(());
        }
        let methods = &compiled.representation.aggr_methods;
        let recorded = self.reader.recorded_attribute_shapes(scope, &attributes).await?;
        let disqualifying = disqualifying_shapes(methods, &recorded);
        let held = if disqualifying.is_empty() || decided_by_the_merge(compiled, holders, source_answers) {
            HashMap::new()
        } else {
            self.reader.held_attribute_shapes(scope, holders, compiled, &disqualifying).await?
        };
        ensure_aggregation_eligible(&attributes, methods, &recorded, &held, source_answers).map_err(TemporalError::from)
    }
}

/// Whether the instances an aggregated retrieval aggregates are known only once
/// the parts of its Entity are merged: under a `lastN`, which counts the
/// instances of every part together (clause 5.7.3.4), when a Context Source
/// holds one. The aggregation over the parts then judges them.
///
/// Of a query, the store leaves out the Entities a source answered and judges
/// the others.
const fn decided_by_the_merge(compiled: &CompiledTemporalQuery, holders: ShapeHolders<'_>, source_answers: SourceAnswers) -> bool {
    match (holders, source_answers) {
        (ShapeHolders::Entity(_), SourceAnswers::Held) => compiled.instances.page.requested_last_n().is_some(),
        (ShapeHolders::Entity(_), SourceAnswers::Absent | SourceAnswers::Silent)
        | (ShapeHolders::Selected, SourceAnswers::Absent | SourceAnswers::Silent | SourceAnswers::Held) => false,
    }
}

/// The attributes whose value shapes decide the request's eligibility (clause
/// 5.7.4.4): those an aggregated representation names in its `attrs` or keeps
/// by its `pick`.
///
/// # Errors
///
/// Returns [`TemporalInvariant::ExpandedAttributeName`] when an expanded name
/// is no attribute name.
fn requested_attributes(compiled: &CompiledTemporalQuery) -> Result<Vec<AttributeName>, TemporalError> {
    if !compiled.representation.format.is_aggregated() {
        return Ok(Vec::new());
    }
    match ReturnedAttributes::of(&compiled.projection, &compiled.instances.attr_filter) {
        ReturnedAttributes::Named(iris) => iris
            .into_iter()
            .map(|iri| iri.as_str().parse::<AttributeName>())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| TemporalInvariant::ExpandedAttributeName(error).into()),
        ReturnedAttributes::Every | ReturnedAttributes::AllBut(_) => Ok(Vec::new()),
    }
}

/// Reading the aggregated periods of a response and cutting them together.
mod aggregated_page;
/// Reading and rendering a temporal query's page whole, at its common cut.
mod assembled_page;
/// Compacting the histories one read gathered under its request context.
pub(crate) mod compacted_history;
/// Answering a page with a direction one Entity at a time at its common cut.
mod cut_page;
/// What the edges of a page's streams settle before any value is read.
mod edge_settlement;
/// Rendering the contributed entities of a split query over their merged instances.
pub(crate) mod merged_rendering;
/// What a page read backwards leaves each attribute stream owed of its `lastN`.
mod owed_streams;
/// Query Temporal Evolution of Entities (clause 5.7.4).
pub(crate) mod query;
/// Rendering the temporal evolution of one entity over a compiled window.
pub(crate) mod rendered_entity;
/// The cut a partial response is made at, and the request that continues it.
pub(crate) mod response_cut;
/// An entity of a page whose stored history did not read back.
pub(crate) mod unread_entity;

/// What a listing of the identifiers a temporal query matches holds them to.
#[cfg(test)]
mod candidate_listing_tests;
/// Whose instances decide the aggregation eligibility of a temporal read.
#[cfg(test)]
mod eligibility_tests;
#[cfg(test)]
mod tests;
