//! Settling what a capture retrieves of an Entity with what the Snapshot's
//! branch holds of it already (clauses 4.5.5.3, 4.5.7 and 5.16.1.4).
//!
//! A capture stores an evolution page after page, and several queries of one
//! Snapshot can retrieve the same Entity. An instance retrieved again is the one
//! the branch holds: in another version, of which the more current stands, or
//! restated by a holder that names it otherwise or not at all. The branch keeps
//! the instants each was retrieved with, so the rule that merges what the holders
//! answer settles the two here as well, whichever of them was stored first.
//!
//! The branch gives an instance answered without a time the instant it was
//! stored at. That instant says nothing of the instance and is left out here, as
//! its holder left it out. So is an identifier the capture minted, once it said
//! which holders answered the instance: what one of them answers alike on a later
//! page is another instance.

use crate::{
    error::TemporalError,
    merged_instances::{
        SoughtInstances,
        held_instance::{version_document, whole_document},
    },
    service::TemporalService,
    temporal_invariant::TemporalInvariant,
};
use andromeda_context_space::snapshot_target::SnapshotTarget;
use andromeda_ngsi_ld_entity::document::instance_document::InstanceDocument;
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    capture_mark::{CaptureMark, HolderSet},
    identifier::Identifier,
    instance_identity::InstanceIdentity,
    time::date_time::NgsiLdDateTime,
};
use andromeda_ngsi_ld_model::temporal::{
    TemporalHistoryRow,
    evolution_instance::EvolutionInstance,
    temporal_document::{TemporalDocument, settled_instances::SettledInstances},
};
use andromeda_ngsi_ld_render::temporal::history_row::HistoryRowRenderError;
use andromeda_ngsi_ld_vocabulary::expanded::properties;
use chrono::{DateTime, Utc};
use indexmap::IndexMap;
use std::{
    collections::{HashMap, HashSet},
    mem,
};

/// One instance of an Attribute a Snapshot's branch holds.
#[derive(Debug, PartialEq)]
pub struct StagedInstance {
    /// The Attribute it is of.
    pub attribute_name: AttributeName,
    /// As much of it as tells another from it, under the identifier the branch
    /// holds it by.
    pub document: InstanceDocument,
}

impl StagedInstance {
    /// The instance `identity` names, of which another version is looked for.
    /// The branch stored it at `recorded_at`.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when the stored identity or `observed_at` does
    /// not read.
    pub fn version(
        attribute_name: AttributeName,
        identity: InstanceIdentity,
        observed_at: Option<DateTime<Utc>>,
        modified_at: Option<DateTime<Utc>>,
        recorded_at: DateTime<Utc>,
    ) -> Result<StagedInstance, TemporalError> {
        let mut document = version_document(identity, observed_at, modified_at)?;
        document.forget_times_at(recorded_at);
        Ok(StagedInstance { attribute_name, document })
    }

    /// The instance `row` holds.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when the stored row does not read as the
    /// instance it recorded.
    pub fn whole(row: TemporalHistoryRow) -> Result<StagedInstance, TemporalError> {
        let attribute_name = row.attribute_name.clone(); // clone: the row moves into the instance it renders
        Ok(StagedInstance {
            attribute_name,
            document: staged_event(row)?,
        })
    }
}

/// The instance `row` holds of an Attribute or of the Scope, without the times
/// the branch gave it itself.
///
/// # Errors
///
/// Returns [`TemporalError`] when the stored row does not read as the instance
/// it recorded.
pub fn staged_event(row: TemporalHistoryRow) -> Result<InstanceDocument, TemporalError> {
    let recorded_at = row.recorded_at;
    let scope_observed_at = row.observed_at.filter(|_| row.instance == EvolutionInstance::Scope);
    let mut document = whole_document(row)?;
    // The branch dates a Scope event without an `observedAt` itself too, a removal
    // at the instant it took effect.
    let dated_by_the_branch = document.deleted_at().map_or(recorded_at, NgsiLdDateTime::get);
    document.forget_times_at(recorded_at);
    if scope_observed_at == Some(dated_by_the_branch) {
        document.set_observed_at(None);
    }
    Ok(document)
}

/// Which instances of an evolution are looked for in the branch by what dates
/// them, beside their `instanceId`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoughtByMoment {
    /// None: whatever restates one of them was retrieved with it.
    None,
    /// Those without an `instanceId`: every instance of the Entity the branch
    /// holds is there under the name its holder gave it.
    Unnamed,
    /// Every one, since the branch holds some no holder named.
    Every,
}

/// Whether the Scope events of an evolution are looked for in the branch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoughtScope {
    /// They aren't: the branch holds none of the Entity.
    None,
    /// They are, where the evolution holds one.
    Events,
}

/// What of an evolution is looked for in the branch.
#[derive(Clone, Copy, Debug)]
pub struct StagedReading {
    /// The mark of the identifiers the capture mints.
    pub mark: CaptureMark,
    /// The instances looked for by what dates them.
    pub by_moment: SoughtByMoment,
    /// Its Scope events.
    pub scope: SoughtScope,
}

impl StagedReading {
    /// The instances of `document` to look for.
    fn sought(self, document: &TemporalDocument) -> SoughtInstances {
        let mut sought = SoughtInstances::default();
        for (attribute_name, instance) in document.axis_instances() {
            let by_moment = match (self.by_moment, instance.instance_id()) {
                (SoughtByMoment::None, _) | (SoughtByMoment::Unnamed, Some(_)) => false,
                (SoughtByMoment::Unnamed, None) | (SoughtByMoment::Every, _) => true,
            };
            if by_moment {
                sought.seek_dated(attribute_name, instance);
            }
            // clone: the store binds the identifiers it looks for
            sought.identities.extend(instance.instance_id().cloned().map(InstanceIdentity::from_identifier));
        }
        sought
    }
}

/// The instances a Snapshot's branch holds of one Entity that those of an
/// evolution its capture retrieved next may be.
#[derive(Debug)]
pub struct StagedPart {
    /// The mark of the identifiers the capture minted.
    mark: CaptureMark,
    /// The instances of each Attribute, under the identifiers the branch holds
    /// them by, and the Scope events.
    attributes: HashMap<AttributeName, Vec<InstanceDocument>>,
}

/// What settling an evolution with the branch came to.
#[derive(Debug, Default, PartialEq)]
pub struct SettledWithBranch {
    /// The instances the branch holds that the evolution had too, by the
    /// identifier they are held by.
    pub met: HashSet<Identifier>,
    /// The instances left in the evolution that take the place of one the branch
    /// holds, by their `instanceId`. A write of one replaces the other, unless
    /// it is among the `renamed`.
    pub replacing: HashSet<Identifier>,
    /// The instances the branch holds under an identifier the capture minted
    /// that a holder names now. Each is to leave the branch, since the one in its
    /// place is written under the name.
    pub renamed: Vec<InstanceIdentity>,
}

impl StagedPart {
    /// Nothing, for a capture of `mark`.
    #[must_use]
    pub fn none(mark: CaptureMark) -> StagedPart {
        StagedPart {
            mark,
            attributes: HashMap::new(),
        }
    }

    /// Take out the instances `take` admits, by the identifier the branch holds
    /// them by. The Scope events stay.
    #[must_use]
    pub fn split_off(&mut self, take: impl Fn(&Identifier) -> bool) -> StagedPart {
        let mut taken = StagedPart::none(self.mark);
        for (name, instances) in &mut self.attributes {
            let admitted: Vec<InstanceDocument> = instances.extract_if(.., |instance| instance.instance_id().is_some_and(&take)).collect();
            if !admitted.is_empty() {
                taken.attributes.insert(name.clone(), admitted); // clone: both parts may hold instances of the Attribute
            }
        }
        taken
    }

    /// Leave of `document` what the branch is to store: the instances it holds
    /// none of, and those more current than the one it holds, each under the
    /// identifier it is held by unless a holder names it. `holders_of` says which
    /// holders answered an instance of an Attribute, as far as that tells it from
    /// one the capture stored.
    ///
    /// A Scope event has no `instanceId` (clause 4.5.6), so nothing written takes
    /// the place of one: an event the branch holds stays as it was stored first.
    pub fn settle(mut self, document: &mut TemporalDocument, holders_of: impl Fn(&AttributeName, &InstanceDocument) -> HolderSet) -> SettledWithBranch {
        let mut settled = SettledWithBranch::default();
        document.reshape_instances(|name, instances| {
            let Some(mut held) = self.attributes.remove(name) else {
                return;
            };
            let mut by_holders: IndexMap<HolderSet, Vec<InstanceDocument>> = IndexMap::new();
            for instance in mem::take(instances) {
                by_holders.entry(holders_of(name, &instance)).or_default().push(instance);
            }
            for (holders, retrieved) in by_holders {
                let mark = self.mark;
                let (others, mut alike): (Vec<InstanceDocument>, Vec<InstanceDocument>) = held
                    .into_iter()
                    .partition(|instance| minted_for(mark, instance).is_some_and(|answered| answered.meets(holders)));
                instances.extend(settle_retrieved(mark, &mut alike, retrieved, &mut settled));
                held = others;
                held.append(&mut alike);
            }
        });
        settled
    }
}

/// Settle the instances `retrieved` with `held`, those the branch holds that one of
/// them may be, which is left with the ones none of them is. What came of it is noted
/// in `settled`.
///
/// Returns the instances the branch is to store.
fn settle_retrieved(
    mark: CaptureMark,
    held: &mut Vec<InstanceDocument>,
    retrieved: Vec<InstanceDocument>,
    settled: &mut SettledWithBranch,
) -> Vec<InstanceDocument> {
    // clone: the identifiers outlive the instances, which settle without the minted ones
    let held_by: Vec<Option<Identifier>> = held.iter().map(|instance| instance.instance_id().cloned()).collect();
    let mut unnamed = held.clone(); // clone: the ones no instance is are settled with the next ones under their identifiers
    for instance in &mut unnamed {
        if minted_for(mark, instance).is_some() {
            instance.set_instance_id(None);
        }
    }
    let SettledInstances { met, displaced, answered } = SettledInstances::of(unnamed, [retrieved], |_, _| false);
    settled.met.extend(met.iter().filter_map(|position| held_by.get(*position).cloned().flatten()));
    let mut position = 0;
    held.retain(|_| {
        position += 1;
        met.binary_search(&(position - 1)).is_err()
    });
    let mut stored = Vec::with_capacity(answered.len());
    let mut answered = answered.into_iter();
    let displaced = displaced.iter().map(|position| held_by.get(*position).and_then(Option::as_ref));
    for (held_by, mut standing) in displaced.zip(answered.by_ref()) {
        let Some(held_by) = held_by else {
            continue;
        };
        match standing.instance_id() {
            // clone: the instance and the note of it each name the identifier
            None => standing.set_instance_id(Some(held_by.clone())),
            Some(named) if named != held_by => settled.renamed.push(InstanceIdentity::from_identifier(held_by.clone())),
            Some(_) => {}
        }
        settled.replacing.extend(standing.instance_id().cloned());
        stored.push(standing);
    }
    stored.extend(answered);
    stored
}

/// The holders that answered `instance`, where it is held by an identifier the capture
/// of `mark` minted.
fn minted_for(mark: CaptureMark, instance: &InstanceDocument) -> Option<HolderSet> {
    mark.holders_of(&InstanceIdentity::from_identifier(instance.instance_id()?.clone())) // clone: an identity owns the identifier it is read from
}

/// Give every instance of `document` without an `instanceId` one of `mark`, the
/// Scope events aside. `holders_of` says which holders answered an instance of an
/// Attribute.
///
/// # Errors
///
/// Returns [`TemporalError`] when a minted identifier is none, which no mint is.
pub fn name_unnamed(
    document: &mut TemporalDocument,
    mark: CaptureMark,
    holders_of: impl Fn(&AttributeName, &InstanceDocument) -> HolderSet,
) -> Result<(), TemporalError> {
    let mut refused = None;
    document.reshape_instances(|name, instances| {
        for instance in instances.iter_mut().filter(|instance| !name.is_scope() && instance.instance_id().is_none()) {
            match mark.mint(holders_of(name, instance)).into_identifier() {
                Ok(minted) => instance.set_instance_id(Some(minted)),
                Err(error) => refused = Some(error),
            }
        }
    });
    match refused {
        Some(error) => Err(TemporalInvariant::RenderedInstance(HistoryRowRenderError::InstanceId(error)).into()),
        None => Ok(()),
    }
}

impl TemporalService {
    /// What `branch` holds of the Entity `document` is of that one of its
    /// instances may be, as `reading` says which are looked for. Nothing is read
    /// where none is.
    ///
    /// # Errors
    ///
    /// Returns the failure of reading the branch.
    pub async fn staged_part(&self, branch: &SnapshotTarget, document: &TemporalDocument, reading: StagedReading) -> Result<StagedPart, TemporalError> {
        let mut part = StagedPart::none(reading.mark);
        let Some(entity_id) = document.id() else {
            return Ok(part);
        };
        let sought = reading.sought(document);
        if sought != SoughtInstances::default() {
            for StagedInstance { attribute_name, document } in self.captured_history.staged_instances(branch, entity_id, sought).await? {
                part.attributes.entry(attribute_name).or_default().push(document);
            }
        }
        let scope = document.entity().attributes().get_key_value(properties::SCOPE.as_str());
        if let (SoughtScope::Events, Some((scope, member))) = (reading.scope, scope)
            && !member.instances().is_empty()
        {
            let events = self.captured_history.staged_scope_events(branch, entity_id).await?;
            part.attributes.insert(scope.clone(), events); // clone: the part outlives the evolution's borrow
        }
        Ok(part)
    }

    /// Take the instances `renamed` of the Entity `entity_id` out of `branch`:
    /// each is stored again under the name a holder gave it.
    ///
    /// # Errors
    ///
    /// Returns the failure of writing to the branch.
    pub async fn remove_staged_instances(&self, branch: &SnapshotTarget, entity_id: &Identifier, renamed: &[InstanceIdentity]) -> Result<(), TemporalError> {
        self.captured_history.remove_staged_instances(branch, entity_id, renamed).await
    }
}

#[cfg(test)]
mod tests;
