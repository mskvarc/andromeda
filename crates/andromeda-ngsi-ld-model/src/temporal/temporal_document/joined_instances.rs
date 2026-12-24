//! The instances of one attribute another holder answered, joining the ones
//! held (clauses 4.3.6.2, 4.5.5.3 and 5.7.3.4).
//!
//! An instance several holders have counts once. Its `instanceId` names it
//! where both answers carry one, and what it holds tells it otherwise. A holder
//! that lists two alike in one answer has two of them, so an instance told by
//! what it holds is looked for among the ones held before its answer came, and
//! each of those stands for one instance of the answer at most. Which answer
//! comes first therefore decides nothing.
//!
//! One holder answers an instance at one instant of the read, however many parts
//! its answer comes in, so two alike that stand apart there are two of its own.

use crate::temporal::temporal_document::MergeMode;
use andromeda_ngsi_ld_entity::{
    document::instance_document::{InstanceDocument, restatement::InstanceMoment},
    history::instance_recency::InstanceRecency,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use chrono::{DateTime, Utc};
use std::{cmp::Ordering, collections::HashMap};

/// What an answer did to the instances held of an attribute.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Joining {
    /// The positions of the held instances the answer has too, whichever record
    /// of each stands.
    pub(super) met: Vec<usize>,
    /// The positions of the held instances one of the answer stands in place
    /// of.
    pub(super) replaced: Vec<usize>,
    /// How many of its instances were added after the held ones.
    added: usize,
}

impl Joining {
    /// Whether the instances held are others than before the answer.
    pub(super) const fn is_change(&self) -> bool {
        self.added > 0 || !self.replaced.is_empty()
    }
}

/// Which of two records of one instance stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Standing {
    /// The held one.
    Held,
    /// The one answered, in its place.
    Answered,
}

/// Join `received`, what another holder answered of an attribute, with `held`
/// as `mode` says; `stands` is where an instance stands on the Temporal
/// Property of the read. A held instance keeps its position, and so does the
/// one that stands in its place.
pub(super) fn join_instances(
    held: &mut Vec<InstanceDocument>,
    received: Vec<InstanceDocument>,
    mode: MergeMode,
    stands: impl Fn(&InstanceDocument) -> Option<DateTime<Utc>>,
) -> Joining {
    match mode {
        MergeMode::Inclusive => join_answered(held, received),
        MergeMode::SameHolder => HeldInstances::of(held, &received).join(received, |standing, candidate| {
            stands(standing) == stands(candidate) && standing.is_restated_by(candidate)
        }),
        MergeMode::Auxiliary => {
            let before = held.len();
            for instance in received {
                supplement(held, instance, &stands);
            }
            Joining {
                added: held.len() - before,
                ..Joining::default()
            }
        }
    }
}

/// Join `received`, what an inclusive, exclusive or redirecting holder answered
/// of an attribute, with `held`, as [`join_instances`] does.
pub(super) fn join_answered(held: &mut Vec<InstanceDocument>, received: Vec<InstanceDocument>) -> Joining {
    HeldInstances::of(held, &received).join(received, InstanceDocument::is_restated_by)
}

/// Add `candidate`, an instance an auxiliary holder answered, where no held
/// instance of its `datasetId` stands at its instant (clause 5.7.3.4).
fn supplement(held: &mut Vec<InstanceDocument>, candidate: InstanceDocument, stands: impl Fn(&InstanceDocument) -> Option<DateTime<Utc>>) {
    let Some(instant) = stands(&candidate) else {
        return;
    };
    let taken = held
        .iter()
        .any(|instance| instance.dataset_id() == candidate.dataset_id() && stands(instance) == Some(instant));
    if !taken {
        held.push(candidate);
    }
}

/// The instances held of an attribute while one answer joins them, looked up
/// rather than searched: a history holds thousands.
struct HeldInstances<'h> {
    /// The instances.
    held: &'h mut Vec<InstanceDocument>,
    /// The position of the instance of each `instanceId`, the most current where
    /// the holder stored more than one under it.
    named: HashMap<Identifier, usize>,
    /// The positions of the instances held before the answer that stand for
    /// none of it yet, by their moment. Empty where every instance of both sides
    /// is named.
    unanswered: HashMap<InstanceMoment, Vec<usize>>,
    /// What the answer did so far.
    joining: Joining,
}

impl HeldInstances<'_> {
    /// `held`, with `received` to join it.
    fn of<'h>(held: &'h mut Vec<InstanceDocument>, received: &[InstanceDocument]) -> HeldInstances<'h> {
        let mut named = HashMap::new();
        let mut unanswered: HashMap<InstanceMoment, Vec<usize>> = HashMap::new();
        let all_named = held.iter().chain(received).all(|instance| instance.instance_id().is_some());
        for (position, instance) in held.iter().enumerate() {
            if let Some(id) = instance.instance_id() {
                // clone: the instances change while the answer joins them
                let current = named.entry(id.clone()).or_insert(position);
                if held.get(*current).is_some_and(|current| is_more_current(instance, current)) {
                    *current = position;
                }
            }
            if !all_named {
                unanswered.entry(InstanceMoment::of(instance)).or_default().push(position);
            }
        }
        HeldInstances {
            held,
            named,
            unanswered,
            joining: Joining::default(),
        }
    }

    /// Join `received`, the ones a held instance names first: what is left of
    /// the held ones is what the others may restate, as `alike` tells of a held
    /// one and one received.
    fn join(mut self, received: Vec<InstanceDocument>, alike: impl Fn(&InstanceDocument, &InstanceDocument) -> bool) -> Joining {
        let (named, others): (Vec<InstanceDocument>, Vec<InstanceDocument>) = received
            .into_iter()
            .partition(|instance| instance.instance_id().is_some_and(|id| self.named.contains_key(id)));
        for instance in named.into_iter().chain(others) {
            self.place(instance, &alike);
        }
        self.joining
    }

    /// Place `candidate`: in one with the held instance it is, or beside them.
    fn place(&mut self, candidate: InstanceDocument, alike: &impl Fn(&InstanceDocument, &InstanceDocument) -> bool) {
        let named = candidate.instance_id().and_then(|id| self.named.get(id)).copied();
        if let Some((position, standing)) = named.and_then(|position| Some((position, self.held.get_mut(position)?))) {
            if let Some(unanswered) = self.unanswered.get_mut(&InstanceMoment::of(standing)) {
                unanswered.retain(|held| *held != position);
            }
            let stands = settle_conflict(standing, candidate);
            self.stood(position, stands);
            return;
        }
        let restated = self.take_restated(&candidate, alike);
        let position = restated.unwrap_or(self.held.len());
        if let Some(id) = candidate.instance_id() {
            self.named.insert(id.clone(), position); // clone: the instance joins the held ones the index is of
        }
        if let Some(standing) = restated.and_then(|position| self.held.get_mut(position)) {
            let stands = settle_restatement(standing, candidate);
            self.stood(position, stands);
            return;
        }
        self.held.push(candidate);
        self.joining.added += 1;
    }

    /// Note that the answer has the instance at `position` too, and which record
    /// of it `stands`.
    fn stood(&mut self, position: usize, stands: Standing) {
        self.joining.met.push(position);
        match stands {
            Standing::Held => {}
            Standing::Answered => self.joining.replaced.push(position),
        }
    }

    /// The position of the held instance `candidate` restates, which stands for
    /// no other of the answer from now on.
    fn take_restated(&mut self, candidate: &InstanceDocument, alike: &impl Fn(&InstanceDocument, &InstanceDocument) -> bool) -> Option<usize> {
        let unanswered = self.unanswered.get_mut(&InstanceMoment::of(candidate))?;
        let found = unanswered
            .iter()
            .position(|position| self.held.get(*position).is_some_and(|standing| alike(standing, candidate)))?;
        Some(unanswered.remove(found))
    }
}

/// Whether `instance` is more current than `other`, which carries the same
/// `instanceId` (clause 4.5.5.3).
fn is_more_current(instance: &InstanceDocument, other: &InstanceDocument) -> bool {
    InstanceRecency::of_document(instance).order(&InstanceRecency::of_document(other)).is_gt()
}

/// Settle `standing` and `candidate`, which carry one `instanceId`.
///
/// Two holders answering it with different data are in conflict, and clause
/// 4.5.5.3 keeps the more current: the held instance stays unless the
/// candidate's `observedAt`, then its `modifiedAt`, is the more recent.
fn settle_conflict(standing: &mut InstanceDocument, candidate: InstanceDocument) -> Standing {
    if is_more_current(&candidate, standing) {
        *standing = candidate;
        Standing::Answered
    } else {
        Standing::Held
    }
}

/// Whether `instance` is more current than `other` (clause 4.5.5.3).
fn is_more_current(instance: &InstanceDocument, other: &InstanceDocument) -> bool {
    InstanceRecency::of_document(instance).order(&InstanceRecency::of_document(other)) == Ordering::Greater
}

/// Settle `standing` and `candidate`, one instance told by what it holds.
///
/// They differ in the times their holders recorded alone, so the one modified
/// later stands (clause 4.5.5.3), and one that carries a time the other lacks
/// before that one. It goes by the `instanceId` either carries, which a client
/// modifies or deletes the instance by (clause 4.5.7).
fn settle_restatement(standing: &mut InstanceDocument, candidate: InstanceDocument) -> Standing {
    let name = standing.instance_id().or(candidate.instance_id()).cloned(); // clone: the name outlives the instance that gives it
    let recorded = |instance: &InstanceDocument| (instance.modified_at(), instance.created_at());
    let order = InstanceRecency::of_document(standing)
        .order(&InstanceRecency::of_document(&candidate))
        .then_with(|| recorded(standing).cmp(&recorded(&candidate)));
    let stands = match order {
        Ordering::Less => {
            *standing = candidate;
            Standing::Answered
        }
        Ordering::Equal | Ordering::Greater => Standing::Held,
    };
    standing.set_instance_id(name);
    stands
}

#[cfg(test)]
mod tests {
    use crate::temporal::temporal_document::{MergeMode, joined_instances::join_instances};
    use andromeda_ngsi_ld_entity::document::{instance_document::InstanceDocument, slot::Slot};
    use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time::system_instant::SystemInstant, time_prop::TimeProp};
    use pretty_assertions::assert_eq;
    use std::slice;

    /// The instance observed on `day` of January, named `id` when given, as its
    /// holder recorded it on `modified` of February.
    fn observed(day: u32, id: Option<&str>, modified: Option<u32>) -> InstanceDocument {
        InstanceDocument::builder()
            .observed_at(Some(Slot::Set(format!("2024-01-{day:02}T00:00:00Z").parse().expect("an instant"))))
            .modified_at(modified.map(|day| format!("2024-02-{day:02}T00:00:00Z").parse::<SystemInstant>().expect("an instant")))
            .instance_id(id.map(|id| id.parse::<Identifier>().expect("an identifier")))
            .build()
    }

    /// The instances `answers` make together, each joining the ones before it.
    fn joined(answers: &[&[InstanceDocument]], mode: MergeMode) -> Vec<InstanceDocument> {
        let mut held = Vec::new();
        for answer in answers {
            join_instances(&mut held, answer.to_vec(), mode, |instance| instance.instant_on(TimeProp::Observed));
        }
        held.sort_by_key(|instance| (instance.instant_on(TimeProp::Observed), instance.instance_id().map(ToString::to_string)));
        held
    }

    /// Two alike in one answer are two, and the same two in the next answer are
    /// those: the answers together have as many as the one that has most.
    #[test]
    fn answers_hold_as_many_alike_as_the_one_that_has_most() {
        let alike = |count: usize| vec![observed(1, None, None); count];
        for (first, second, together) in [(1, 1, 1), (1, 2, 2), (2, 1, 2), (2, 2, 2), (3, 2, 3)] {
            let answers = [alike(first), alike(second), alike(first)];
            let held = joined(&[&answers[0], &answers[1], &answers[2]], MergeMode::Inclusive);
            assert_eq!(held.len(), together, "{first} beside {second}");
        }
    }

    /// Whichever answer comes first, the instance goes by the `instanceId` one
    /// of them carries and stands as it was modified last (clause 4.5.5.3).
    #[test]
    fn an_instance_one_holder_names_keeps_its_name_in_either_order() {
        let (named, unnamed) = (observed(1, Some("urn:i:1"), Some(1)), observed(1, None, Some(2)));
        let undated = observed(1, None, None);
        let expected = [observed(1, Some("urn:i:1"), Some(2))];
        for answers in [
            [&named, &unnamed, &undated],
            [&unnamed, &named, &undated],
            [&undated, &unnamed, &named],
            [&undated, &named, &unnamed],
        ] {
            let answers = answers.map(slice::from_ref);
            assert_eq!(joined(&answers, MergeMode::Inclusive), expected);
        }
    }

    /// The parts of one holder's answer hold different instances but for the ones at
    /// the instant two parts meet at (clause 6.3.10). Two alike recorded at two
    /// instants are two there, and one between two holders.
    #[test]
    fn two_alike_of_one_holder_that_stand_apart_are_two() {
        let recorded = |day: u32| observed(1, None, Some(day));
        let days = |mode: MergeMode, parts: [&[u32]; 2]| -> Vec<Option<SystemInstant>> {
            let mut held = Vec::new();
            for part in parts {
                let part = part.iter().map(|day| recorded(*day)).collect();
                join_instances(&mut held, part, mode, |instance| instance.instant_on(TimeProp::Modified));
            }
            held.iter().map(InstanceDocument::modified_at).collect()
        };
        let on = |days: &[u32]| -> Vec<Option<SystemInstant>> { days.iter().map(|day| recorded(*day).modified_at()).collect() };
        for (parts, of_one_holder, of_two) in [
            ([&[1][..], &[2][..]], &[1, 2][..], &[2][..]),
            ([&[1, 2], &[2, 3]], &[1, 2, 3], &[2, 3]),
            ([&[1, 1], &[1, 1, 1]], &[1, 1, 1], &[1, 1, 1]),
            ([&[2], &[1, 2]], &[2, 1], &[2, 2]),
        ] {
            assert_eq!(days(MergeMode::SameHolder, parts), on(of_one_holder), "{parts:?}");
            assert_eq!(days(MergeMode::Inclusive, parts), on(of_two), "{parts:?}");
        }
    }

    /// Two instances two holders name apart are two, and a third holder's like
    /// them without a name is one of them.
    #[test]
    fn an_unnamed_instance_adds_none_to_two_named_apart() {
        let answers = [observed(1, Some("urn:i:1"), None), observed(1, Some("urn:i:2"), None), observed(1, None, None)];
        for order in [[0, 1, 2], [0, 2, 1], [2, 0, 1], [2, 1, 0]] {
            let answers = order.map(|position| slice::from_ref(&answers[position]));
            let names: Vec<Option<String>> = joined(&answers, MergeMode::Inclusive)
                .iter()
                .map(|instance| instance.instance_id().map(ToString::to_string))
                .collect();
            assert_eq!(names, [Some("urn:i:1".to_owned()), Some("urn:i:2".to_owned())], "{order:?}");
        }
    }

    /// The instance of a named one's `instanceId` is that one, wherever it stands
    /// in the answer, so the one beside it like it is another.
    #[test]
    fn a_named_instance_is_answered_by_its_name_before_its_likes() {
        let held = [observed(1, Some("urn:i:1"), None)];
        let (named, unnamed) = (observed(1, Some("urn:i:1"), None), observed(1, None, None));
        for answer in [[named.clone(), unnamed.clone()], [unnamed, named]] {
            assert_eq!(joined(&[&held, &answer], MergeMode::Inclusive).len(), 2);
            assert_eq!(joined(&[&answer, &held], MergeMode::Inclusive).len(), 2);
        }
    }

    /// A history can hold one `instanceId` twice. An answered version is weighed
    /// against the more current of the two (clause 4.5.5.3), in whichever order
    /// they are held.
    #[test]
    fn a_version_is_weighed_against_the_most_current_one_held() {
        let version = |day: u32| observed(day, Some("urn:i:1"), None);
        let days = |answered: u32, mut held: Vec<InstanceDocument>| {
            join_instances(&mut held, vec![version(answered)], MergeMode::Inclusive, |instance| {
                instance.instant_on(TimeProp::Observed)
            });
            held.sort_by_key(|instance| instance.instant_on(TimeProp::Observed));
            held
        };
        for held in [[version(1), version(20)], [version(20), version(1)]] {
            assert_eq!(days(10, held.to_vec()), [version(1), version(20)]);
            assert_eq!(days(25, held.to_vec()), [version(1), version(25)]);
        }
    }

    #[test]
    fn an_answer_that_only_repeats_what_is_held_changes_nothing() {
        let mut held = vec![observed(1, None, Some(1)), observed(2, Some("urn:i:2"), Some(1))];
        let repeated = held.clone();
        let stands = |instance: &InstanceDocument| instance.instant_on(TimeProp::Observed);
        assert!(!join_instances(&mut held, repeated.clone(), MergeMode::Inclusive, stands).is_change());
        assert_eq!(held, repeated);
    }

    /// A holder can have stored two versions of an instance under its
    /// `instanceId`. Another that has the current one adds nothing, and a later
    /// version takes the place of that one alone.
    #[test]
    fn an_instance_held_twice_is_met_in_its_current_version() {
        let (older, current, later) = (
            observed(1, Some("urn:i:1"), Some(1)),
            observed(8, Some("urn:i:1"), Some(2)),
            observed(9, Some("urn:i:1"), Some(3)),
        );
        for held in [[&older, &current], [&current, &older]] {
            for (answer, expected) in [
                (vec![current.clone()], [&older, &current]),
                (vec![older.clone(), current.clone()], [&older, &current]),
                (vec![later.clone()], [&older, &later]),
            ] {
                let mut held = held.map(InstanceDocument::clone).to_vec();
                join_instances(&mut held, answer.clone(), MergeMode::Inclusive, |instance| {
                    instance.instant_on(TimeProp::Observed)
                });
                held.sort_by_key(|instance| instance.instant_on(TimeProp::Observed));
                assert_eq!(held.iter().collect::<Vec<_>>(), expected, "{answer:?}");
            }
        }
    }
}
