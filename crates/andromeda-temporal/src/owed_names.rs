//! The names of the Attributes the pages of a `lastN` still owe instances, and what
//! one page serves of each (clauses 5.7.3.4 and 6.3.10).
//!
//! The request that continues a page names an Attribute as the client does, under the
//! `@context` it sends again. Every holder's instances carry the expanded name, and an
//! aggregate the name of the request context.

use crate::{error::TemporalError, service::TemporalService, temporal_invariant::TemporalInvariant};
use andromeda_jsonld::{context_spec::ContextSpec, term_expansion::ContextualExpander};
use andromeda_ngsi_ld_compaction::entity_compactor::EntityCompactor;
use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, attribute_name::AttributeName, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::{
    aggregated_entity::{AggregateValue, AggregatedAttribute, AggregatedTriple, AggregatedValues},
    temporal_document::TemporalDocument,
    temporal_history::TemporalHistory,
};
use andromeda_ngsi_ld_query::{
    projection::{attribute_iri_index::AttributeIriIndex, attrs_selection::AttrsAdmission},
    temporal::owed_instances::OwedInstances,
};
use andromeda_ngsi_ld_request::error::ParameterError;
use chrono::{DateTime, Utc};
use std::collections::HashMap;

/// What a page serves of one Attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServedInstances {
    /// How many instances of it, `None` where an aggregate has no `totalCount` that
    /// says so.
    pub served: Option<u64>,
    /// Whether the history holds more of it past the page.
    pub past: bool,
}

impl ServedInstances {
    /// An Attribute the page names and nothing is known of yet.
    const NONE: ServedInstances = ServedInstances { served: Some(0), past: false };

    /// Count `instances` more, served by the page or past it.
    fn count(&mut self, instances: Option<u64>, on_the_page: bool) {
        if on_the_page {
            self.served = self.served.zip(instances).map(|(held, more)| held.saturating_add(more));
        } else {
            self.past = true;
        }
    }
}

impl TemporalService {
    /// `owed`, what a retrieval of `attrs` was told its earlier pages left owed, with
    /// every Attribute named by the name `context` expands to.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Query`] when a name does not expand through `context`,
    /// and [`TemporalError::Request`] when the list names an Attribute `attrs` leaves
    /// out, which no page of the retrieval owes anything.
    pub async fn expanded_owed(&self, owed: OwedInstances, attrs: Option<&[AttributeName]>, context: &ContextSpec) -> Result<OwedInstances, TemporalError> {
        let prepared = self.engine().prepare_term_context(context);
        let expander = ContextualExpander::new(self.engine(), &prepared);
        let index = AttributeIriIndex::of_keys(owed.attributes().into_iter().map(AttributeName::as_str), &expander).await?;
        let owed = owed
            .renamed(|name| match index.expanded(name.as_str()) {
                Some(iri) => iri.as_str().parse(),
                None => Ok(name.clone()), // clone: a name the context leaves as it is stays the client's
            })
            .map_err(TemporalInvariant::ExpandedAttributeName)?;
        if let Some(attrs) = attrs {
            let attrs = self.expand_attribute_names(attrs, context, AttrsAdmission::AttributeNamesOnly).await?;
            if owed.attributes().iter().any(|name| !attrs.iter().any(|asked| asked.as_str() == name.as_str())) {
                return Err(ParameterError::PageLastNMisfit.into());
            }
        }
        Ok(owed)
    }

    /// `owed`, whose names are expanded, with every Attribute named as `context` names
    /// it.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Rendering`] when `context` cannot be read for the
    /// names.
    pub async fn written_owed(&self, owed: OwedInstances, context: &ContextSpec) -> Result<OwedInstances, TemporalError> {
        let compactor = self.engine().compactor(context);
        let compactor = EntityCompactor::new(&compactor);
        let names = compactor.names().await?;
        owed.renamed(|name| names.compact_attr_iri(name.as_str()).parse())
            .map_err(|error| TemporalInvariant::ExpandedAttributeName(error).into())
    }

    /// What a page that ends where `admits` does serves of each Attribute `history`
    /// names, by the expanded name. `context` is the request context, whose names the
    /// aggregates carry.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Query`] when the name of an aggregated Attribute does
    /// not expand through `context`.
    pub async fn served_instances(
        &self,
        history: &TemporalHistory,
        timeproperty: TimeProp,
        admits: impl Fn(DateTime<Utc>) -> bool + Send + Sync,
        context: &ContextSpec,
    ) -> Result<HashMap<AttributeName, ServedInstances>, TemporalError> {
        let mut served = HashMap::new();
        let entity = match history {
            TemporalHistory::Instances(document) => {
                count_instances(&mut served, document, timeproperty, admits);
                return Ok(served);
            }
            TemporalHistory::Aggregates(entity) => entity,
        };
        let index = self.aggregated_index([history].into_iter(), context).await?;
        for (name, aggregated) in &entity.attrs {
            let expanded = match index.expanded(name.as_str()) {
                Some(expanded) => expanded.as_str().parse().map_err(TemporalInvariant::ExpandedAttributeName)?,
                None => name.clone(), // clone: a name the context leaves as it is counts under itself
            };
            let count = served.entry(expanded).or_insert(ServedInstances::NONE);
            for stream in aggregated {
                count_periods(count, stream, &admits);
            }
        }
        Ok(served)
    }
}

/// Count into `served` the instances of `document` placed on `timeproperty`, and none
/// of an Attribute it names without one.
fn count_instances(
    served: &mut HashMap<AttributeName, ServedInstances>,
    document: &TemporalDocument,
    timeproperty: TimeProp,
    admits: impl Fn(DateTime<Utc>) -> bool,
) {
    // clone: the counts outlive the history they are read from
    for name in document.named_attributes() {
        served.entry(name.clone()).or_insert(ServedInstances::NONE);
    }
    let placed = document
        .axis_instances()
        .filter_map(|(name, instance)| Some((name, instance.instant_on(timeproperty)?)));
    for (name, instant) in placed {
        served.entry(name.clone()).or_insert(ServedInstances::NONE).count(Some(1), admits(instant));
    }
}

/// Count into `count` the instances the `totalCount` of `aggregated` counts over each
/// of its periods. A period is on the page with both of its ends.
fn count_periods(count: &mut ServedInstances, aggregated: &AggregatedAttribute, admits: impl Fn(DateTime<Utc>) -> bool) {
    let counted = aggregated.aggregates.iter().find(|aggregate| aggregate.method == AggrMethod::TotalCount);
    for period in &aggregated.periods {
        let instances = counted.and_then(|counted| match &counted.values {
            AggregatedValues::Triples(triples) => triples.iter().find(|triple| triple.period == *period).and_then(instances_of),
            AggregatedValues::Grouped(_) => None,
        });
        count.count(instances, admits(period.start) && admits(period.end));
    }
}

/// The number of instances `counted`, a triple of a `totalCount`, says.
fn instances_of(counted: &AggregatedTriple) -> Option<u64> {
    match &counted.value {
        AggregateValue::Count(count) => u64::try_from(*count).ok(),
        AggregateValue::Number(number) => number.scaled_ceiling(0).and_then(|count| u64::try_from(count).ok()),
        AggregateValue::Text(_) | AggregateValue::Boolean(_) | AggregateValue::Instant(_) => None,
    }
}

#[cfg(test)]
mod tests;
