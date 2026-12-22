//! The `attrs` list of a query, applied to the merged Temporal Evolutions
//! (clause 5.7.4.4).
//!
//! Clause 5.7.4.3 gives the list two roles: the names "of which at least one
//! shall exist in order for an Entity to be selected, and also used as query
//! projection attributes". The store applies both to the history this broker
//! holds, but a split query is forwarded without the list, since no source can
//! tell what another part of an entity holds. A merged evolution is therefore
//! judged and reduced here, after the `q`, geo and Scope filters read the
//! attributes the list leaves out and before `lastN`, the page and the count.

use crate::{
    error::TemporalError,
    history_projection::{HistoryProjection, aggregated_names},
    service::TemporalService,
};
use andromeda_jsonld::{context_spec::ContextSpec, term_expansion::ContextualExpander};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::projection::{attribute_iri_index::AttributeIriIndex, attrs_selection::AttrsAdmission};
use andromeda_ngsi_ld_render::temporal::entity::is_scope_attribute;
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use std::collections::HashSet;

impl TemporalService {
    /// Reduce each of the merged `histories` to the attributes the `attrs` of
    /// `params` names, and leave out one that holds none of them; `context` is
    /// the request context, whose names the aggregates carry.
    ///
    /// The entities `selected_here` names were selected by the list in the
    /// store and stay whatever they hold: a page cut before the first instance
    /// of a named attribute answers its entity without it (clause 6.3.10).
    ///
    /// Under a `datasetId` a source answers the instances of the datasets it
    /// names alone, and step S8 of clause 5.7.4.4 removes attributes, never the
    /// Entity. An evolution holding no named attribute may then hold one in
    /// another dataset, so it stays, reduced to its `id` and `type`.
    ///
    /// Naming `scope` keeps the Scope of a selected Entity and selects none, as
    /// the store reads the list: step S1 looks for the instances of Attributes,
    /// and clause 4.5.6 names the Scope beside them.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Query`] when a name of the list, or the name of
    /// an aggregated attribute, does not expand through `context`.
    pub async fn select_by_attributes(
        &self,
        histories: &mut Vec<TemporalHistory>,
        params: &TemporalQueryParameters,
        context: &ContextSpec,
        selected_here: &HashSet<Identifier>,
    ) -> Result<(), TemporalError> {
        let Some(names) = params.attrs.as_deref().filter(|names| !names.is_empty()) else {
            return Ok(());
        };
        let attrs = self.expand_attribute_names(names, context, AttrsAdmission::ReifiedScopeAdmitted).await?;
        let prepared = self.engine().prepare_term_context(context);
        let expander = ContextualExpander::new(self.engine(), &prepared);
        let index = AttributeIriIndex::of_keys(aggregated_names(histories), &expander).await?;
        let selection = HistoryProjection::naming(&attrs);
        let every_dataset = params.dataset_id.as_deref().is_none_or(<[_]>::is_empty);
        histories.retain_mut(|history| {
            selection.reduce(history, &index);
            holds_an_attribute(history) || !every_dataset || history.id().is_some_and(|entity_id| selected_here.contains(entity_id))
        });
        Ok(())
    }
}

/// Whether `history` holds an attribute, one whose every instance lies past the
/// cut of its page included; the reified Scope is none.
fn holds_an_attribute(history: &TemporalHistory) -> bool {
    match history {
        TemporalHistory::Instances(document) => document
            .entity()
            .attributes()
            .keys()
            .chain(document.emptied().keys())
            .any(|name| !is_scope_attribute(name)),
        TemporalHistory::Aggregates(entity) => !entity.is_empty(),
    }
}

#[cfg(test)]
mod tests;
