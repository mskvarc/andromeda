//! The current state of an entity whose Temporal Evolution a Snapshot captured
//! (clauses 4.5.5.3, 4.5.7 and 5.16.1.4).
//!
//! A captured evolution is no write of its instances: each was entered and last
//! modified where it was retrieved from (clause 4.8), so it keeps those times in
//! current state and is ordered by them.
//!
//! A Snapshot whose queries retrieved the entity itself has its state from them.
//! What the evolution holds beside it is history, and says nothing of what the
//! holders have now: the state may have an instance replaced by one no
//! observation dates, or none of an attribute that was deleted. Nor does the
//! entity regain a type, since an evolution keeps every one it ever had. In a
//! Snapshot of temporal queries alone the evolution is all there is to make a
//! state of.
//!
//! The evolution comes page after page, from either end of the window, so the
//! state depends on none of their order: of two instances clause 4.5.5.3 doesn't
//! tell apart the one stands whose expanded form comes first, and a deletion ends
//! what was recorded up to it, whichever page brings the two.
//!
//! The Snapshot dates an instance its holder answered without a time when it stores
//! its page. No holder can have answered an instant from the start of the capture on,
//! so such a one counts as none: the instance is the least current of those observed
//! with it, and a deletion ends it by its `observedAt`.

use crate::{
    document::{EntityDocument, instance_document::InstanceDocument},
    entity_state::EntityState,
    history::{
        current_state_fold::{CurrentStateFoldError, expired, insert_instance, leaves_unchanged, new_entity},
        instance_recency::InstanceRecency,
    },
    instance::Instance,
    operation::{attribute_write::remove_instance, instance_patch::new_instance, mutation_error::MutationError},
};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    identifier::Identifier,
    time::{date_time::NgsiLdDateTime, system_instant::SystemInstant},
    time_prop::TimeProp,
};
use chrono::{DateTime, Utc};
use std::{cmp::Ordering, collections::HashMap};

/// The latest deletion a capture met of each attribute instance of one entity, by
/// its attribute and `datasetId`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EndedInstances(HashMap<AttributeName, HashMap<Option<Identifier>, DateTime<Utc>>>);

impl EndedInstances {
    /// Note `instance`, of the attribute `name`, where it records a deletion.
    pub fn note(&mut self, name: &AttributeName, instance: &InstanceDocument) {
        let Some(deleted_at) = instance.deleted_at().map(NgsiLdDateTime::get) else {
            return;
        };
        // clone: the deletions outlive the page they came on
        let of_attribute = self.0.entry(name.clone()).or_default();
        let latest = of_attribute.entry(instance.dataset_id().cloned()).or_insert(deleted_at);
        *latest = deleted_at.max(*latest);
    }

    /// Whether a deletion ends the instance of the attribute `name` in
    /// `dataset_id` last recorded at `recorded_at`; one that carries no time is
    /// known to be no later.
    fn end(&self, name: &AttributeName, dataset_id: Option<&Identifier>, recorded_at: Option<DateTime<Utc>>) -> bool {
        let ended_at = self.0.get(name).and_then(|datasets| datasets.get(&dataset_id.cloned())); // clone: the key owns its identifier
        ended_at.is_some_and(|ended_at| recorded_at.is_none_or(|recorded_at| recorded_at <= *ended_at))
    }
}

/// What the current state of an entity a capture records the evolution of is made
/// of.
#[derive(Clone, Debug)]
pub enum StateSource {
    /// What a query of the Snapshot retrieved of the entity itself.
    Retrieved,
    /// The evolution, the deletions captured so far among it.
    FromHistory(EndedInstances),
}

/// The current state of an entity a capture records the evolution of.
#[derive(Clone, Debug)]
pub struct CapturedState {
    /// What it is made of.
    pub source: StateSource,
    /// When the capture began. An instant the Snapshot holds from then on is one the
    /// capture gave for a time no holder answered.
    pub began_at: DateTime<Utc>,
}

/// The current state of the entity `evolution` is captured of, `current` being the
/// one the Snapshot holds and `state` what it is made of; recorded at `at`.
///
/// Returns `None` where the evolution leaves the state as it was. A state made of
/// the history has every type the evolution names. The deletions of `state` have
/// to include those of `evolution`.
///
/// # Errors
///
/// As [`fold_into_current_state`](crate::history::current_state_fold::fold_into_current_state).
pub fn fold_captured(
    current: Option<&EntityState>,
    evolution: &EntityDocument,
    state: &CapturedState,
    at: DateTime<Utc>,
) -> Result<Option<EntityState>, CurrentStateFoldError> {
    let mut folded = match current {
        // clone: the fold builds the new current state from the stored one, sharing every attribute it does not touch.
        Some(current) => current.clone(),
        None => new_entity(evolution)?,
    };
    match &state.source {
        StateSource::Retrieved => {}
        StateSource::FromHistory(ended) => {
            folded.types_mut().extend(evolution.types().iter().cloned());
            for (name, member) in evolution.attributes() {
                for candidate in member.instances().iter().filter(|candidate| !expired(candidate, at)) {
                    stand(&mut folded, name, candidate, ended, state.began_at)?;
                }
            }
        }
    }
    Ok(match current {
        Some(current) if leaves_unchanged(current, &folded) => None,
        Some(_) | None => Some(folded),
    })
}

/// Let the captured `candidate` stand over the instance `state` holds under its
/// identity where it is the more current of the two and `ended` doesn't end it. One
/// that records a deletion ends the held one instead. A time from `began_at` on is
/// none a holder answered.
fn stand(
    state: &mut EntityState,
    name: &AttributeName,
    candidate: &InstanceDocument,
    ended: &EndedInstances,
    began_at: DateTime<Utc>,
) -> Result<(), MutationError> {
    let answered = |instant: Option<SystemInstant>| instant.map(SystemInstant::get).filter(|instant| *instant < began_at);
    let dataset_id = candidate.dataset_id();
    let held = state.attributes().get(name).and_then(|instances| instances.get(dataset_id));
    if candidate.deleted_at().is_some() {
        let recorded_at = |held: &Instance| {
            answered(held.modified_at())
                .or(answered(held.created_at()))
                .or(held.observed_at().map(NgsiLdDateTime::get))
        };
        if held.is_some_and(|held| ended.end(name, dataset_id, recorded_at(held))) {
            remove_instance(state.attributes_mut(), name, dataset_id);
        }
        return Ok(());
    }
    let recorded_at = answered(candidate.modified_at()).or(answered(candidate.created_at()));
    if ended.end(name, dataset_id, recorded_at.or_else(|| candidate.instant_on(TimeProp::Observed))) {
        return Ok(());
    }
    let mut instance = new_instance(name, candidate, None)?;
    instance.set_created_at(candidate.created_at());
    instance.set_modified_at(candidate.modified_at());
    let dated = |recency: InstanceRecency| InstanceRecency {
        modified_at: recency.modified_at.filter(|instant| *instant < began_at).or(Some(DateTime::<Utc>::MIN_UTC)),
        ..recency
    };
    let recency = dated(InstanceRecency::of_document(candidate));
    let stands = held.is_none_or(|held| match dated(InstanceRecency::of(held)).order(&recency) {
        Ordering::Less => true,
        Ordering::Equal => instance.content_text() < held.content_text(),
        Ordering::Greater => false,
    });
    if stands {
        insert_instance(state, name, dataset_id, instance);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{
        attribute_instances::AttributeInstances,
        document::{
            EntityDocument,
            attribute_member::AttributeMember,
            instance_document::InstanceDocument,
            slot::Slot,
            value_carrier::ValueCarrier,
            written_value::{ValueSlot, WrittenValue},
        },
        entity_state::EntityState,
        history::captured_state::{CapturedState, EndedInstances, StateSource, fold_captured},
        operation::speed_entity::{date_time, entity, instances, integer_of, name, number, property},
    };
    use andromeda_ngsi_ld_lexicon::{
        attribute_type::AttributeType,
        time::{date_time::NgsiLdDateTime, system_instant::SystemInstant},
    };
    use chrono::{DateTime, TimeDelta, Utc};
    use pretty_assertions::assert_eq;

    const V: &str = "https://example.org/v";

    fn on(day: u32) -> String {
        format!("2024-01-{day:02}T00:00:00Z")
    }

    fn captured_at() -> DateTime<Utc> {
        "2026-01-01T00:00:00Z".parse::<NgsiLdDateTime>().expect("a valid instant").get()
    }

    fn recorded(day: u32) -> SystemInstant {
        on(day).parse().expect("a valid instant")
    }

    /// `value`, observed and modified on the days of January given.
    fn instance(value: i64, observed: Option<u32>, modified: u32) -> InstanceDocument {
        InstanceDocument::builder()
            .family(Some(AttributeType::Property))
            .value(ValueSlot::Set(WrittenValue::Value(vec![number(value)])))
            .observed_at(observed.map(|day| Slot::Set(date_time(&on(day)))))
            .modified_at(Some(recorded(modified)))
            .build()
    }

    fn deletion(day: u32) -> InstanceDocument {
        InstanceDocument::builder()
            .family(Some(AttributeType::Property))
            .value(ValueSlot::Remove(ValueCarrier::Value))
            .deleted_at(Some(date_time(&on(day))))
            .build()
    }

    fn evolution(instances: &[&InstanceDocument]) -> EntityDocument {
        EntityDocument::new(
            Some("urn:ngsi-ld:Vehicle:1".parse().expect("a valid identifier")),
            vec!["https://example.com/Vehicle".parse().expect("a valid type")],
            None,
            None,
            [(
                name(V),
                AttributeMember::Instances(instances.iter().map(|instance| InstanceDocument::clone(instance)).collect()),
            )]
            .into_iter()
            .collect(),
        )
    }

    /// A state made of a history whose deletions are `ended`, of a capture that began
    /// at [`captured_at`].
    fn from_history(ended: EndedInstances) -> CapturedState {
        CapturedState {
            source: StateSource::FromHistory(ended),
            began_at: captured_at(),
        }
    }

    /// A state a query of the same capture retrieved.
    fn retrieved() -> CapturedState {
        CapturedState {
            source: StateSource::Retrieved,
            began_at: captured_at(),
        }
    }

    fn values(state: &EntityState) -> Vec<i64> {
        let held = state.attributes().get(V).into_iter().flat_map(AttributeInstances::iter);
        held.filter_map(|(_, instance)| integer_of(instance)).collect()
    }

    /// `instance` as a holder answers it that gives no time it recorded.
    fn unrecorded(mut instance: InstanceDocument) -> InstanceDocument {
        instance.forget_system_times();
        instance
    }

    /// The values the state holds once `pages` are captured in turn, each dating what
    /// it was answered without a time.
    fn captured(pages: &[Vec<&InstanceDocument>]) -> Vec<i64> {
        let mut ended = EndedInstances::default();
        let mut state: Option<EntityState> = None;
        for (page, minute) in pages.iter().zip(0..) {
            for instance in page {
                ended.note(&name(V), instance);
            }
            let at = captured_at() + TimeDelta::minutes(minute);
            let folded = fold_captured(state.as_ref(), &evolution(page), &from_history(ended.clone()), at).expect("foldable");
            state = folded.or(state);
            if let Some(state) = &mut state {
                state.complete_attribute_instants(SystemInstant::new(at));
            }
        }
        state.as_ref().map_or_default(values)
    }

    /// Clause 4.5.5.3: whichever page an instance comes on, and whichever end of
    /// the window the pages start from, the state is what all of them make at once.
    #[test]
    fn the_state_depends_on_no_order_of_the_pages() {
        let cases = [
            (vec![instance(1, Some(8), 8), instance(2, Some(9), 9)], vec![2]),
            (vec![instance(1, Some(8), 8), deletion(9)], vec![]),
            (vec![instance(1, Some(8), 8), deletion(9), instance(3, Some(7), 10)], vec![3]),
            (vec![instance(1, Some(8), 9), deletion(9), deletion(5)], vec![]),
            (vec![instance(1, Some(8), 8), instance(2, Some(8), 8)], vec![1]),
            (vec![instance(1, Some(8), 8), instance(2, Some(8), 9)], vec![2]),
            (vec![instance(1, None, 8), instance(2, None, 9)], vec![2]),
            (vec![unrecorded(instance(1, Some(8), 8)), deletion(12)], vec![]),
            (vec![unrecorded(instance(1, Some(13), 8)), deletion(12)], vec![1]),
            (vec![unrecorded(instance(1, None, 8)), unrecorded(instance(2, None, 9))], vec![1]),
            (vec![unrecorded(instance(1, None, 8)), instance(2, None, 9), instance(3, None, 7)], vec![2]),
        ];
        for (instances, expected) in &cases {
            let forwards: Vec<&InstanceDocument> = instances.iter().collect();
            let backwards: Vec<&InstanceDocument> = instances.iter().rev().collect();
            for order in [forwards, backwards] {
                let one_by_one: Vec<Vec<&InstanceDocument>> = order.iter().map(|instance| vec![*instance]).collect();
                assert_eq!(&captured(&one_by_one), expected, "{instances:?}");
                assert_eq!(&captured(&[order]), expected, "{instances:?} at once");
            }
        }
    }

    /// Clause 5.16.1.4 stores what each query retrieved. The entity itself was
    /// retrieved with 5, or without the attribute, and its history has other values.
    #[test]
    fn the_history_changes_nothing_of_a_state_that_was_retrieved() {
        let history = evolution(&[&instance(1, Some(8), 8), &deletion(9)]);
        let mut held = property(number(5));
        held.set_modified_at(Some(recorded(3)));
        for state in [entity(vec![(V, instances(vec![(None, held)]))]), entity(Vec::new())] {
            let folded = fold_captured(Some(&state), &history, &retrieved(), captured_at()).expect("foldable");
            assert_eq!(folded.map(|folded| values(&folded)), None);
        }
    }

    /// Clause 4.5.6: a Temporal Evolution has the types its entity had, also those
    /// it has no longer, so only a state made of the history takes them.
    #[test]
    fn an_entity_that_was_retrieved_regains_no_type_of_its_history() {
        let state = entity(Vec::new());
        let former = "https://example.org/Former".parse().expect("a type");
        let history = EntityDocument::new(None, vec![former], None, None, evolution(&[]).into_parts().attributes);
        let types = |captured: &CapturedState| {
            let folded = fold_captured(Some(&state), &history, captured, captured_at()).expect("foldable");
            folded.map(|folded| folded.types().iter().map(ToString::to_string).collect::<Vec<_>>())
        };
        assert_eq!(types(&retrieved()), None);
        let from_history = types(&from_history(EndedInstances::default())).expect("a type is added");
        assert!(from_history.iter().any(|name| name == "https://example.org/Former"), "{from_history:?}");
    }
}
