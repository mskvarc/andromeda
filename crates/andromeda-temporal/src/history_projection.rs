//! The clause 4.21 projection of the Temporal Evolutions a read gathered.
//!
//! Clauses 5.7.3.5 and 5.7.4.5 reduce "every Entity within the payload body"
//! to the members `pick` and `omit` define, whatever its representation. The
//! store reads no other Attribute of the history this broker holds, but a
//! Context Source is not asked to reduce its part: a filter decided over the
//! gathered parts may read an Attribute the response leaves out (clause
//! 5.7.4.4). A merged history is therefore reduced here, after those filters
//! and before `lastN`, the page and the count read it.
//!
//! An evolution the projection leaves no member is no evolution at all: a
//! retrieval of it answers `ResourceNotFound` (clause 5.7.3.4) and a query
//! leaves it out. `@context` is a JSON-LD transport concern rather than an
//! Entity member (clause 5.2.4), so it does not keep an evolution alive.

use crate::{error::TemporalError, service::TemporalService};
use andromeda_jsonld::{context_spec::ContextSpec, term_expansion::ContextualExpander};
use andromeda_linked_retrieval::{keyword::Keyword, narrowing::list::ListInForce};
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::projection::{attribute_iri_index::AttributeIriIndex, expanded_projection::ExpandedProjection};
use andromeda_ngsi_ld_render::temporal::entity::is_scope_attribute;

/// The projection of one read, applied to the histories it gathered.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HistoryProjection<'p> {
    /// The list the projection states for the entities the read answers with.
    list: ListInForce<'p>,
}

impl<'p> HistoryProjection<'p> {
    /// The projection `projection` states.
    pub(crate) fn of(projection: &'p ExpandedProjection) -> HistoryProjection<'p> {
        HistoryProjection {
            list: ListInForce::of(Some(projection), &[]),
        }
    }

    /// Reduce `history` to the Attributes the projection keeps.
    ///
    /// Instances are keyed by the expanded name of their Attribute, and
    /// aggregates by the name the request context gives it, which `index`
    /// expands. The reified Scope of a Temporal Evolution goes by the `scope`
    /// keyword (clause 4.18), never by an Attribute name.
    fn reduce(&self, history: &mut TemporalHistory, index: &AttributeIriIndex) {
        match history {
            TemporalHistory::Instances(document) => {
                let expanded = AttributeIriIndex::default();
                document.retain_attributes(|name| {
                    if is_scope_attribute(name) {
                        self.list.keeps_keyword(Keyword::Scope)
                    } else {
                        self.list.returns_attribute(name.as_str(), &expanded)
                    }
                });
            }
            TemporalHistory::Aggregates(entity) => entity.retain_attributes(|name| self.list.returns_attribute(name.as_str(), index)),
        }
    }

    /// Whether the projection leaves `history` an Entity member to write.
    ///
    /// `history` holds the Attributes the projection keeps and no other, so
    /// one still held is a member.
    pub(crate) fn leaves_members(&self, history: &TemporalHistory) -> bool {
        let holds_members = match history {
            TemporalHistory::Instances(document) => !document.entity().attributes().is_empty() || !document.system_times().is_empty(),
            TemporalHistory::Aggregates(entity) => !entity.is_empty(),
        };
        self.list.keeps_keyword(Keyword::Id) || self.list.keeps_keyword(Keyword::Type) || holds_members
    }
}

/// The names the aggregated histories of `histories` carry.
fn aggregated_names(histories: &[TemporalHistory]) -> impl Iterator<Item = &str> {
    histories
        .iter()
        .filter_map(|history| match history {
            TemporalHistory::Aggregates(entity) => Some(entity.attrs.keys()),
            TemporalHistory::Instances(_) => None,
        })
        .flatten()
        .map(AttributeName::as_str)
}

impl TemporalService {
    /// Reduce each of the merged `histories` to the members `projection`
    /// keeps, and leave out one it leaves no member; `context` is the request
    /// context, whose names the aggregates carry.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Query`] when the name of an aggregated
    /// Attribute does not expand through `context`.
    pub async fn project_histories(
        &self,
        histories: &mut Vec<TemporalHistory>,
        projection: &ExpandedProjection,
        context: &ContextSpec,
    ) -> Result<(), TemporalError> {
        if projection.is_empty() {
            return Ok(());
        }
        let prepared = self.engine().prepare_term_context(context);
        let expander = ContextualExpander::new(self.engine(), &prepared);
        let index = AttributeIriIndex::of_keys(aggregated_names(histories), &expander).await?;
        let projection = HistoryProjection::of(projection);
        histories.retain_mut(|history| {
            projection.reduce(history, &index);
            projection.leaves_members(history)
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests;
