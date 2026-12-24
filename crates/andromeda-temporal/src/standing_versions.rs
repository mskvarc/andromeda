//! The versions of the answered instances that stand, before a split query's
//! filters read them (clauses 4.5.5.3 and 5.7.4.4).
//!
//! Clause 5.7.4.4 applies the filters "after the Entity information from
//! different Context Sources and local information, if there is any, has been
//! aggregated", and the aggregated entity holds one version of an instance
//! several sources answer under one `instanceId`. A filter that holds over a part
//! holds over the entity as long as the parts have no instance in common, so only
//! an entity whose parts do is put together to be judged. The part held here is
//! judged in the store, so of an instance this broker holds a version of, the
//! answered one is left out of its part unless it is the later one.

use andromeda_ngsi_ld_entity::document::instance_document::InstanceDocument;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::temporal_document::{MergeMode, TemporalDocument, held_versions::HeldVersions};
use indexmap::IndexMap;
use std::{borrow::Cow, collections::HashSet};

/// The parts of `answered` as the filters read them: each as it was answered, and
/// in the place of those of an entity that share an instance the entity they make
/// together, its instances ordered by `timeproperty`. An instance a version of
/// `held` stands in place of is in none.
pub(crate) fn standing_parts<'a>(answered: &[&'a TemporalDocument], timeproperty: TimeProp, held: &HeldVersions) -> Vec<Cow<'a, TemporalDocument>> {
    let mut entities: IndexMap<Option<&Identifier>, Vec<&'a TemporalDocument>> = IndexMap::new();
    for part in answered {
        entities.entry(part.id()).or_default().push(part);
    }
    entities
        .into_values()
        .flat_map(|parts| {
            if share_an_instance(&parts) {
                together(&parts, timeproperty).map(Cow::Owned).into_iter().collect()
            } else {
                parts.into_iter().map(Cow::Borrowed).collect::<Vec<_>>()
            }
        })
        .map(|mut part| {
            if held.stand_in(&part) {
                held.settle(part.to_mut());
            }
            part
        })
        .collect()
}

/// Whether two of `parts` hold an instance of one `instanceId`.
fn share_an_instance(parts: &[&TemporalDocument]) -> bool {
    let mut named = HashSet::new();
    parts.len() > 1
        && parts
            .iter()
            .flat_map(|part| part.instances())
            .filter_map(|(_, instance)| InstanceDocument::instance_id(instance))
            .any(|instance_id| !named.insert(instance_id))
}

/// The entity `parts` make together; `None` without one.
fn together(parts: &[&TemporalDocument], timeproperty: TimeProp) -> Option<TemporalDocument> {
    let (first, others) = parts.split_first()?;
    let mut merged = TemporalDocument::clone(first); // clone: the answers are merged once the filters selected their entities
    for part in others {
        merged.merge(TemporalDocument::clone(part), MergeMode::Inclusive, timeproperty); // clone: as the first part's, the merge takes it
    }
    Some(merged)
}
