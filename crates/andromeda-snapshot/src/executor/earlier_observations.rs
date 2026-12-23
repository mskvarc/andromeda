//! Which version of an instance stays where two passes of a capture hold one
//! each and the passes don't follow `observedAt` (clauses 4.5.5.3 and 5.16.1.4).
//!
//! The passes of a query without `lastN` store its window from its start on. On
//! `observedAt` a later pass therefore holds the version clause 4.5.5.3
//! provides. On another Temporal Property it can hold one observed earlier, and
//! a write into the Snapshot's branch replaces the instance its `instanceId`
//! names, whatever it holds.
//!
//! The branch keeps the `observedAt` of what it holds, so a page asks it once for
//! an attribute. Every version stored would otherwise be remembered, which is the
//! whole history. What is remembered is the latest `observedAt` stored of each
//! attribute: only an instance observed before it can have a version there
//! observed later, so no other is asked for. Two versions `observedAt` doesn't
//! tell apart leave the one later on the queried property, which on `modifiedAt`
//! is the one the clause provides.

use andromeda_context_space::{context_target::ContextTarget, snapshot_target::SnapshotTarget};
use andromeda_ngsi_ld_entity::{document::instance_document::InstanceDocument, history::instance_recency::InstanceRecency};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, instance_identity::InstanceIdentity};
use andromeda_ngsi_ld_model::temporal::temporal_document::TemporalDocument;
use andromeda_temporal::{error::TemporalError, service::TemporalService};
use chrono::{DateTime, Utc};
use std::{cmp::Ordering, collections::HashMap};

/// The latest `observedAt` stored of each attribute of each entity.
#[derive(Debug, Default)]
pub(super) struct EarlierObservations(HashMap<Identifier, HashMap<AttributeName, DateTime<Utc>>>);

impl EarlierObservations {
    /// Remember when the instances of `documents`, which are stored, were
    /// observed.
    pub(super) fn remember(&mut self, documents: &[TemporalDocument]) {
        for document in documents {
            let Some(entity_id) = document.id() else {
                continue;
            };
            // clone: the instants outlive the page
            let attributes = self.0.entry(entity_id.clone()).or_default();
            for (name, instance) in document.instances() {
                if let Some(observed_at) = InstanceRecency::of_document(instance).observed_at {
                    // clone: the instants outlive the page
                    reach(attributes, name.clone(), observed_at);
                }
            }
        }
    }

    /// Remember what `pass`, the one just stored, does.
    pub(super) fn extend(&mut self, pass: EarlierObservations) {
        for (entity_id, attributes) in pass.0 {
            let earlier = self.0.entry(entity_id).or_default();
            for (name, observed_at) in attributes {
                reach(earlier, name, observed_at);
            }
        }
    }

    /// The instances of `document` observed before one stored of their
    /// attribute, by attribute and `instanceId`.
    fn preceded<'d>(&self, document: &'d TemporalDocument) -> HashMap<&'d AttributeName, Vec<InstanceIdentity>> {
        let mut preceded: HashMap<&AttributeName, Vec<InstanceIdentity>> = HashMap::new();
        let Some(stored) = document.id().and_then(|entity_id| self.0.get(entity_id)) else {
            return preceded;
        };
        for (name, instance) in document.instances() {
            let own = observed(InstanceRecency::of_document(instance).observed_at);
            if own.order(&observed(stored.get(name).copied())) == Ordering::Less {
                preceded.entry(name).or_default().extend(identity_of(instance));
            }
        }
        preceded
    }

    /// Leave out of `documents`, a page of a later pass, every instance `branch`
    /// holds in a version observed later, and an entity stored before that is
    /// left without any. The branch is asked once for an attribute.
    ///
    /// # Errors
    ///
    /// Returns the failure of reading the branch.
    pub(super) async fn keep_current(
        &self,
        temporal: &TemporalService,
        branch: &SnapshotTarget,
        documents: &mut Vec<TemporalDocument>,
    ) -> Result<(), TemporalError> {
        // clone: a read is addressed to any branch by the same target
        let branch = &ContextTarget::Snapshot(branch.clone());
        for document in &mut *documents {
            let mut stored: HashMap<AttributeName, HashMap<InstanceIdentity, InstanceRecency>> = HashMap::new();
            for (name, instances) in self.preceded(document) {
                let Some(entity_id) = document.id().filter(|_| !instances.is_empty()) else {
                    continue;
                };
                let recorded = temporal.recorded_instances(branch, entity_id, name, &instances).await?;
                let versions = recorded.into_iter().map(|recorded| (recorded.instance, observed(recorded.observed_at)));
                stored.insert(name.clone(), versions.collect()); // clone: the document is narrowed by them
            }
            if stored.is_empty() {
                continue;
            }
            document.retain_instances(|name, instance| {
                let version = stored.get(name).zip(identity_of(instance)).and_then(|(stored, identity)| stored.get(&identity));
                let own = observed(InstanceRecency::of_document(instance).observed_at);
                version.is_none_or(|version| own.order(version) != Ordering::Less)
            });
        }
        documents.retain(|document| document.instance_count() > 0 || document.id().is_none_or(|entity_id| !self.0.contains_key(entity_id)));
        Ok(())
    }
}

/// The identity `instance` is stored under, `None` for one without an
/// `instanceId`.
fn identity_of(instance: &InstanceDocument) -> Option<InstanceIdentity> {
    // clone: an identity owns the identifier it is read from
    instance.instance_id().cloned().map(InstanceIdentity::from_identifier)
}

/// What `observedAt` alone says of the recency of an instance observed at
/// `observed_at`.
const fn observed(observed_at: Option<DateTime<Utc>>) -> InstanceRecency {
    InstanceRecency {
        observed_at,
        modified_at: None,
    }
}

/// Remember among the instants of `attributes` that an instance of `name`
/// observed at `observed_at` is stored.
fn reach(attributes: &mut HashMap<AttributeName, DateTime<Utc>>, name: AttributeName, observed_at: DateTime<Utc>) {
    let latest = attributes.entry(name).or_insert(observed_at);
    *latest = observed_at.max(*latest);
}

#[cfg(test)]
mod tests {
    use crate::executor::{
        earlier_observations::EarlierObservations,
        history_fixture::{at, recorded},
        page_fixture::{LEVEL, level, named, property, staging_branch},
        temporal_double::{BranchInstances, holding},
    };
    use andromeda_ngsi_ld_lexicon::instance_identity::InstanceIdentity;
    use andromeda_ngsi_ld_model::temporal::temporal_document::TemporalDocument;
    use pretty_assertions::assert_eq;
    use sonic_rs::json;
    use std::sync::{Arc, Mutex};

    /// The vehicle `number` with the level 1 of the instance `name`, observed on
    /// `day`.
    fn observed(number: u32, name: &str, day: u32) -> TemporalDocument {
        recorded(number, &json!({LEVEL: [named(property(1, day), name)]}))
    }

    /// The branch holds the instance x as observed on day 10, and others of
    /// vehicle 1 up to day 20. A version observed before is left out, and the
    /// branch is asked for the instances observed before day 20 alone.
    #[tokio::test]
    async fn a_version_observed_before_the_stored_one_is_left_out() {
        for (number, name, day, kept, asked) in [
            (1, "x", 9, vec![], 1),
            (1, "x", 10, vec![(10, 1)], 1),
            (1, "x", 11, vec![(11, 1)], 1),
            (1, "y", 9, vec![(9, 1)], 1),
            (1, "x", 20, vec![(20, 1)], 0),
            (2, "x", 9, vec![(9, 1)], 0),
        ] {
            let branch = Arc::new(Mutex::new(BranchInstances::default()));
            let x = InstanceIdentity::from_identifier("urn:ngsi-ld:instance:x".parse().expect("a valid identifier"));
            branch.lock().expect("an unpoisoned lock").held.insert(x, Some(at(10)));
            let mut earlier = EarlierObservations::default();
            for pass in [vec![observed(1, "x", 10), observed(1, "z", 20)], vec![observed(1, "w", 15)]] {
                let mut stored = EarlierObservations::default();
                stored.remember(&pass);
                earlier.extend(stored);
            }
            let mut page = vec![observed(number, name, day)];
            earlier
                .keep_current(&holding(Arc::clone(&branch)), &staging_branch(), &mut page)
                .await
                .expect("the branch is read");
            let left: Vec<(u32, i64)> = page.iter().flat_map(TemporalDocument::instances).map(|(_, instance)| level(instance)).collect();
            assert_eq!(left, kept, "{name} of vehicle {number} on day {day}");
            assert_eq!(page.len(), kept.len(), "{name} of vehicle {number} on day {day}");
            assert_eq!(
                branch.lock().expect("an unpoisoned lock").asked,
                asked,
                "{name} of vehicle {number} on day {day}"
            );
        }
    }
}
