//! Narrowing the part of an entity one Context Source holds as the source would have
//! (clause 5.7.4.4).
//!
//! Where a query is not split, each holder applies its filters to its own part. A
//! source that is read past its first answer is asked for the history of the entities
//! it selected without the filters, since one it selected by an instance on the first
//! page is not selected by the rest. What `q` and the geo-query leave out of the
//! instances of the Attributes they name is then left out here, over the whole part
//! of that source alone, by the rule the merged entity of a split query is narrowed
//! by. The filters read Attributes the query does not list too, which leave the part
//! last. The instances of a dataset it does not name stay: the versions of the merged
//! entity are settled before its datasets are kept.

use crate::{
    answered_evolution::AnsweredEvolution,
    error::TemporalError,
    hop_targets::{HopReading, HopTargets},
    query_reading::QueryReading,
    service::TemporalService,
    split_narrowing::SplitNarrowing,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::{
    projection::attrs_selection::AttrsAdmission,
    split_filter::{LeafTruths, SplitFilter},
    temporal::contributed_entities::{ContributedEntities, ContributedRendering},
};
use andromeda_ngsi_ld_query_evaluation::split_filter::leaf_truths;
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use std::collections::HashMap;

impl TemporalService {
    /// Leave out of `part`, the whole history one source holds of entities it selected
    /// by `params`, what the source leaves out of an answer to `params`: the instances
    /// that do not meet the filters and those of Attributes the query does not list. An
    /// entity without an instance of a listed Attribute is none the source answers.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when the query does not compile, the context does not
    /// resolve, or an entity a hop reaches cannot be read.
    pub async fn narrow_as_its_holder(
        &self,
        target: &ContextTarget,
        params: &AdmittedTemporalRequest,
        reading: QueryReading<'_>,
        part: &mut Vec<TemporalHistory>,
    ) -> Result<(), TemporalError> {
        let compiled = self.compile_temporal_query(params, reading, AttrsAdmission::ReifiedScopeAdmitted).await?;
        let filter = SplitFilter::of(&compiled.entities);
        let documents: Vec<&TemporalDocument> = part.iter().filter_map(TemporalHistory::instances).collect();
        let hops = filter.hop_relationships();
        let hop_reading = if hops.is_empty() {
            HopReading::default()
        } else {
            self.read_hop_targets(target, params, reading, (&hops, &filter.hop_reads()), &documents).await?
        };
        let linked = HopTargets::of(&hop_reading, compiled.window);
        let truths: HashMap<Identifier, LeafTruths> = documents
            .iter()
            .filter_map(|document| {
                let entity_id = document.id()?.clone(); // clone: the truths outlive the borrow of the part they are of
                Some((entity_id, leaf_truths(&filter, &AnsweredEvolution::of(document, compiled.window), &linked)))
            })
            .collect();
        let listed = compiled.instances.attr_filter.clone(); // clone: the narrowing takes the query
        let is_listed = |name: &AttributeName| listed.is_empty() || listed.iter().any(|listed| listed.as_str() == name.as_str());
        part.retain(|history| {
            history
                .instances()
                .is_none_or(|document| document.axis_instances().any(|(name, _)| is_listed(name)))
        });
        let judged = ContributedEntities::new(truths.keys().cloned(), ContributedRendering::Local);
        SplitNarrowing::new(compiled, hop_reading, (truths, HashMap::new())).narrow(part, &judged);
        for history in part.iter_mut() {
            if let TemporalHistory::Instances(document) = history {
                document.retain_attributes(|name| name.is_scope() || is_listed(name));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
