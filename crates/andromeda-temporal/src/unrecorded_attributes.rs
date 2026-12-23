//! The requested Attributes of an aggregated read that nothing gathered of it
//! shows to have been recorded (clauses 5.7.3.4 and 5.7.4.4).
//!
//! An Attribute that was never recorded has no data type, so a method that reads
//! its values is defined for none of them, and a request that names it is refused.
//! This broker knows what it recorded, whichever Entity holds it, and what the
//! parts gathered show. An Attribute that is in neither may still have been
//! recorded at a source, of an Entity or at an instant the read doesn't select,
//! which only that source can say.

use crate::{
    aggregation_eligibility::counting_only,
    error::TemporalError,
    history_projection::HistoryProjection,
    port::read_scope::ScopeReach,
    service::TemporalService,
    temporal_invariant::TemporalInvariant,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, attribute_name::AttributeName};
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::projection::{attrs_selection::AttrsAdmission, returned_attributes::ReturnedAttributes};
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use iri_rs::IriBuf;
use std::{collections::HashSet, slice};

/// The Attributes a read requests that nothing shows to have been recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnrecordedAttributes {
    /// The Attributes, by their expanded names, at least one.
    pub attributes: Vec<AttributeName>,
    /// Every Attribute the read requests, these among them.
    pub requested: Vec<AttributeName>,
    /// The first method the read asks for that reads their values.
    pub method: AggrMethod,
}

impl TemporalService {
    /// The Attributes `params` names in `attrs` or keeps by `pick` that this
    /// broker never recorded in `target` and none of the parts `answered` holds;
    /// `None` when there is none, or no method asked for reads a value. `context`
    /// is the request context, whose names the aggregates carry.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Query`] when a requested name or the name of an
    /// aggregated Attribute does not expand through `context`, and
    /// [`TemporalError::Persistence`] when what was recorded cannot be read.
    pub async fn unrecorded_attributes<'h>(
        &self,
        target: &ContextTarget,
        params: &TemporalQueryParameters,
        context: &ContextSpec,
        answered: impl IntoIterator<Item = &'h TemporalHistory>,
    ) -> Result<Option<UnrecordedAttributes>, TemporalError> {
        let aggregated = params.parse_format().is_ok_and(|format| format.is_aggregated());
        let reading_a_value = params.aggr_methods.iter().flatten().copied().find(|method| !counting_only(*method));
        let Some(method) = reading_a_value.filter(|_| aggregated) else {
            return Ok(None);
        };
        let projection = self.request_projection(params, context).await?;
        let attrs = self
            .expand_attribute_names(params.attrs.as_deref().unwrap_or_default(), context, AttrsAdmission::ReifiedScopeAdmitted)
            .await?;
        let ReturnedAttributes::Named(requested) = ReturnedAttributes::of(&projection, &attrs) else {
            return Ok(None);
        };
        let answered: Vec<&TemporalHistory> = answered.into_iter().collect();
        let index = self.aggregated_index(answered.iter().copied(), context).await?;
        let answered = |attribute: &IriBuf| {
            let naming = HistoryProjection::naming(slice::from_ref(attribute));
            answered.iter().any(|part| naming.keeps_an_attribute_of(part, &index))
        };
        let named = |attribute: &&IriBuf| attribute.as_str().parse::<AttributeName>();
        let unanswered: Vec<AttributeName> = requested
            .iter()
            .filter(|attribute| !answered(attribute))
            .map(named)
            .collect::<Result<_, _>>()
            .map_err(TemporalInvariant::ExpandedAttributeName)?;
        if unanswered.is_empty() {
            return Ok(None);
        }
        let scope = self.reader.read_scope(target, ScopeReach::Every).await?;
        let recorded = self.reader.recorded_attribute_shapes(&scope, &unanswered).await?;
        let attributes: Vec<AttributeName> = unanswered
            .into_iter()
            .filter(|attribute| recorded.get(attribute).is_none_or(HashSet::is_empty))
            .collect();
        if attributes.is_empty() {
            return Ok(None);
        }
        let requested = requested
            .iter()
            .map(named)
            .collect::<Result<_, _>>()
            .map_err(TemporalInvariant::ExpandedAttributeName)?;
        Ok(Some(UnrecordedAttributes { attributes, requested, method }))
    }
}

#[cfg(test)]
mod tests;
