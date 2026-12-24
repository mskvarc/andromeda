//! What the holders of one entity have of it, put together (clauses 4.3.6.2,
//! 4.5.5.3, 5.7.3.4 and 5.7.4.4).
//!
//! The evolutions are merged by the attribute each instance belongs to, and the
//! instances of an attribute are read of every holder at once, so no holder's
//! answer decides by the moment it came.

use crate::temporal::temporal_document::{
    MergeMode,
    TemporalDocument,
    held_versions::HeldVersions,
    joined_instances::{join_answered, join_instances},
    scope_history::scope_instant,
};
use andromeda_ngsi_ld_entity::document::{EntityDocument, EntityDocumentParts, attribute_member::AttributeMember, instance_document::InstanceDocument};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, time_prop::TimeProp};
use indexmap::IndexMap;
use std::{collections::HashSet, mem};

impl TemporalDocument {
    /// Keep one version of every instance, the more current of those that carry
    /// one `instanceId` (clause 4.5.5.3), where one holder answered several:
    /// the identifier names one instance (clause 4.5.7), and merging the answer
    /// with another holder's would settle them. The instances of an attribute
    /// that lost one are listed oldest first on `timeproperty`.
    pub fn settle_versions(&mut self, timeproperty: TimeProp) {
        for member in self.entity.attributes_mut().values_mut() {
            let AttributeMember::Instances(instances) = member else {
                continue;
            };
            let mut named = HashSet::new();
            if instances.iter().filter_map(InstanceDocument::instance_id).all(|id| named.insert(id)) {
                continue;
            }
            let answered = mem::take(instances);
            join_answered(instances, vec![answered], |_, _| false);
            instances.sort_by_key(|instance| instance.instant_on(timeproperty));
        }
    }

    /// Put `other`'s history of the same entity beside this one as `mode` says, as
    /// [`TemporalDocument::merge_all`] does for several.
    pub fn merge(&mut self, other: TemporalDocument, mode: MergeMode, timeproperty: TimeProp) {
        self.merge_all([(other, mode)], &HeldVersions::default(), timeproperty);
    }

    /// Put the histories `others`, each of another holder of the same entity,
    /// beside this one, by the attribute each instance belongs to and as the mode
    /// of each says; an attribute one of them alone holds joins whole, and the
    /// instances of an attribute that gained one are listed oldest first on
    /// `timeproperty`.
    ///
    /// The instances of an attribute are read of every holder at once, so the order
    /// of `others` decides nothing about them. One that `versions`, held outside this
    /// evolution, stand in place of joins nothing.
    ///
    /// The types `others` name join in either mode, after the ones held
    /// (clause 4.16): a type overrides nothing, so an auxiliary holder's
    /// supplements (clause 4.3.6.2). The identifier and the system times stay
    /// the first holder's.
    pub fn merge_all(&mut self, others: impl IntoIterator<Item = (TemporalDocument, MergeMode)>, versions: &HeldVersions, timeproperty: TimeProp) {
        let mut answered: IndexMap<AttributeName, Vec<(Vec<InstanceDocument>, MergeMode)>> = IndexMap::new();
        for (other, mode) in others {
            let (entity, system_times, emptied) = other.into_parts();
            self.system_times = self.system_times.or(system_times);
            for (name, family) in emptied {
                if self.entity.attributes().get(&name).is_none_or(|member| member.instances().is_empty()) {
                    let known = self.emptied.entry(name).or_default();
                    *known = known.or(family);
                }
            }
            let EntityDocumentParts { types, attributes, .. } = entity.into_parts();
            self.entity.add_types(types);
            for (name, member) in attributes {
                match member {
                    AttributeMember::Instances(instances) if !instances.is_empty() => answered.entry(name).or_default().push((instances, mode)),
                    AttributeMember::Instances(_) | AttributeMember::Remove => {}
                }
            }
        }
        let versions = versions.of_entity(self.entity.id());
        for (name, answers) in answered {
            let is_superseded =
                |instance_id: &Identifier, record: &InstanceDocument| versions.is_some_and(|versions| versions.stand_over(&name, instance_id, record));
            let place = if name.is_scope() { scope_instant } else { InstanceDocument::instant_on };
            let stands = |instance: &InstanceDocument| place(instance, timeproperty);
            let mut held = match self.entity.attributes_mut().get_mut(&name) {
                Some(AttributeMember::Instances(held)) => mem::take(held),
                Some(AttributeMember::Remove) | None => Vec::new(),
            };
            if held.is_empty() && answers.len() == 1 && versions.is_none() {
                held = answers.into_iter().flat_map(|(instances, _)| instances).collect();
            } else if join_instances(&mut held, answers, stands, is_superseded).is_change() {
                held.sort_by_key(stands);
            }
            if !held.is_empty() {
                self.emptied.shift_remove(&name);
                self.entity.attributes_mut().insert(name, AttributeMember::Instances(held));
            }
        }
    }

    /// The evolution `parts` make together, none of their holders standing before
    /// another as the one of [`TemporalDocument::merge_all`] does; `None` without
    /// one. A part alone is the evolution as it is, but for the instances `versions`
    /// stand in place of.
    #[must_use]
    pub fn united(mut parts: Vec<(TemporalDocument, MergeMode)>, versions: &HeldVersions, timeproperty: TimeProp) -> Option<TemporalDocument> {
        if parts.len() < 2 {
            let (mut part, _) = parts.pop()?;
            versions.settle(&mut part);
            return Some(part);
        }
        // clone: the evolution is of the entity its first part names, and holds the instances of none before the others
        let (first, _) = parts.first()?;
        let without_an_instance = first.entity.attributes().iter().filter(|(_, member)| member.instances().is_empty());
        let entity = EntityDocument::new(
            first.entity.id().cloned(),
            first.entity.types().to_vec(),
            first.entity.scope().cloned(),
            first.entity.expires_at().cloned(),
            without_an_instance.map(|(name, member)| (name.clone(), member.clone())).collect(),
        );
        let mut united = TemporalDocument::new(entity, first.system_times, IndexMap::new());
        united.merge_all(parts, versions, timeproperty);
        Some(united)
    }
}
