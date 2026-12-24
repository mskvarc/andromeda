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
//!
//! What selects an entity is an instance of a named attribute in the interval
//! in any of its parts (step S1), whatever its `datasetId` and whether or not it
//! meets `q` and the geo-query alone: clause 5.7.4.4 leaves instances out once
//! the entities are selected, at step S8 those of the datasets a query does not
//! name and at the last step those the restrictions leave out, and never the
//! Entity. The entities the parts select are therefore read off the parts
//! themselves, before any is narrowed.

use crate::{error::TemporalError, history_projection::HistoryProjection, service::TemporalService};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::{projection::attrs_selection::AttrsAdmission, temporal::scope_standing::ScopeStanding};
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use iri_rs::IriBuf;
use std::collections::HashSet;

impl TemporalService {
    /// The entities of the unmerged `parts` that the `attrs` of `params`
    /// selects by one of them: those a part of which names an attribute of the
    /// list with an instance in the window of `params`, one whose every instance
    /// lies past the cut of its page included; none when the query has no list.
    /// `context` is the request context, whose names the aggregates carry.
    ///
    /// Naming `scope` keeps the Scope of a selected Entity and selects none, as
    /// the store reads the list: step S1 looks for the instances of Attributes,
    /// and clause 4.5.6 names the Scope beside them.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Query`] when a name of the list, or the name of
    /// an aggregated attribute, does not expand through `context`, and when the
    /// window cannot be read back, which validation has already ruled out.
    pub async fn selected_by_a_part<'h>(
        &self,
        parts: impl IntoIterator<Item = &'h TemporalHistory>,
        params: &TemporalQueryParameters,
        context: &ContextSpec,
    ) -> Result<HashSet<Identifier>, TemporalError> {
        let Some(attrs) = self.attribute_list(params, context).await? else {
            return Ok(HashSet::new());
        };
        let window = params.window()?;
        let parts: Vec<&TemporalHistory> = parts.into_iter().collect();
        let index = self.aggregated_index(parts.iter().copied(), context).await?;
        let selection = HistoryProjection::naming(&attrs);
        Ok(parts
            .into_iter()
            .filter(|part| selection.keeps_an_attribute_within(part, &index, window))
            .filter_map(TemporalHistory::id)
            .cloned() // clone: the parts are merged once the entities are known
            .collect())
    }

    /// Reduce each of the merged `histories` to the attributes the `attrs` of
    /// `params` names, and leave out one that holds none of them; `context` is
    /// the request context, whose names the aggregates carry.
    ///
    /// The entities `selected` names stay whatever they hold: the list selected
    /// them by a part, which a page cut before the first instance of a named
    /// attribute (clause 6.3.10), a filter or the `datasetId`s of the query may
    /// have left without one.
    ///
    /// # Errors
    ///
    /// As for [`TemporalService::selected_by_a_part`].
    pub async fn select_by_attributes(
        &self,
        histories: &mut Vec<TemporalHistory>,
        params: &TemporalQueryParameters,
        context: &ContextSpec,
        selected: &HashSet<Identifier>,
    ) -> Result<(), TemporalError> {
        let Some(attrs) = self.attribute_list(params, context).await? else {
            return Ok(());
        };
        let index = self.aggregated_index(histories.iter(), context).await?;
        let selection = HistoryProjection::naming(&attrs);
        histories.retain_mut(|history| {
            selection.reduce(history, &index);
            selection.keeps_an_attribute_of(history, &index) || history.id().is_some_and(|entity_id| selected.contains(entity_id))
        });
        Ok(())
    }

    /// Whether the `attrs`, `pick` and `omit` of `params` leave an evolution its
    /// Scope, `context` being the request context.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Query`] when a name of a list does not expand, and
    /// [`TemporalError::JsonLd`] when it cannot be expanded against `context`.
    pub async fn scope_standing(&self, params: &TemporalQueryParameters, context: &ContextSpec) -> Result<ScopeStanding, TemporalError> {
        if let Some(attrs) = self.attribute_list(params, context).await?
            && HistoryProjection::naming(&attrs).scope() == ScopeStanding::LeftOut
        {
            return Ok(ScopeStanding::LeftOut);
        }
        let projection = self.request_projection(params, context).await?;
        Ok(HistoryProjection::of(&projection).scope())
    }

    /// Whether a read of `params` whose filters are decided over the gathered parts
    /// of its entities (clause 5.7.4.4) has a use for their Scope, `context` being
    /// the request context: a Scope query reads it whatever the lists keep, and an
    /// aggregate has none.
    ///
    /// # Errors
    ///
    /// As [`TemporalService::scope_standing`].
    pub async fn gathered_scope(&self, params: &TemporalQueryParameters, context: &ContextSpec) -> Result<ScopeStanding, TemporalError> {
        if params.scope_q.is_some() {
            return Ok(ScopeStanding::Kept);
        }
        if params.selected_format().is_aggregated() {
            return Ok(ScopeStanding::LeftOut);
        }
        self.scope_standing(params, context).await
    }

    /// The expanded names of the `attrs` of `params`; `None` without a list.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Query`] when a name does not expand.
    async fn attribute_list(&self, params: &TemporalQueryParameters, context: &ContextSpec) -> Result<Option<Vec<IriBuf>>, TemporalError> {
        let Some(names) = params.attrs.as_deref().filter(|names| !names.is_empty()) else {
            return Ok(None);
        };
        self.expand_attribute_names(names, context, AttrsAdmission::ReifiedScopeAdmitted)
            .await
            .map(Some)
    }
}

#[cfg(test)]
mod tests;
