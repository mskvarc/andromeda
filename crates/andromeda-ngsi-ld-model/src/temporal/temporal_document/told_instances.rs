//! Which instance each answered one is, over all the answers at once (clauses
//! 4.5.5.3 and 4.5.7).
//!
//! An `instanceId` names an instance, so what the answers name is put together
//! first, every version with the others. An instance answered without one is then
//! told by what it holds, against every version met: the holder that lost its name
//! may have the one another holder has replaced. A holder answers an instance once,
//! so one it names is none of those it leaves unnamed, and each stands for one of
//! them at most.
//!
//! A version this broker holds may stand in place of what the answers have of an
//! instance and lie outside the part it reads. The records it stands over tell what
//! an unnamed instance is all the same, and none of them stands.
//!
//! Every choice is made by what the instances hold: names in their order, the most
//! current record first. So the order of the answers decides nothing.

use andromeda_ngsi_ld_entity::{
    document::instance_document::{InstanceDocument, restatement::InstanceMoment},
    history::instance_recency::{InstanceRecency, recorded_order, standing_order},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use std::{
    collections::{HashMap, hash_map::Entry},
    mem,
};

/// Which of two records of one instance stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Standing {
    /// The held one.
    Held,
    /// One answered, in its place.
    Answered,
}

/// One instance of an attribute, with what the answers have of it.
#[derive(Debug, Default)]
pub(super) struct ToldInstance {
    /// The `instanceId` the answers name it by.
    name: Option<Identifier>,
    /// The versions the answers name.
    versions: Vec<InstanceDocument>,
    /// Those of them a version held outside the part read stands in place of.
    superseded: Vec<InstanceDocument>,
    /// The answers that name it, by their position.
    named_by: Vec<usize>,
    /// The records of it that answers left unnamed.
    restatements: Vec<InstanceDocument>,
    /// The last answer that restated it.
    restated_by: Option<usize>,
}

impl ToldInstance {
    /// Whether any answer has the instance.
    pub(super) const fn is_answered(&self) -> bool {
        !self.versions.is_empty() || !self.superseded.is_empty() || !self.restatements.is_empty()
    }

    /// Every version the answers name.
    fn named_versions(&self) -> impl Iterator<Item = &InstanceDocument> {
        self.versions.iter().chain(&self.superseded)
    }

    /// The name and the records that may stand of the instance, `is_superseded`
    /// saying which of those without a name a version held elsewhere stands over.
    fn into_records(self, is_superseded: impl Fn(&Identifier, &InstanceDocument) -> bool) -> (Option<Identifier>, Vec<InstanceDocument>) {
        let ToldInstance {
            name,
            versions: mut records,
            mut restatements,
            ..
        } = self;
        restatements.retain(|record| !name.as_ref().is_some_and(|name| is_superseded(name, record)));
        records.append(&mut restatements);
        (name, records)
    }

    /// The version that stands of those the answers name and `held`, the one held.
    fn standing_beside<'i>(&'i self, held: Option<&'i InstanceDocument>) -> Option<&'i InstanceDocument> {
        let latest = self.versions.iter().max_by(|left, right| standing_order(left, right));
        match (held, latest) {
            (Some(held), Some(latest)) if !is_more_current(latest, held) => Some(held),
            (held, latest) => latest.or(held),
        }
    }

    /// Whether `answer` has the instance already.
    fn is_answered_by(&self, answer: usize) -> bool {
        self.restated_by == Some(answer) || self.named_by.contains(&answer)
    }

    /// Settle the records with `held`, the one held of the instance: which stands,
    /// left in its place under the name either has.
    ///
    /// The held one stays in a conflict clause 4.5.5.3 leaves indeterminate. One
    /// that holds the same and differs in the times its holder recorded takes its
    /// place where those are the later.
    pub(super) fn settle_with(self, held: &mut InstanceDocument, is_superseded: impl Fn(&Identifier, &InstanceDocument) -> bool) -> Standing {
        let (name, records) = self.into_records(is_superseded);
        let name = held.instance_id().cloned().or(name); // clone: the name outlives the record that gives it
        let (alike, others): (Vec<InstanceDocument>, Vec<InstanceDocument>) = records.into_iter().partition(|record| held.is_restated_by(record));
        let mut standing = Standing::Held;
        if let Some(latest) = most_current(alike).filter(|latest| recorded_order(latest, held).is_gt()) {
            *held = latest;
            standing = Standing::Answered;
        }
        if let Some(latest) = most_current(others).filter(|latest| is_more_current(latest, held)) {
            *held = latest;
            standing = Standing::Answered;
        }
        held.set_instance_id(name);
        standing
    }

    /// The record that stands of an instance answers alone have, under its name;
    /// `None` where a version held elsewhere stands over each.
    pub(super) fn into_standing(self, is_superseded: impl Fn(&Identifier, &InstanceDocument) -> bool) -> Option<InstanceDocument> {
        let (name, records) = self.into_records(is_superseded);
        let mut standing = most_current(records)?;
        if name.is_some() {
            standing.set_instance_id(name);
        }
        Some(standing)
    }
}

/// The instances of an attribute, told apart: each held one, at its position, and
/// after them those the answers alone have. `alike` says whether an instance without
/// a name is one that is known, and `is_superseded` whether a version held outside
/// the part read stands over a record of the instance it is given the name of.
pub(super) fn told_apart(
    held: &[InstanceDocument],
    answers: Vec<Vec<InstanceDocument>>,
    alike: impl Fn(&InstanceDocument, &InstanceDocument) -> bool,
    is_superseded: impl Fn(&Identifier, &InstanceDocument) -> bool,
) -> Vec<ToldInstance> {
    let mut told: Vec<ToldInstance> = held.iter().map(|_| ToldInstance::default()).collect();
    let unnamed = gather_named(held, answers, is_superseded, &mut told);
    if let Some(answered_alone) = told.get_mut(held.len()..) {
        answered_alone.sort_by_cached_key(|instance| instance.name.as_ref().map(ToString::to_string));
    }
    name_held(held, &alike, &mut told);
    tell_unnamed(held, unnamed, &alike, &mut told);
    told
}

/// Put every named instance of `answers` with the others of its `instanceId`, the
/// held one among them, and return the unnamed ones of each.
fn gather_named(
    held: &[InstanceDocument],
    answers: Vec<Vec<InstanceDocument>>,
    is_superseded: impl Fn(&Identifier, &InstanceDocument) -> bool,
    told: &mut Vec<ToldInstance>,
) -> Vec<Vec<InstanceDocument>> {
    let mut by_name = named_positions(held);
    let mut unnamed = Vec::with_capacity(answers.len());
    for (answer, instances) in answers.into_iter().enumerate() {
        let mut others = Vec::new();
        for instance in instances {
            // clone: the index names the instance beside its record
            let Some(name) = instance.instance_id().cloned() else {
                others.push(instance);
                continue;
            };
            let superseded = is_superseded(&name, &instance);
            let position = match by_name.entry(name) {
                Entry::Occupied(known) => *known.get(),
                Entry::Vacant(vacant) => {
                    told.push(ToldInstance {
                        name: Some(vacant.key().clone()), // clone: the index and the instance both hold the name
                        ..ToldInstance::default()
                    });
                    *vacant.insert(told.len() - 1)
                }
            };
            if let Some(known) = told.get_mut(position) {
                let versions = if superseded { &mut known.superseded } else { &mut known.versions };
                versions.push(instance);
                if known.named_by.last() != Some(&answer) {
                    known.named_by.push(answer);
                }
            }
        }
        unnamed.push(others);
    }
    unnamed
}

/// The position in `held` of the instance of each `instanceId`, the most current
/// where the holder stored more than one under it.
fn named_positions(held: &[InstanceDocument]) -> HashMap<Identifier, usize> {
    let mut positions = HashMap::new();
    for (position, instance) in held.iter().enumerate() {
        let Some(name) = instance.instance_id() else {
            continue;
        };
        let current = positions.entry(name.clone()).or_insert(position); // clone: the held instances change while the index lives
        if held.get(*current).is_some_and(|current| is_more_current(instance, current)) {
            *current = position;
        }
    }
    positions
}

/// Give each instance held without a name the one an answer has for it, and the
/// versions of that name with it.
fn name_held(held: &[InstanceDocument], alike: impl Fn(&InstanceDocument, &InstanceDocument) -> bool, told: &mut [ToldInstance]) {
    let mut unnamed: HashMap<InstanceMoment, Vec<usize>> = HashMap::new();
    for (position, instance) in held.iter().enumerate().filter(|(_, instance)| instance.instance_id().is_none()) {
        unnamed.entry(InstanceMoment::of(instance)).or_default().push(position);
    }
    if unnamed.is_empty() {
        return;
    }
    let Some((held_ones, answered_alone)) = told.split_at_mut_checked(held.len()) else {
        return;
    };
    for answered in answered_alone {
        answered.versions.sort_by(|left, right| standing_order(right, left));
        let found = answered.named_versions().find_map(|version| {
            let of_its_moment = unnamed.get_mut(&InstanceMoment::of(version))?;
            let found = of_its_moment
                .iter()
                .position(|position| held.get(*position).is_some_and(|held| alike(held, version)))?;
            Some(of_its_moment.remove(found))
        });
        if let Some(held_one) = found.and_then(|position| held_ones.get_mut(position)) {
            *held_one = mem::take(answered);
        }
    }
}

/// Put every instance of `unnamed`, by answer, with the one of `told` it restates,
/// and those that restate none with each other: of several alike, as many as the
/// answer that has most.
///
/// The most current of an answer is that of the ones known, and so on down, so two
/// holders of the same instances have them recorded in the same pairs.
fn tell_unnamed(
    held: &[InstanceDocument],
    unnamed: Vec<Vec<InstanceDocument>>,
    alike: impl Fn(&InstanceDocument, &InstanceDocument) -> bool,
    told: &mut Vec<ToldInstance>,
) {
    if unnamed.iter().all(Vec::is_empty) {
        return;
    }
    let known = by_moment(held, told);
    let mut restated_alone: HashMap<InstanceMoment, Vec<usize>> = HashMap::new();
    for (answer, mut instances) in unnamed.into_iter().enumerate() {
        instances.sort_by(|left, right| standing_order(right, left));
        for instance in instances {
            let moment = InstanceMoment::of(&instance);
            let free = |positions: Option<&Vec<usize>>, is_it: &dyn Fn(Option<&InstanceDocument>, &ToldInstance) -> bool| {
                positions.into_iter().flatten().copied().find(|position| {
                    let instance = told.get(*position);
                    instance.is_some_and(|told| !told.is_answered_by(answer) && is_it(held.get(*position), told))
                })
            };
            let position = free(known.get(&moment), &|held, told| {
                told.standing_beside(held).is_some_and(|standing| alike(standing, &instance))
            })
            .or_else(|| {
                free(known.get(&moment), &|held, told| {
                    held.into_iter().chain(told.named_versions()).any(|version| alike(version, &instance))
                })
            })
            .or_else(|| {
                free(restated_alone.get(&moment), &|_, told| {
                    told.restatements.first().is_some_and(|first| alike(first, &instance))
                })
            });
            let position = position.unwrap_or_else(|| {
                told.push(ToldInstance::default());
                restated_alone.entry(moment).or_default().push(told.len() - 1);
                told.len() - 1
            });
            if let Some(known) = told.get_mut(position) {
                known.restatements.push(instance);
                known.restated_by = Some(answer);
            }
        }
    }
}

/// The positions in `told` by the moment of each version of the instance there, the
/// most current of a moment first.
fn by_moment(held: &[InstanceDocument], told: &[ToldInstance]) -> HashMap<InstanceMoment, Vec<usize>> {
    let mut by_moment: HashMap<InstanceMoment, Vec<usize>> = HashMap::new();
    for (position, instance) in told.iter().enumerate() {
        for record in held.get(position).into_iter().chain(instance.named_versions()) {
            let known = by_moment.entry(InstanceMoment::of(record)).or_default();
            if known.last() != Some(&position) {
                known.push(position);
            }
        }
    }
    let standing = |position: usize| told.get(position).and_then(|instance| instance.standing_beside(held.get(position)));
    for positions in by_moment.values_mut() {
        positions.sort_by(|left, right| match (standing(*left), standing(*right)) {
            (Some(left), Some(right)) => recorded_order(right, left),
            (left, right) => right.is_some().cmp(&left.is_some()),
        });
    }
    by_moment
}

/// Whether `instance` is more current than `other`, which carries the same
/// `instanceId` (clause 4.5.5.3).
fn is_more_current(instance: &InstanceDocument, other: &InstanceDocument) -> bool {
    InstanceRecency::of_document(other).gives_way_to(&InstanceRecency::of_document(instance))
}

/// The record of `records` that stands, whichever came first.
fn most_current(records: impl IntoIterator<Item = InstanceDocument>) -> Option<InstanceDocument> {
    records.into_iter().max_by(standing_order)
}
