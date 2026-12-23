//! The entities of a distributed query aggregated at this broker, taking their
//! place in the merge (clause 5.7.4.4).

use crate::temporal::{
    query::{keyed_local_parts::with_streams_past_the_page, merged_history::MergedTemporalHistory},
    whole_range_cut::without_periods,
};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use std::{collections::HashSet, mem};

/// The entities aggregated at this broker, which replace whatever the merge
/// made of their holders' parts.
#[derive(Default)]
pub(crate) struct HubAggregates {
    /// The identifiers of the entities aggregated here.
    pub(super) ids: HashSet<Identifier>,
    /// The identifiers of the entities a source holds and did not aggregate.
    pub(super) unaggregated: HashSet<Identifier>,
    /// Their aggregated representations.
    pub(super) entities: Vec<TemporalHistory>,
    /// The clause 6.3.17 warnings of the second round, and the entities that
    /// could not be aggregated.
    pub(super) warnings: Vec<NgsiLdWarning>,
}

impl HubAggregates {
    /// Whether the entity `entity_id` is aggregated here.
    pub(super) fn holds(&self, entity_id: &Identifier) -> bool {
        self.ids.contains(entity_id)
    }

    /// Name with the entities aggregated here over a part of the window the
    /// Attributes `merged` holds aggregates of, which may have nothing in that part.
    /// One that has nothing in it at all stands with them alone.
    pub(super) fn name_what_is_past_the_page(&mut self, merged: &MergedTemporalHistory) {
        for entity in &merged.entities {
            // The instances that stand for an entity its source did not aggregate name
            // nothing: it is on the page that has something of it.
            if entity.instances().is_some() || !entity.id().is_some_and(|entity_id| self.ids.contains(entity_id)) {
                continue;
            }
            let mut named = entity.clone(); // clone: the merge is replaced by what is aggregated here once it is read
            without_periods(&mut named);
            match self.entities.iter_mut().find(|aggregated| aggregated.id() == entity.id()) {
                Some(aggregated) => {
                    let over_the_page = mem::replace(aggregated, named);
                    with_streams_past_the_page(aggregated, over_the_page);
                }
                None => self.entities.push(named),
            }
        }
    }

    /// Put the entities aggregated here in place of what the merge made of
    /// them. The instances that only told of an unaggregated entity are no
    /// aggregate, so one that could not be aggregated here either leaves,
    /// unless a source gave an aggregate of it.
    pub(crate) fn replace_in(self, merged: &mut MergedTemporalHistory) {
        let HubAggregates {
            ids,
            unaggregated,
            entities,
            warnings,
        } = self;
        merged.entities.retain(|entity| {
            entity.id().is_none_or(|id| {
                let aggregated = match entity {
                    TemporalHistory::Instances(_) => false,
                    TemporalHistory::Aggregates(aggregates) => !aggregates.is_empty(),
                };
                !ids.contains(id) && (aggregated || !unaggregated.contains(id))
            })
        });
        // The default order of clause 4.23, which no other is asked for in a
        // query not limited to the local scope: a page the store cut keeps it.
        if !entities.is_empty() {
            merged.entities.extend(entities);
            merged
                .entities
                .sort_by(|left, right| left.id().map(Identifier::as_str).cmp(&right.id().map(Identifier::as_str)));
        }
        merged.warnings.extend(warnings);
    }
}
