//! The Temporal Evolution of an Entity in the expanded, context-independent
//! form (ETSI GS CIM 009 clauses 4.5.6, 4.5.7 and 5.7.4.4).
//!
//! Every holder of an entity's history spells its names under the context of
//! its own request, so histories are gathered, trimmed and bounded here, where
//! a name is the IRI it expands to and an attribute is the same attribute
//! whoever held it, and compacted once, under the client's context, when the
//! answer is written.

use crate::entity_system_times::EntitySystemTimes;
use andromeda_ngsi_ld_entity::{
    document::{EntityDocument, EntityDocumentParts, attribute_member::AttributeMember, instance_document::InstanceDocument},
    history::instance_recency::InstanceRecency,
};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    attribute_type::AttributeType,
    entity_type_name::EntityTypeName,
    identifier::Identifier,
    time_prop::TimeProp,
};
use andromeda_ngsi_ld_query::temporal::window::TemporalWindow;
use andromeda_ngsi_ld_vocabulary::expanded::properties as expanded_properties;
use chrono::{DateTime, Utc};
use indexmap::IndexMap;
use std::{
    cmp::{Ordering, Reverse},
    collections::HashMap,
    num::NonZeroU32,
};

/// How the history another holder contributed joins the one already held
/// (clauses 4.3.6.2 and 5.7.3.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeMode {
    /// An inclusive, exclusive or redirecting holder: every instance it holds
    /// joins, one carrying an `instanceId` already held counting once, as the
    /// more current of the two (clause 4.5.5.3).
    Inclusive,
    /// An auxiliary holder: clause 5.7.3.4 adds its data "only when the
    /// Attribute instance, whose value of the timeproperty [...] is not
    /// present in any of the Attribute instances received from elsewhere".
    Auxiliary,
}

/// The expanded Temporal Evolution of one entity.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TemporalDocument {
    /// The entity's identifier, types and instances, the instances of an
    /// attribute in order.
    entity: EntityDocument,
    /// The entity's own clause 4.8 system times.
    system_times: EntitySystemTimes,
    /// The family of every attribute left without an instance, keyed by its
    /// expanded name: an empty sequence no longer says whether it held
    /// Properties or Relationships, which clause 4.5.9 still needs to name the
    /// attribute's `type` and plural member.
    emptied: IndexMap<AttributeName, AttributeType>,
}

impl TemporalDocument {
    /// The evolution `entity` holds, with the system times and emptied
    /// attributes it carries beside it.
    #[must_use]
    pub const fn new(entity: EntityDocument, system_times: EntitySystemTimes, emptied: IndexMap<AttributeName, AttributeType>) -> TemporalDocument {
        TemporalDocument { entity, system_times, emptied }
    }

    /// The entity's identifier, when the document names it.
    #[must_use]
    pub const fn id(&self) -> Option<&Identifier> {
        self.entity.id()
    }

    /// The entity's types.
    #[must_use]
    pub fn types(&self) -> &[EntityTypeName] {
        self.entity.types()
    }

    /// The entity document: its identifier, types and instances.
    #[must_use]
    pub const fn entity(&self) -> &EntityDocument {
        &self.entity
    }

    /// The entity's own clause 4.8 system times.
    #[must_use]
    pub const fn system_times(&self) -> EntitySystemTimes {
        self.system_times
    }

    /// The family of every attribute left without an instance.
    #[must_use]
    pub const fn emptied(&self) -> &IndexMap<AttributeName, AttributeType> {
        &self.emptied
    }

    /// Give the document up as its three parts.
    #[must_use]
    pub fn into_parts(self) -> (EntityDocument, EntitySystemTimes, IndexMap<AttributeName, AttributeType>) {
        (self.entity, self.system_times, self.emptied)
    }

    /// Every instance of every attribute, with the attribute it belongs to.
    pub fn instances(&self) -> impl Iterator<Item = (&AttributeName, &InstanceDocument)> {
        self.entity
            .attributes()
            .iter()
            .flat_map(|(name, member)| member.instances().iter().map(move |instance| (name, instance)))
    }

    /// How many instances the evolution holds.
    #[must_use]
    pub fn instance_count(&self) -> usize {
        self.entity.attributes().values().map(|member| member.instances().len()).sum()
    }

    /// The least and most recent instants any instance carries on
    /// `timeproperty`, or `None` when none carries one.
    #[must_use]
    pub fn instant_span(&self, timeproperty: TimeProp) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
        self.instances()
            .filter_map(|(_, instance)| instance.instant_on(timeproperty))
            .fold(None, |span, instant| {
                Some(span.map_or((instant, instant), |(least, most)| (least.min(instant), most.max(instant))))
            })
    }

    /// The fewest instances `admit` admits of any attribute stream (an
    /// attribute and the `datasetId` of its instances) the evolution holds,
    /// or `None` when it holds no stream.
    ///
    /// A stream is any attribute and `datasetId` an instance positioned on
    /// `timeproperty` carries, so one `admit` refuses every instance of
    /// counts 0. Scope history is valid over a span rather than at an instant
    /// (clause 4.18) and takes no part.
    #[must_use]
    pub fn fewest_stream_instances(&self, timeproperty: TimeProp, admit: impl Fn(DateTime<Utc>) -> bool) -> Option<usize> {
        let mut streams: HashMap<(&AttributeName, Option<&Identifier>), usize> = HashMap::new();
        for (name, instance) in self.instances().filter(|(name, _)| name.as_str() != expanded_properties::SCOPE.as_str()) {
            let Some(instant) = instance.instant_on(timeproperty) else {
                continue;
            };
            let admitted = streams.entry((name, instance.dataset_id())).or_default();
            if admit(instant) {
                *admitted += 1;
            }
        }
        streams.into_values().min()
    }

    /// Keep only the instances whose instant on `timeproperty` `keep` admits;
    /// an instance with no instant there is kept, since nothing places it
    /// outside. An attribute left without an instance stays, with the family
    /// its instances recorded.
    pub fn retain_instants(&mut self, timeproperty: TimeProp, keep: impl Fn(DateTime<Utc>) -> bool) {
        self.reshape_instances(|_, instances| instances.retain(|instance| instance.instant_on(timeproperty).is_none_or(&keep)));
    }

    /// Keep only the instances `keep` admits, given the attribute each belongs
    /// to. An attribute left without an instance stays, with the family its
    /// instances recorded.
    pub fn retain_instances(&mut self, keep: impl Fn(&AttributeName, &InstanceDocument) -> bool) {
        self.reshape_instances(|name, instances| instances.retain(|instance| keep(name, instance)));
    }

    /// Keep only the instances that carry an instant on `timeproperty`. Clause
    /// 4.5.7 places every instance of a temporal representation "at a
    /// particular point in time, which is recorded as a Temporal Property of
    /// the instance", so an instance with none on the requested property has
    /// no place in a read on it. An attribute left without an instance stays,
    /// with the family its instances recorded.
    pub fn retain_positioned(&mut self, timeproperty: TimeProp) {
        self.reshape_instances(|_, instances| instances.retain(|instance| instance.instant_on(timeproperty).is_some()));
    }

    /// Keep only the instances lying in `window`: those carrying an instant
    /// on its time property (clause 4.5.7) inside its interval (clause 4.11).
    /// An attribute left without an instance is removed rather than kept
    /// empty: clauses 5.7.3.4 and 5.7.4.4 represent "only the Attribute
    /// instances [...] which meet the temporal [...] restrictions", and a
    /// read of the window holds nothing of that attribute.
    pub fn retain_within(&mut self, window: TemporalWindow) {
        self.entity.attributes_mut().retain(|_, member| match member {
            AttributeMember::Instances(instances) => {
                instances.retain(|instance| instance.lies_within(window));
                !instances.is_empty()
            }
            AttributeMember::Remove => false,
        });
    }

    /// Keep only the instances `keep` admits, given the attribute each belongs
    /// to. An attribute `keep` leaves without an instance is removed rather
    /// than kept empty, because clause 5.7.4.4 represents only the instances
    /// "which meet the temporal, query and geoquery restrictions" and none of
    /// that attribute does. An attribute that held no instance before stays.
    pub fn narrow_instances(&mut self, keep: impl Fn(&AttributeName, &InstanceDocument) -> bool) {
        self.entity.attributes_mut().retain(|name, member| match member {
            AttributeMember::Instances(instances) if !instances.is_empty() => {
                instances.retain(|instance| keep(name, instance));
                !instances.is_empty()
            }
            AttributeMember::Instances(_) | AttributeMember::Remove => true,
        });
    }

    /// Keep only the attributes `keep` admits, each with every instance it
    /// holds, and an attribute left without an instance only when `keep`
    /// admits it too. The Scope history is the attribute of its expanded name.
    pub fn retain_attributes(&mut self, keep: impl Fn(&AttributeName) -> bool) {
        self.entity.attributes_mut().retain(|name, _| keep(name));
        self.emptied.retain(|name, _| keep(name));
    }

    /// Drop the clause 4.8 times of the entity and the `createdAt` and
    /// `modifiedAt` of every instance of its attributes, which a representation
    /// that did not ask for `sysAttrs` leaves out (clause 6.3.11).
    pub fn forget_system_times(&mut self) {
        self.system_times = EntitySystemTimes::default();
        for member in self.entity.attributes_mut().values_mut() {
            match member {
                AttributeMember::Instances(instances) => instances.iter_mut().for_each(InstanceDocument::forget_system_times),
                AttributeMember::Remove => {}
            }
        }
    }

    /// Keep, for every attribute, the `last_n` instances with the most recent
    /// instant on `timeproperty`, in ascending order of it: clause 5.7.3.4
    /// fixes which instants are kept, never the order of the response, and
    /// every response lists its instances oldest first. An instance with no
    /// instant there is left out: clause 5.7.3.4 has `lastN` "correspond to
    /// the last n timestamps [...] of the temporal property", and it has none.
    pub fn keep_last(&mut self, timeproperty: TimeProp, last_n: NonZeroU32) {
        let keep = usize::try_from(last_n.get()).unwrap_or(usize::MAX);
        self.retain_positioned(timeproperty);
        self.reshape_instances(|_, instances| {
            instances.sort_by_key(|instance| Reverse(instance.instant_on(timeproperty)));
            instances.truncate(keep);
            instances.sort_by_key(|instance| instance.instant_on(timeproperty));
        });
    }

    /// Keep, of every attribute stream (an attribute and the `datasetId` of its
    /// instances), only the most recent instances on `timeproperty` that
    /// `room` admits for the stream, in ascending order of it. An instance
    /// with no instant there is left out, as [`TemporalDocument::keep_last`]
    /// leaves it out. Scope history is valid over a span rather than at an
    /// instant (clause 4.18), so it is kept whole.
    pub fn keep_latest(&mut self, timeproperty: TimeProp, room: impl Fn(&AttributeName, Option<&Identifier>) -> usize) {
        self.reshape_instances(|name, instances| {
            if name.as_str() == expanded_properties::SCOPE.as_str() {
                return;
            }
            instances.retain(|instance| instance.instant_on(timeproperty).is_some());
            instances.sort_by_key(|instance| Reverse(instance.instant_on(timeproperty)));
            let kept: Vec<bool> = {
                let mut taken: Vec<(Option<&Identifier>, usize, usize)> = Vec::new();
                instances
                    .iter()
                    .map(|instance| {
                        let dataset = instance.dataset_id();
                        match taken.iter_mut().find(|(held, _, _)| *held == dataset) {
                            Some((_, room, count)) if *count < *room => {
                                *count += 1;
                                true
                            }
                            Some(_) => false,
                            None => {
                                let room = room(name, dataset);
                                taken.push((dataset, room, usize::from(room > 0)));
                                room > 0
                            }
                        }
                    })
                    .collect()
            };
            let mut kept = kept.into_iter();
            instances.retain(|_| kept.next().unwrap_or(false));
            instances.sort_by_key(|instance| instance.instant_on(timeproperty));
        });
    }

    /// Put `other`'s history of the same entity beside this one, by the
    /// attribute each instance belongs to, as `mode` says; an attribute only
    /// `other` holds joins whole, and the instances of an attribute that
    /// gained one are listed oldest first on `timeproperty`.
    ///
    /// The types `other` names join in either mode, after the ones held
    /// (clause 4.16): a type overrides nothing, so an auxiliary holder's
    /// supplements (clause 4.3.6.2). The identifier and the system times stay
    /// the first holder's.
    pub fn merge(&mut self, other: TemporalDocument, mode: MergeMode, timeproperty: TimeProp) {
        let (entity, system_times, emptied) = other.into_parts();
        self.system_times = self.system_times.or(system_times);
        for (name, family) in emptied {
            if !self.entity.attributes().contains_key(&name) {
                self.emptied.entry(name).or_insert(family);
            }
        }
        let EntityDocumentParts { types, attributes, .. } = entity.into_parts();
        self.entity.add_types(types);
        for (name, member) in attributes {
            let AttributeMember::Instances(received) = member else {
                continue;
            };
            self.emptied.shift_remove(&name);
            match self.entity.attributes_mut().get_mut(&name) {
                Some(AttributeMember::Instances(held)) => {
                    let mut changed = false;
                    for instance in received {
                        match place(held, instance, mode, timeproperty) {
                            Placement::Joined | Placement::Replaced => changed = true,
                            Placement::Left => {}
                        }
                    }
                    if changed {
                        held.sort_by_key(|instance| instance.instant_on(timeproperty));
                    }
                }
                Some(AttributeMember::Remove) | None => {
                    self.entity.attributes_mut().insert(name, AttributeMember::Instances(received));
                }
            }
        }
    }

    /// Reshape the instances of every attribute with `reshape`, given the
    /// attribute's name, recording the family of one that ends up with none.
    fn reshape_instances(&mut self, mut reshape: impl FnMut(&AttributeName, &mut Vec<InstanceDocument>)) {
        for (name, member) in self.entity.attributes_mut() {
            let AttributeMember::Instances(instances) = member else {
                continue;
            };
            let family = instances.iter().find_map(InstanceDocument::family);
            reshape(name, instances);
            if let (true, Some(family)) = (instances.is_empty(), family) {
                self.emptied.entry(name.clone()).or_insert(family); // clone: the record outlives this borrow of the document's attributes, so it owns the key
            }
        }
    }
}

/// What placing one instance another holder contributed did to the instances
/// held for its attribute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Placement {
    /// It was added beside them.
    Joined,
    /// It stands in place of the held instance carrying its `instanceId`.
    Replaced,
    /// It was left out.
    Left,
}

/// Place `candidate` among the `held` instances of its attribute under `mode`.
///
/// Two holders answering one `instanceId` with different data are in
/// conflict, and clause 4.5.5.3 keeps the more current: the held instance
/// stays unless the candidate's `observedAt`, then its `modifiedAt`, is the
/// more recent.
fn place(held: &mut Vec<InstanceDocument>, candidate: InstanceDocument, mode: MergeMode, timeproperty: TimeProp) -> Placement {
    match (mode, candidate.instance_id()) {
        (MergeMode::Inclusive, Some(id)) => match held.iter_mut().find(|instance| instance.instance_id() == Some(id)) {
            None => {
                held.push(candidate);
                Placement::Joined
            }
            Some(standing) if InstanceRecency::of_document(standing).order(&InstanceRecency::of_document(&candidate)) == Ordering::Less => {
                *standing = candidate;
                Placement::Replaced
            }
            Some(_) => Placement::Left,
        },
        (MergeMode::Inclusive, None) => {
            held.push(candidate);
            Placement::Joined
        }
        (MergeMode::Auxiliary, _) => {
            let Some(instant) = candidate.instant_on(timeproperty) else {
                return Placement::Left;
            };
            let taken = held
                .iter()
                .any(|instance| instance.dataset_id() == candidate.dataset_id() && instance.instant_on(timeproperty) == Some(instant));
            if taken {
                return Placement::Left;
            }
            held.push(candidate);
            Placement::Joined
        }
    }
}

#[cfg(test)]
mod tests;
