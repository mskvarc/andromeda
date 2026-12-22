//! The aggregates of a Context Source that leave a requested attribute
//! unjudged (clauses 5.7.3.4 and 5.7.4.4).
//!
//! Clause 5.7.4.4 refuses a request one of whose requested Attributes "is not
//! eligible for at least one of the aggregation methods", and the value shapes
//! that decide it are not in an aggregate. A source is told neither `pick` nor,
//! of a split query, `attrs`, so instead of refusing it answers no value for a
//! period whose instances the method is not defined for. The standard
//! deviation of a single number has no value either, and its attribute is
//! eligible, so an aggregate lacking a value settles nothing: the instances
//! behind it do.

use crate::{aggregation_eligibility::counting_only, error::TemporalError, service::TemporalService};
use andromeda_jsonld::{context_spec::ContextSpec, term_expansion::ContextualExpander};
use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::{aggregated_entity::AggregatedAttribute, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::projection::{attribute_iri_index::AttributeIriIndex, attrs_selection::AttrsAdmission, returned_attributes::ReturnedAttributes};
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;

impl TemporalService {
    /// The entities of `answered` whose aggregates lack a value of a method
    /// `params` asks for, of an attribute it names in `attrs` or `pick`;
    /// `context` is the request context, whose names the aggregates carry.
    ///
    /// The methods that only count are defined for every attribute, and an
    /// entity answered with its instances is judged by them.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Query`] when a requested name or the name of an
    /// aggregated attribute does not expand through `context`.
    pub async fn unjudged_aggregates<'h>(
        &self,
        answered: impl IntoIterator<Item = &'h TemporalHistory>,
        params: &TemporalQueryParameters,
        context: &ContextSpec,
    ) -> Result<Vec<Identifier>, TemporalError> {
        let methods: Vec<AggrMethod> = params.aggr_methods.iter().flatten().copied().filter(|method| !counting_only(*method)).collect();
        let lacking: Vec<(&Identifier, &AttributeName)> = answered
            .into_iter()
            .filter_map(|history| match history {
                TemporalHistory::Aggregates(entity) => Some(entity),
                TemporalHistory::Instances(_) => None,
            })
            .flat_map(|entity| entity.attrs.iter().map(|(name, instances)| (&entity.id, name, instances)))
            .filter(|(_, _, instances)| lack_a_value(instances, &methods))
            .map(|(id, name, _)| (id, name))
            .collect();
        if lacking.is_empty() {
            return Ok(Vec::new());
        }
        let projection = self.request_projection(params, context).await?;
        let attrs = self
            .expand_attribute_names(params.attrs.as_deref().unwrap_or_default(), context, AttrsAdmission::ReifiedScopeAdmitted)
            .await?;
        let ReturnedAttributes::Named(requested) = ReturnedAttributes::of(&projection, &attrs) else {
            return Ok(Vec::new());
        };
        let prepared = self.engine().prepare_term_context(context);
        let expander = ContextualExpander::new(self.engine(), &prepared);
        let index = AttributeIriIndex::of_keys(lacking.iter().map(|(_, name)| name.as_str()), &expander).await?;
        let mut unjudged: Vec<Identifier> = lacking
            .into_iter()
            .filter(|(_, name)| index.expanded(name.as_str()).is_some_and(|iri| requested.contains(&iri)))
            .map(|(id, _)| id.clone()) // clone: the list outlives the answers it is read from
            .collect();
        unjudged.dedup();
        Ok(unjudged)
    }
}

/// Whether one of `methods` obtained no value for a period of one of the
/// `instances` of an attribute.
fn lack_a_value(instances: &[AggregatedAttribute], methods: &[AggrMethod]) -> bool {
    instances.iter().any(|instance| methods.iter().any(|method| instance.lacks_value_of(*method)))
}

#[cfg(test)]
mod tests;
