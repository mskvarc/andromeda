//! The instances of one attribute other holders answered, joining the ones held
//! (clauses 4.3.6.2, 4.5.5.3 and 5.7.3.4).
//!
//! An instance several holders have counts once. Its `instanceId` names it
//! where both answers carry one, and what it holds tells it otherwise. A holder
//! that lists two alike in one answer has two of them. The answers are read
//! together, so which of them comes first decides nothing: neither which instances
//! there are, nor which record of one stands.
//!
//! One holder answers an instance at one instant of the read, however many parts
//! its answer comes in, so two alike that stand apart there are two of its own.

use crate::temporal::temporal_document::{
    MergeMode,
    told_instances::{Standing, told_apart},
};
use andromeda_ngsi_ld_entity::{
    document::instance_document::InstanceDocument,
    history::instance_recency::{recorded_order, standing_order},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use chrono::{DateTime, Utc};
use std::collections::BTreeSet;

/// What answers did to the instances held of an attribute.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Joining {
    /// The positions of the held instances the answers have too, whichever record
    /// of each stands, in order.
    pub(super) met: Vec<usize>,
    /// The positions of the held instances one of an answer stands in place of, in
    /// order.
    pub(super) replaced: Vec<usize>,
    /// How many instances of the answers were added after the held ones.
    added: usize,
}

impl Joining {
    /// Whether the instances held are others than before the answers.
    pub(super) const fn is_change(&self) -> bool {
        self.added > 0 || !self.replaced.is_empty()
    }

    /// What these answers and then those of `next` did.
    fn followed_by(self, next: Joining) -> Joining {
        let either = |first: Vec<usize>, second: Vec<usize>| first.into_iter().chain(second).collect::<BTreeSet<usize>>().into_iter().collect();
        Joining {
            met: either(self.met, next.met),
            replaced: either(self.replaced, next.replaced),
            added: self.added + next.added,
        }
    }
}

/// Join `answers`, what other holders answered of an attribute, with `held`, each
/// as its mode says; `stands` is where an instance stands on the Temporal Property
/// of the read, and `is_superseded` whether a version held outside `held` stands in
/// place of a record of the instance it is given the name of. A held instance keeps
/// its position, and so does the one that stands in its place.
///
/// The parts of the holder of `held` join it before what the others answered. The
/// auxiliary answers follow: what they add depends on what every other holder has.
/// Where no other has an instance, those they give no place are told apart as any
/// holder's are.
pub(super) fn join_instances(
    held: &mut Vec<InstanceDocument>,
    answers: Vec<(Vec<InstanceDocument>, MergeMode)>,
    stands: impl Fn(&InstanceDocument) -> Option<DateTime<Utc>>,
    is_superseded: impl Fn(&Identifier, &InstanceDocument) -> bool,
) -> Joining {
    let mut parts = Vec::new();
    let mut contributed = Vec::new();
    let mut supplements = Vec::new();
    for (instances, mode) in answers {
        match mode {
            MergeMode::SameHolder => parts.push(instances),
            MergeMode::Inclusive => contributed.push(instances),
            MergeMode::Auxiliary => supplements.push(instances),
        }
    }
    let of_one_holder = |standing: &InstanceDocument, instance: &InstanceDocument| stands(standing) == stands(instance) && standing.is_restated_by(instance);
    let continued = join_told(held, parts, of_one_holder, &is_superseded);
    if held.is_empty() && contributed.is_empty() {
        contributed = supplements
            .iter_mut()
            .map(|instances| instances.extract_if(.., |instance| stands(instance).is_none()).collect())
            .collect();
    }
    let mut joining = continued.followed_by(join_answered(held, contributed, &is_superseded));
    let joined = held.len();
    let mut supplements: Vec<InstanceDocument> = supplements.into_iter().flatten().collect();
    supplements.retain(|instance| !instance.instance_id().is_some_and(|instance_id| is_superseded(instance_id, instance)));
    supplements.sort_by(|left, right| standing_order(right, left));
    for instance in supplements {
        supplement(held, instance, &stands);
    }
    joining.added += held.len() - joined;
    joining
}

/// Join `answers`, what inclusive, exclusive or redirecting holders answered of an
/// attribute, with `held`, as [`join_instances`] does.
pub(super) fn join_answered(
    held: &mut Vec<InstanceDocument>,
    answers: Vec<Vec<InstanceDocument>>,
    is_superseded: impl Fn(&Identifier, &InstanceDocument) -> bool,
) -> Joining {
    join_told(held, answers, InstanceDocument::is_restated_by, is_superseded)
}

/// Join `answers` with `held`, `alike` telling whether an instance answered without
/// an `instanceId` is one that is known.
fn join_told(
    held: &mut Vec<InstanceDocument>,
    answers: Vec<Vec<InstanceDocument>>,
    alike: impl Fn(&InstanceDocument, &InstanceDocument) -> bool,
    is_superseded: impl Fn(&Identifier, &InstanceDocument) -> bool,
) -> Joining {
    let mut told = told_apart(held, answers, alike, &is_superseded).into_iter();
    let mut joining = Joining::default();
    for (position, (instance, told)) in held.iter_mut().zip(told.by_ref()).enumerate() {
        if !told.is_answered() {
            continue;
        }
        joining.met.push(position);
        match told.settle_with(instance, &is_superseded) {
            Standing::Held => {}
            Standing::Answered => joining.replaced.push(position),
        }
    }
    let mut added: Vec<InstanceDocument> = told.filter_map(|told| told.into_standing(&is_superseded)).collect();
    // Instances of one instant are listed as they are added, so what they hold orders them too.
    added.sort_by(|left, right| recorded_order(left, right).then_with(|| standing_order(right, left)));
    joining.added = added.len();
    held.extend(added);
    joining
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

#[cfg(test)]
mod tests {
    use crate::temporal::temporal_document::{MergeMode, joined_instances::join_instances};
    use andromeda_ngsi_ld_entity::{
        document::{
            instance_document::InstanceDocument,
            slot::Slot,
            written_value::{ValueSlot, WrittenValue},
        },
        expanded_value::ExpandedValue,
        literal::{Literal, LiteralValue},
    };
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

    /// [`observed`] on January 1, holding `value`.
    fn holding(value: &str, id: Option<&str>, modified: Option<u32>) -> InstanceDocument {
        let mut instance = observed(1, id, modified);
        let literal = Literal::plain(LiteralValue::String(value.into()));
        instance.set_value(ValueSlot::Set(WrittenValue::Value(vec![ExpandedValue::Literal(literal)])));
        instance
    }

    /// The instances `answers` make together with `held`.
    fn beside(mut held: Vec<InstanceDocument>, answers: &[&[InstanceDocument]], mode: MergeMode) -> Vec<InstanceDocument> {
        let answers = answers.iter().map(|answer| (answer.to_vec(), mode)).collect();
        join_instances(&mut held, answers, |instance| instance.instant_on(TimeProp::Observed), |_, _| false);
        held.sort_by_key(|instance| (instance.instant_on(TimeProp::Observed), instance.instance_id().map(ToString::to_string)));
        held
    }

    /// The instances `answers` make together, whether they are read at once or each
    /// joins the ones before it.
    fn joined(answers: &[&[InstanceDocument]], mode: MergeMode) -> Vec<InstanceDocument> {
        let together = beside(Vec::new(), answers, mode);
        let in_turn = answers.iter().fold(Vec::new(), |held, answer| beside(held, slice::from_ref(answer), mode));
        assert_eq!(together, in_turn);
        together
    }

    /// Every order of the numbers below `count`.
    fn orders(count: usize) -> Vec<Vec<usize>> {
        (0..count).fold(vec![Vec::new()], |orders, next| {
            orders
                .iter()
                .flat_map(|order| {
                    (0..=order.len()).map(move |place| {
                        let mut order = order.clone();
                        order.insert(place, next);
                        order
                    })
                })
                .collect()
        })
    }

    /// Clause 4.5.5.3: one holder answers a value without its `instanceId`, another
    /// names it, and a third holds the version that replaced it. There is one
    /// instance, the later version, whoever answers first.
    #[test]
    fn an_unnamed_instance_is_told_against_every_version_whoever_answers_first() {
        let (unnamed, earlier, later) = (
            vec![holding("4", None, Some(1))],
            vec![holding("4", Some("urn:i:1"), Some(1))],
            vec![holding("50", Some("urn:i:1"), Some(2))],
        );
        let answers = [&unnamed, &earlier, &later, &unnamed];
        for order in orders(answers.len()) {
            let answers: Vec<&[InstanceDocument]> = order.iter().map(|position| answers[*position].as_slice()).collect();
            assert_eq!(beside(Vec::new(), &answers, MergeMode::Inclusive), later, "{order:?}");
            assert_eq!(beside(later.clone(), &answers, MergeMode::Inclusive), later, "{order:?} beside the later");
            assert_eq!(beside(earlier.clone(), &answers, MergeMode::Inclusive), later, "{order:?} beside the earlier");
            assert_eq!(beside(unnamed.clone(), &answers, MergeMode::Inclusive), later, "{order:?} beside the unnamed");
        }
    }

    /// Four holders of alike instances, versions no time tells apart and names of
    /// their own: the answers make the same instances in every order.
    #[test]
    fn the_order_of_the_answers_decides_nothing() {
        let answers = [
            vec![holding("4", None, None), holding("4", None, Some(3)), holding("5", None, Some(1))],
            vec![
                holding("4", Some("urn:i:1"), Some(1)),
                holding("4", Some("urn:i:2"), None),
                holding("5", None, None),
            ],
            vec![holding("5", Some("urn:i:1"), Some(1)), holding("4", None, Some(2)), holding("4", None, Some(2))],
            vec![
                holding("6", Some("urn:i:2"), None),
                holding("4", Some("urn:i:3"), Some(2)),
                holding("5", None, Some(4)),
            ],
        ];
        for mode in [MergeMode::Inclusive, MergeMode::Auxiliary] {
            for held in [Vec::new(), vec![holding("4", None, Some(1)), holding("5", Some("urn:i:2"), None)]] {
                let mut made = orders(answers.len()).into_iter().map(|order| {
                    let answers: Vec<&[InstanceDocument]> = order.iter().map(|position| answers[*position].as_slice()).collect();
                    beside(held.clone(), &answers, mode)
                });
                let first = made.next().expect("an order");
                assert!(made.all(|made| made == first), "{mode:?} beside {held:?}");
            }
        }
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
                join_instances(&mut held, vec![(part, mode)], |instance| instance.instant_on(TimeProp::Modified), |_, _| false);
            }
            held.iter().map(InstanceDocument::modified_at).collect()
        };
        let on = |days: &[u32]| -> Vec<Option<SystemInstant>> { days.iter().map(|day| recorded(*day).modified_at()).collect() };
        for (parts, of_one_holder, of_two) in [
            ([&[1][..], &[2][..]], &[1, 2][..], &[2][..]),
            ([&[1, 2], &[2, 3]], &[1, 2, 3], &[2, 3]),
            ([&[1, 1], &[1, 1, 1]], &[1, 1, 1], &[1, 1, 1]),
            ([&[2], &[1, 2]], &[2, 1], &[2, 1]),
            ([&[1, 2], &[2]], &[1, 2], &[1, 2]),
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
            let answers = vec![(vec![version(answered)], MergeMode::Inclusive)];
            join_instances(&mut held, answers, |instance| instance.instant_on(TimeProp::Observed), |_, _| false);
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
        assert!(!join_instances(&mut held, vec![(repeated.clone(), MergeMode::Inclusive)], stands, |_, _| false).is_change());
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
                let answers = vec![(answer.clone(), MergeMode::Inclusive)];
                join_instances(&mut held, answers, |instance| instance.instant_on(TimeProp::Observed), |_, _| false);
                held.sort_by_key(|instance| instance.instant_on(TimeProp::Observed));
                assert_eq!(held.iter().collect::<Vec<_>>(), expected, "{answer:?}");
            }
        }
    }
}
