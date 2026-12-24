//! Which instances an aggregate is of, where an Entity has some here and some
//! at the sources (clauses 4.5.5.3, 5.7.3.4 and 5.7.4.4).
//!
//! A listing of the Entity merges what every holder has of it in memory: of two
//! versions of one instance the more current stands, and an instance a source
//! answers without its `instanceId` is the one held here that holds the same.
//! An aggregate is of the same instances. Those held here stay in the store,
//! which looks for the few an answered instance may be and hands them over; the
//! rule of the merge settles them, and the store leaves out the ones displaced
//! and takes in the answered ones that stand. Where the filters of the request
//! are applied after the merge, the answered ones that stand and do not meet
//! them are none of the instances either. The `datasetId`s always are: an answered
//! instance the store holds a later version of in another dataset is none.
//!
//! A grouped aggregate also reads instances that key its groups and are none it
//! aggregates: those before the window, those of an Attribute the response
//! leaves out, those the filters do, and those of a part the merged Entity
//! leaves out. They settle
//! among themselves after the aggregated ones, and one that is another version
//! of an aggregated instance keys nothing: an instance has one version in an
//! answer, the one the answer shows. A deletion is no instance an aggregate reads,
//! wherever it was answered, and ends the value of the key it is of.

/// The instances held here that an answered one may be.
pub mod held_instance;

use crate::{
    answered_history::{AnsweredHistory, history_of},
    error::TemporalError,
    key_placement::retain_in_effect,
    merged_instances::held_instance::{HeldInstance, HeldOfAttribute, HeldParts},
    split_narrowing::EntityRestriction,
};
use andromeda_ngsi_ld_entity::document::{
    EntityDocumentParts,
    attribute_member::AttributeMember,
    instance_document::{InstanceDocument, restatement::InstanceMoment},
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, instance_identity::InstanceIdentity, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::{
    TemporalHistoryRow,
    temporal_document::{TemporalDocument, settled_instances::SettledInstances},
};
use andromeda_ngsi_ld_query::{projection::returned_attributes::ReturnedAttributes, temporal::window::TemporalWindow};
use chrono::{DateTime, Utc};
use indexmap::IndexMap;
use std::collections::{HashMap, HashSet};

/// What a store looks for among the instances it holds.
#[derive(Debug, Default, PartialEq)]
pub struct SoughtInstances {
    /// The identities the answered instances carry: a held one of the same is a
    /// version of it.
    pub identities: Vec<InstanceIdentity>,
    /// By its Attribute, the Temporal Property and the instant on it that date
    /// each answered instance without an identity, each once: a held one that is
    /// the same is of the Attribute, has the instant in common, and carries none
    /// of the properties of [`InstanceMoment::DATING_ORDER`] before that one.
    pub dated: HashMap<AttributeName, HashSet<(TimeProp, DateTime<Utc>)>>,
}

impl SoughtInstances {
    /// Look for `instance`, of `attribute_name`, by what dates it.
    pub(crate) fn seek_dated(&mut self, attribute_name: &AttributeName, instance: &InstanceDocument) {
        let Some(dated) = InstanceMoment::of(instance).dated() else {
            return;
        };
        if let Some(instants) = self.dated.get_mut(attribute_name) {
            instants.insert(dated);
        } else {
            // clone: the store reads the Attribute by its name
            self.dated.insert(attribute_name.clone(), HashSet::from([dated]));
        }
    }
}

/// The instances the sources answered of one Entity.
#[derive(Debug, Default)]
pub struct AnsweredInstances {
    /// The parts whose instances are aggregated, in the order they came.
    aggregated: Vec<TemporalDocument>,
    /// The instances that key the groups alone.
    keys: Vec<TemporalDocument>,
}

/// What is left of the instances of an Entity once every part is merged.
#[derive(Debug, Default)]
pub struct MergedInstances {
    /// The positions, among the held instances handed over, of those that are
    /// not read: another version stands in place of each.
    pub displaced: Vec<usize>,
    /// The answered instances aggregated beside the held ones.
    pub aggregated: Vec<TemporalHistoryRow>,
    /// The answered instances that key the groups alone.
    pub keys: Vec<TemporalHistoryRow>,
    /// The answered deletions, which end the value of a key and are none of the
    /// instances aggregated.
    pub deletions: Vec<TemporalHistoryRow>,
    /// Why the first answered instance left out for being none the model admits
    /// is none; `None` when every one reads.
    pub refusal: Option<TemporalError>,
}

impl AnsweredInstances {
    /// The instances of `aggregated` that lie in `window`, as the merge of a
    /// listing narrows every part, and those of `keys` in effect at an instant of
    /// it. Those of an Attribute that is not `returned` key the groups alone,
    /// whichever part they came in.
    #[must_use]
    pub fn within(
        mut aggregated: Vec<TemporalDocument>,
        answered_keys: Vec<TemporalDocument>,
        window: TemporalWindow,
        returned: &ReturnedAttributes<'_>,
    ) -> AnsweredInstances {
        let mut keys = Vec::new();
        for part in &mut aggregated {
            part.retain_within(window);
            if part.instances().any(|(name, _)| !returned.hold(name)) {
                keys.push(part.split_instances(|name, _| !returned.hold(name)));
            }
        }
        keys.extend(answered_keys);
        for part in &mut keys {
            retain_in_effect(part, window);
        }
        AnsweredInstances { aggregated, keys }
    }

    /// Whether the sources answered no instance of an Attribute.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.instances().next().is_none()
    }

    /// What to look for among the held instances, so that
    /// [`AnsweredInstances::settle`] is handed every one an answered instance
    /// may be.
    #[must_use]
    pub fn sought(&self) -> SoughtInstances {
        let mut sought = SoughtInstances::default();
        for (attribute_name, instance) in self.instances() {
            match instance.instance_id() {
                // clone: the store binds the identifiers it looks for
                Some(id) => sought.identities.push(InstanceIdentity::from_identifier(id.clone())),
                None => sought.seek_dated(attribute_name, instance),
            }
        }
        sought
    }

    /// Settle the answered instances with `held`, every held one that
    /// [`AnsweredInstances::sought`] finds. What stands is aggregated where it
    /// meets `restriction`, and is stamped `recorded_at`.
    #[must_use]
    pub fn settle(self, held: Vec<HeldInstance>, restriction: Option<EntityRestriction<'_>>, recorded_at: DateTime<Utc>) -> MergedInstances {
        let AnsweredInstances { mut aggregated, mut keys } = self;
        let mut parts = HeldParts::default();
        for (position, instance) in held.into_iter().enumerate() {
            parts.take(position, instance);
        }
        let HeldParts {
            aggregated: held,
            of_another_dataset,
            keys: mut held_keys,
        } = parts;
        for part in &mut aggregated {
            of_another_dataset.settle(part);
        }
        let keyed = !keys.is_empty() || !held_keys.is_empty();
        let mut shown = if keyed { ShownInstances::of(&held) } else { ShownInstances::default() };
        let mut merged = settled(held, aggregated);
        let mut displaced = Vec::new();
        if keyed {
            shown.extend(&merged.standing);
            for (attribute_name, instances) in &mut held_keys {
                instances.retain(|position, instance| {
                    let other_version = shown.contains(attribute_name, instance);
                    if other_version {
                        displaced.push(position);
                    }
                    !other_version
                });
            }
            for part in &mut keys {
                part.retain_instances(|attribute_name, instance| !shown.contains(attribute_name, instance));
            }
        }
        let mut settled_keys = settled(held_keys, keys);
        if let Some(restriction) = restriction {
            merged.leave_out(|attribute_name, instance| !restriction.keeps(attribute_name, instance), &mut settled_keys);
        }
        displaced.append(&mut merged.displaced);
        displaced.extend(settled_keys.displaced);
        let AnsweredHistory {
            rows: aggregated,
            mut deletions,
            refusal,
        } = history_of(merged.standing, recorded_at);
        let AnsweredHistory {
            rows: keys,
            deletions: of_the_keys,
            refusal: of_a_key,
        } = history_of(settled_keys.standing, recorded_at);
        deletions.extend(of_the_keys);
        MergedInstances {
            displaced,
            aggregated,
            keys,
            deletions,
            refusal: refusal.or(of_a_key),
        }
    }

    /// Every event of the Scope history the sources answered.
    pub(crate) fn scope_events(&self) -> impl Iterator<Item = &InstanceDocument> {
        self.answers()
            .flat_map(TemporalDocument::instances)
            .filter(|(name, _)| name.is_scope())
            .map(|(_, event)| event)
    }

    /// Every answer, those that key the groups alone last.
    fn answers(&self) -> impl Iterator<Item = &TemporalDocument> {
        self.aggregated.iter().chain(&self.keys)
    }

    /// Every instance of an Attribute the sources answered. The Scope has no
    /// `instanceId` (clause 4.5.6) and is none an aggregate reads.
    fn instances(&self) -> impl Iterator<Item = &InstanceDocument> {
        self.answers()
            .flat_map(TemporalDocument::instances)
            .filter(|(name, _)| name.is_scope())
            .map(|(_, event)| event)
    }

    /// Every answer, those that key the groups alone last.
    fn answers(&self) -> impl Iterator<Item = &TemporalDocument> {
        self.aggregated.iter().chain(&self.keys)
    }

    /// Every instance of an Attribute the sources answered, beside its name. The
    /// Scope has no `instanceId` (clause 4.5.6) and is none an aggregate reads.
    fn instances(&self) -> impl Iterator<Item = (&AttributeName, &InstanceDocument)> {
        self.answers().flat_map(TemporalDocument::instances).filter(|(name, _)| !name.is_scope())
    }
}

/// The `instanceId`s of the aggregated instances, by their Attribute.
#[derive(Default)]
struct ShownInstances(HashMap<AttributeName, HashSet<Identifier>>);

impl ShownInstances {
    /// Those of `held`.
    fn of(held: &HashMap<AttributeName, HeldOfAttribute>) -> ShownInstances {
        let mut shown = ShownInstances::default();
        for (attribute_name, instances) in held {
            shown.add(attribute_name, &instances.documents);
        }
        shown
    }

    /// Add those of `standing`.
    fn extend(&mut self, standing: &IndexMap<AttributeName, Vec<InstanceDocument>>) {
        for (attribute_name, instances) in standing {
            self.add(attribute_name, instances);
        }
    }

    /// Add those of `instances`, which are of `attribute_name`.
    fn add(&mut self, attribute_name: &AttributeName, instances: &[InstanceDocument]) {
        // clone: the set outlives the instances, which move into the rows they record
        self.0
            .entry(attribute_name.clone())
            .or_default()
            .extend(instances.iter().filter_map(InstanceDocument::instance_id).cloned());
    }

    /// Whether `instance`, of `attribute_name`, is a version of one of them.
    fn contains(&self, attribute_name: &AttributeName, instance: &InstanceDocument) -> bool {
        self.0
            .get(attribute_name)
            .zip(instance.instance_id())
            .is_some_and(|(shown, instance_id)| shown.contains(instance_id))
    }
}

/// What settling one part of the instances left.
#[derive(Default)]
struct SettledPart {
    /// Where the held instances displaced were handed over.
    displaced: Vec<usize>,
    /// The answered instances that stand, of each Attribute.
    standing: IndexMap<AttributeName, Vec<InstanceDocument>>,
}

impl SettledPart {
    /// Move the answered instances `left_out` names over to those of `keys`.
    fn leave_out(&mut self, left_out: impl Fn(&AttributeName, &InstanceDocument) -> bool, keys: &mut SettledPart) {
        for (attribute_name, instances) in &mut self.standing {
            let unmet: Vec<InstanceDocument> = instances.extract_if(.., |instance| left_out(attribute_name, instance)).collect();
            if !unmet.is_empty() {
                // clone: the Attribute keeps the instances that meet the filters beside these
                keys.standing.entry(attribute_name.clone()).or_default().extend(unmet);
            }
        }
    }
}

/// Settle `answers`, in their order, with `held`.
fn settled(mut held: HashMap<AttributeName, HeldOfAttribute>, answers: Vec<TemporalDocument>) -> SettledPart {
    let mut answered: IndexMap<AttributeName, Vec<Vec<InstanceDocument>>> = IndexMap::new();
    for answer in answers {
        let (entity, _times, _emptied) = answer.into_parts();
        let EntityDocumentParts { attributes, .. } = entity.into_parts();
        for (attribute_name, member) in attributes {
            match member {
                AttributeMember::Instances(instances) if !attribute_name.is_scope() => answered.entry(attribute_name).or_default().push(instances),
                AttributeMember::Instances(_) | AttributeMember::Remove => {}
            }
        }
    }
    let mut part = SettledPart::default();
    for (attribute_name, answers) in answered {
        let HeldOfAttribute { positions, documents } = held.remove(&attribute_name).unwrap_or_default();
        let SettledInstances { displaced, answered, .. } = SettledInstances::of(documents, answers);
        part.displaced
            .extend(displaced.into_iter().filter_map(|position| positions.get(position).copied()));
        part.standing.insert(attribute_name, answered);
    }
    part
}

#[cfg(test)]
mod tests;
