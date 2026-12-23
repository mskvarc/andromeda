//! Rendering the aggregated representation of every entity a Context Source
//! contributed a part of to a split query, over its merged instances (clause
//! 5.7.4.4).
//!
//! Clause 5.7.4.4 renders such an entity with the "aggregated values of
//! Attribute instances" of the aggregated entity. A source's own aggregate is
//! of its part alone, and two aggregates of the same period are no aggregate
//! of their union, so the sources answered with their instances and the
//! aggregate is computed here, by the store, over the answered instances
//! together with the local ones whenever the local part is in the merged
//! entity.

use crate::{
    aggregation_eligibility::ensure_aggregation_eligible,
    error::TemporalError,
    group_naming::with_named_terms,
    grouping_depth::grouping_depth,
    instance_narrowing::InstanceNarrowing,
    merged_instances::AnsweredInstances,
    merged_parts::{EntityParts, LocalPart, MergedEntity},
    port::{history_reader::MergedAggregationOutcome, read_scope::ScopeReach},
    query_reading::QueryReading,
    query_warning_reason::TemporalQueryWarningReason,
    read::requested_attributes,
    result_bound::ResultBound,
    service::{TemporalQueryWarning, TemporalService},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_compaction::{aggregated_entity::aggregated_entity, entity_compactor::EntityCompactor};
use andromeda_ngsi_ld_entity::entity_types::distinct_types;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::{aggregation_row::TemporalAggregationRow, temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::{
    projection::{attrs_selection::AttrsAdmission, returned_attributes::ReturnedAttributes},
    temporal::{compiled::CompiledTemporalQuery, emptied_entity::EmptiedEntity, source_answers::SourceAnswers, window::TemporalWindow},
};
use andromeda_ngsi_ld_render::temporal::whole_range::WholeRange;
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;

/// The aggregated representations of the contributed entities, and the
/// warnings of the parts or entities that could not be rendered.
#[derive(Debug, Default)]
pub struct MergedRendering {
    /// One aggregated representation per entity the query selects.
    pub entities: Vec<TemporalHistory>,
    /// One warning per entity that could not be rendered, or not of every
    /// instance answered of it (clause 6.3.17).
    pub warnings: Vec<TemporalQueryWarning>,
}

impl TemporalService {
    /// Render each of `parts`' entities with the aggregates of the instances
    /// the sources answered for it, together with its local instances when its
    /// local part is in the merged entity.
    ///
    /// A page does not bound the instances here: the aggregate is over every
    /// part together, so each entity is aggregated over its whole window, or
    /// the `lastN` it asks for, and the response's common bound is applied to
    /// the merge.
    ///
    /// An answer without an instance is of an entity its source selected and `q`,
    /// the geo-query or the `datasetId`s left none there, so it joins the others
    /// and gives the entity its types.
    ///
    /// The aggregates are of the instances a listing of the same request has:
    /// one that several parts hold is aggregated once, in the version clause
    /// 4.5.5.3 leaves standing, whether or not it carries an `instanceId`.
    /// `narrowing` says whether the parts were narrowed by the filters and the
    /// `datasetId`s before they are put together or are after.
    ///
    /// The key instances of a part take no part in the entity but for the group
    /// its aggregated instances fall in: they give it no type and hold nothing
    /// in the window for it.
    ///
    /// Each entity is named by the types of every part in it, each once, its
    /// local ones first: clause 4.16 makes what is given for an id "part of
    /// the same Entity, regardless of the Entity Type(s) specified".
    ///
    /// The request's terms and `q` target languages are read as `reading`
    /// says.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when the query does not compile, the context
    /// does not resolve, an entity's aggregation exceeds the grouping bound
    /// (`TooManyResults`), its merged instances disagree in unit, family or
    /// value shape within a period a requested method cannot combine, or one
    /// of them holds a requested attribute in a shape a method is not defined
    /// for: clause 5.7.4.4 judges the aggregated entity, so instances of
    /// different parts refuse the request as instances of one part do. A value
    /// that names no group, or the group of another, refuses it too. An
    /// attribute no part holds refuses nothing. Any other failure of one
    /// entity is a warning, and so are the instances the model does not admit,
    /// which are left out of it.
    pub async fn render_merged_aggregations(
        &self,
        target: &ContextTarget,
        params: &AdmittedTemporalRequest,
        reading: QueryReading<'_>,
        parts: Vec<EntityParts>,
        narrowing: InstanceNarrowing<'_>,
    ) -> Result<MergedRendering, TemporalError> {
        let context = reading.context;
        let mut compiled = self.compile_temporal_query(params, reading, AttrsAdmission::ReifiedScopeAdmitted).await?;
        compiled.instances.page = compiled.instances.page.unpaged();
        let compiled = compiled;
        let emptied = EmptiedEntity::of(&compiled);
        let emptied_parts = params.emptied_entity();
        let requested = requested_attributes(&compiled)?;
        let returned = ReturnedAttributes::of(&compiled.projection, &compiled.instances.attr_filter);
        let entity_ids: Vec<Identifier> = parts
            .iter()
            .filter(|part| part.local == LocalPart::Included)
            .map(|part| part.entity_id.clone())
            .collect();
        let scope = self.reader.read_scope(target, ScopeReach::Every).await?;
        let mut local_types = self.reader.entity_types(&scope, &entity_ids).await?;
        let compactor = self.engine().compactor(context);
        let compactor = EntityCompactor::new(&compactor);
        let context_names = compactor.names().await?;
        let rule = match narrowing {
            InstanceNarrowing::ByEachHolder => None,
            InstanceNarrowing::AfterTheMerge(narrowing) => Some(narrowing.rule()),
        };
        let mut rendering = MergedRendering::default();
        let mut aggregated_entities = Vec::with_capacity(parts.len());
        for EntityParts {
            entity_id,
            local,
            answered,
            keys,
        } in parts
        {
            let in_the_entity = AnsweredParts::of(&answered, compiled.window, emptied_parts);
            let mut named: Vec<EntityTypeName> = local_types.remove(&entity_id).unwrap_or_default();
            named.extend(in_the_entity.types);
            let entity_types = distinct_types(named);
            // An entity `q`, the geo-query, `datasetId` or the projection left no
            // instance to aggregate still answers when the window selects history
            // of it. One selected here that no part names a type of was deleted
            // since.
            let held = (local == LocalPart::Included && !entity_types.is_empty()) || in_the_entity.any;
            let entity = MergedEntity {
                entity_id: &entity_id,
                entity_types: &entity_types,
                local,
                restriction: rule.as_ref().map(|rule| rule.of_entity(Some(&entity_id), &entity_types)),
            };
            let answered = AnsweredInstances::within(answered, keys, compiled.window, &returned);
            let aggregated = match self.reader.query_merged_entity_aggregation(&scope, entity, &compiled, answered).await.and_then(
                |MergedAggregationOutcome { periods, shapes, refusal }| {
                    rendering.warnings.extend(refusal.map(|error| unreadable(&entity_id, error)));
                    let methods = &compiled.representation.aggr_methods;
                    ensure_aggregation_eligible(&requested, methods, &shapes, &shapes, SourceAnswers::Held)?;
                    periods
                },
            ) {
                Ok(aggregated) => aggregated,
                Err(error) if error.refuses_the_read() => return Err(error),
                Err(error) => {
                    rendering.warnings.push(unreadable(&entity_id, error));
                    continue;
                }
            };
            if compiled.representation.format.is_grouped() {
                let groups = aggregated.len() as u64;
                if groups > self.limits.aggregation_grouping_max_groups {
                    return Err(TemporalError::too_many_results(
                        groups,
                        self.limits.aggregation_grouping_max_groups,
                        ResultBound::AggregationGroups,
                    ));
                }
            }
            let selected = !aggregated.is_empty() || (emptied == EmptiedEntity::Answered && held);
            if selected {
                aggregated_entities.push((entity_id, entity_types, aggregated));
            }
        }
        // Clause 4.5.19.1: an absent period is one whole range for every stream
        // these entities answer with.
        if compiled.representation.aggr_period_duration.is_none() {
            let range = WholeRange::of_response(aggregated_entities.iter().flat_map(|(_, _, rows)| rows.iter()));
            for row in aggregated_entities.iter_mut().flat_map(|(_, _, rows)| rows.iter_mut()) {
                range.close(row);
            }
        }
        write_entities(aggregated_entities, &compiled, &compactor, &mut rendering).await?;
        Ok(rendering)
    }
}

/// Write each of `aggregated`, an entity with its types and the rows aggregated
/// of it, into `rendering` under the names of the request context.
///
/// # Errors
///
/// Returns [`TemporalError::Validation`] when two values name one group of a
/// period. An entity whose names do not resolve is a warning.
async fn write_entities(
    aggregated: Vec<(Identifier, Vec<EntityTypeName>, Vec<TemporalAggregationRow>)>,
    compiled: &CompiledTemporalQuery,
    compactor: &EntityCompactor<'_>,
    rendering: &mut MergedRendering,
) -> Result<(), TemporalError> {
    for (entity_id, entity_types, rows) in aggregated {
        match compactor.names().await {
            Ok(names) => {
                let rows = with_named_terms(rows, names)?;
                rendering.entities.push(TemporalHistory::Aggregates(aggregated_entity(
                    entity_id,
                    &entity_types,
                    &rows,
                    &compiled.representation.aggr_methods,
                    grouping_depth(compiled),
                    names,
                )));
            }
            Err(error) => rendering.warnings.push(unreadable(&entity_id, TemporalError::from(error))),
        }
    }
    Ok(())
}

/// Which of the parts the sources answered of one entity are in it.
struct AnsweredParts {
    /// The types they name.
    types: Vec<EntityTypeName>,
    /// Whether any is.
    any: bool,
}

impl AnsweredParts {
    /// Those of `answered`, for a read of `window`; `emptied` says whether a
    /// part without an instance is in the entity.
    fn of(answered: &[TemporalDocument], window: TemporalWindow, emptied: EmptiedEntity) -> AnsweredParts {
        let mut in_the_entity = AnsweredParts { types: Vec::new(), any: false };
        for answer in answered {
            if holds_data_in(answer, window) || (!answer.holds_data() && emptied == EmptiedEntity::Answered) {
                in_the_entity.any = true;
                in_the_entity.types.extend(answer.types().iter().cloned()); // clone: the part's instances move into the aggregation
            }
        }
        in_the_entity
    }
}

/// Whether the part `answer` is in the entity a read of `window` merges:
/// clauses 5.7.3.4 and 5.7.4.4 remove an Entity whose time series "does not
/// include data corresponding to the temporal query interval", and without an
/// interval every part is in it.
fn holds_data_in(answer: &TemporalDocument, window: TemporalWindow) -> bool {
    !window.interval.is_bounded() || answer.instances().any(|(_, instance)| instance.lies_within(window))
}

/// The warning of an entity, or a part of it, that could not be rendered.
fn unreadable(entity_id: &Identifier, error: TemporalError) -> TemporalQueryWarning {
    TemporalQueryWarning {
        entity_id: entity_id.clone(), // clone: the warning outlives the borrowed entity identifier.
        reason: TemporalQueryWarningReason::MergedAggregation(error),
    }
}

#[cfg(test)]
mod tests;
