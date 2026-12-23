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
use andromeda_ngsi_ld_entity::document::instance_document::InstanceDocument;
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::{
    projection::{attribute_iri_index::AttributeIriIndex, expanded_projection::ExpandedProjection},
    temporal::window::TemporalWindow,
};
use andromeda_ngsi_ld_vocabulary::expanded::properties as expanded_properties;
use iri_rs::IriBuf;

/// The members one read keeps, applied to the histories it gathered.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HistoryProjection<'p> {
    /// The list the read states for the entities it answers with.
    list: ListInForce<'p>,
    /// Whether the list keeps the reified Scope.
    scope: ScopeStanding,
}

/// Whether a list keeps the reified Scope of a Temporal Evolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScopeStanding {
    /// The Scope stays.
    Kept,
    /// The Scope goes.
    LeftOut,
}

impl ScopeStanding {
    /// The standing of the Scope under `list`, which names it by its keyword.
    fn under(list: &ListInForce<'_>) -> ScopeStanding {
        if list.keeps_keyword(Keyword::Scope) {
            ScopeStanding::Kept
        } else {
            ScopeStanding::LeftOut
        }
    }

    /// The standing of the Scope under an `attrs` list of the expanded names
    /// `attrs`, which names it as the Property it is in the temporal
    /// representation (clause 4.18); an empty list leaves nothing out.
    fn named_by(attrs: &[IriBuf]) -> ScopeStanding {
        if attrs.is_empty() || attrs.iter().any(|iri| iri.as_str() == expanded_properties::SCOPE.as_str()) {
            ScopeStanding::Kept
        } else {
            ScopeStanding::LeftOut
        }
    }
}

impl<'p> HistoryProjection<'p> {
    /// The projection `projection` states.
    pub(crate) fn of(projection: &'p ExpandedProjection) -> HistoryProjection<'p> {
        let list = ListInForce::of(Some(projection), &[]);
        HistoryProjection {
            scope: ScopeStanding::under(&list),
            list,
        }
    }

    /// The projection the expanded names of an `attrs` list make, which
    /// clauses 5.7.3.3 and 5.7.4.3 use "as query projection attributes".
    ///
    /// Clause 4.18 makes the Scope a Property in the temporal representation,
    /// so the list keeps it by naming it (annex C, clause C.5.16).
    pub(crate) fn naming(attrs: &'p [IriBuf]) -> HistoryProjection<'p> {
        HistoryProjection {
            list: ListInForce::of(None, attrs),
            scope: ScopeStanding::named_by(attrs),
        }
    }

    /// Reduce `history` to the Attributes the projection keeps.
    ///
    /// Instances are keyed by the expanded name of their Attribute, and
    /// aggregates by the name the request context gives it, which `index`
    /// expands. The reified Scope of a Temporal Evolution goes by the `scope`
    /// keyword (clause 4.18), never by an Attribute name.
    pub(crate) fn reduce(&self, history: &mut TemporalHistory, index: &AttributeIriIndex) {
        match history {
            TemporalHistory::Instances(document) => {
                let expanded = AttributeIriIndex::default();
                document.retain_attributes(|name| {
                    if name.is_scope() {
                        self.scope == ScopeStanding::Kept
                    } else {
                        self.list.returns_attribute(name.as_str(), &expanded)
                    }
                });
            }
            TemporalHistory::Aggregates(entity) => entity.retain_attributes(|name| self.list.returns_attribute(name.as_str(), index)),
        }
    }

    /// Whether the projection keeps the Attribute of the expanded name
    /// `attribute`.
    pub(crate) fn keeps_the_attribute(&self, attribute: &IriBuf) -> bool {
        self.list.returns_attribute(attribute.as_str(), &AttributeIriIndex::default())
    }

    /// Whether `history` holds an Attribute the projection keeps, one whose
    /// every instance lies past the cut of its page (clause 6.3.10) included;
    /// the reified Scope is none.
    pub(crate) fn keeps_an_attribute_of(&self, history: &TemporalHistory, index: &AttributeIriIndex) -> bool {
        self.keeps_an_attribute(history, index, |_| true)
    }

    /// Whether `history` holds an Attribute the projection keeps that has an
    /// instance in `window`, as [`HistoryProjection::keeps_an_attribute_of`]
    /// reads it: one past the cut is in the window the page was cut from, and an
    /// aggregate is of the instances of one.
    pub(crate) fn keeps_an_attribute_within(&self, history: &TemporalHistory, index: &AttributeIriIndex, window: TemporalWindow) -> bool {
        self.keeps_an_attribute(history, index, |instances| {
            !window.interval.is_bounded() || instances.is_empty() || instances.iter().any(|instance| instance.lies_within(window))
        })
    }

    /// Whether `history` holds an Attribute the projection keeps whose instances
    /// `counts` admits, none of them where all lie past the cut of the page.
    fn keeps_an_attribute(&self, history: &TemporalHistory, index: &AttributeIriIndex, counts: impl Fn(&[InstanceDocument]) -> bool) -> bool {
        match history {
            TemporalHistory::Instances(document) => {
                let expanded = AttributeIriIndex::default();
                let held = document.entity().attributes().iter().map(|(name, member)| (name, member.instances()));
                let past_the_cut = document.emptied().keys().map(|name| (name, [].as_slice()));
                held.chain(past_the_cut)
                    .any(|(name, instances)| !name.is_scope() && self.list.returns_attribute(name.as_str(), &expanded) && counts(instances))
            }
            TemporalHistory::Aggregates(entity) => entity.attrs.keys().any(|name| self.list.returns_attribute(name.as_str(), index)),
        }
    }

    /// Whether the projection leaves `history` an Entity member to write.
    ///
    /// `history` holds the Attributes the projection keeps and no other, so
    /// one still held is a member, one without an instance on the page included.
    pub(crate) fn leaves_members(&self, history: &TemporalHistory) -> bool {
        let holds_members = match history {
            TemporalHistory::Instances(document) => {
                !document.entity().attributes().is_empty() || !document.emptied().is_empty() || !document.system_times().is_empty()
            }
            TemporalHistory::Aggregates(entity) => !entity.is_empty(),
        };
        self.list.keeps_keyword(Keyword::Id) || self.list.keeps_keyword(Keyword::Type) || holds_members
    }
}

/// The names the aggregated histories of `histories` carry.
fn aggregated_names<'h>(histories: impl IntoIterator<Item = &'h TemporalHistory>) -> impl Iterator<Item = &'h str> {
    histories
        .into_iter()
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
        let index = self.aggregated_index(histories.iter(), context).await?;
        let projection = HistoryProjection::of(projection);
        histories.retain_mut(|history| {
            projection.reduce(history, &index);
            projection.leaves_members(history)
        });
        Ok(())
    }

    /// What `context` expands the names of the aggregated ones of `histories`
    /// to.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Query`] when a name does not expand.
    pub(crate) async fn aggregated_index<'h>(
        &self,
        histories: impl Iterator<Item = &'h TemporalHistory>,
        context: &ContextSpec,
    ) -> Result<AttributeIriIndex, TemporalError> {
        let names: Vec<&str> = aggregated_names(histories).collect();
        let prepared = self.engine().prepare_term_context(context);
        let expander = ContextualExpander::new(self.engine(), &prepared);
        Ok(AttributeIriIndex::of_keys(names, &expander).await?)
    }
}

#[cfg(test)]
mod tests;
