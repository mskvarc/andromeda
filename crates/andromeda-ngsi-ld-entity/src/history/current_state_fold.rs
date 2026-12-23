//! Folding attribute instances added to a Temporal Evolution into the entity's
//! current state.
//!
//! A Temporal Evolution (clause 5.2.20) may carry many instances of one
//! attribute under one `datasetId`, while current state holds at most one
//! (clause 4.5.5). The instances a Temporal API write adds therefore reach
//! current state through clause 4.5.5.3's rule for the most current instance:
//! past-due instances are discarded, then the most recent `observedAt` stands,
//! then the most recent `modifiedAt`. The instance being added is the newest
//! write, so it stands unless an `observedAt` says it is older: an older
//! observation than the held one, or none against a held one that carries
//! one. A backfill of observations older than current state changes no
//! attribute.
//! Neither does the end of an instance current state does not hold, nor an
//! instance restating a held one: a fold that changes nothing reports current
//! state unchanged, so the entity keeps its `modifiedAt` (clause 4.8).
//!
//! A Temporal Evolution a Snapshot captured is no write of its instances: each
//! was entered and last modified where it was retrieved from (clauses 4.8 and
//! 5.16.1.4), so it keeps those times in current state and is ordered by them.
//!
//! Entity Type names carry no instant, so clause 4.5.5.3 never makes one the
//! older: a type the fragment names that the entity lacks is added whether or
//! not an instance stands, as clauses 5.6.11.4 and 5.6.12.4 add it to the
//! Temporal Evolution.

use crate::{
    attribute_instances::AttributeInstances,
    attributes::Attributes,
    document::{EntityDocument, instance_document::InstanceDocument, slot::Slot},
    entity_state::EntityState,
    entity_types::EntityTypes,
    history::instance_recency::InstanceRecency,
    operation::{attribute_write::remove_instance, instance_patch::new_instance, mutation_error::MutationError},
};
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use chrono::{DateTime, Utc};
use std::cmp::Ordering;
use thiserror::Error;

/// How the instances a fold adds came to the Temporal Evolution, which says
/// whose clause 4.8 times they carry in current state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EvolutionOrigin {
    /// A write states them, and the instant it was accepted at is theirs.
    Written,
    /// A Snapshot captured them, with the times they were answered with.
    Captured,
}

/// A Temporal Evolution fragment that cannot be folded into current state.
#[derive(Debug, Error)]
pub enum CurrentStateFoldError {
    /// The fragment creates the entity but names no identifier.
    #[error("the Temporal Evolution fragment creating an entity carries no '@id'")]
    MissingId,
    /// The fragment creates the entity but names no type (clause 4.5.1).
    #[error("the Temporal Evolution fragment creating an entity carries no type")]
    MissingType,
    /// A standing instance cannot be current state.
    #[error(transparent)]
    Instance(#[from] MutationError),
}

/// Fold the attribute instances of `evolution`, of the origin `origin`, into
/// `current`, the entity's current state, or into a new entity when there is
/// none, at the write instant `at` (clauses 4.5.5.3, 4.5.7, 5.6.11.4).
///
/// Returns the entity's current state after the fold, or `None` when current
/// state existed and the fold left it as it was: the fragment names no type
/// it lacked, and every attribute holds instances of the content it held
/// ([`Attributes::same_content`]). A new entity is always created, with the
/// fragment's identifier, types and scope, even when no instance of the
/// fragment stands. The fragment's types are added to the entity's. The
/// instances keep their members except `instanceId`, which identifies an
/// instance of the Temporal Evolution and has no place in current state
/// (clause 4.5.7).
///
/// # Errors
///
/// Returns [`CurrentStateFoldError::MissingId`] or
/// [`CurrentStateFoldError::MissingType`] when the fragment creates an entity
/// it does not identify, and [`CurrentStateFoldError::Instance`] when a
/// standing instance cannot be state.
pub fn fold_into_current_state(
    current: Option<&EntityState>,
    evolution: &EntityDocument,
    origin: EvolutionOrigin,
    at: DateTime<Utc>,
) -> Result<Option<EntityState>, CurrentStateFoldError> {
    let mut state = match current {
        // clone: the fold builds the new current state from the stored one, sharing every attribute it does not touch.
        Some(current) => current.clone(),
        None => new_entity(evolution)?,
    };
    state.types_mut().extend(evolution.types().iter().cloned());
    for (name, member) in evolution.attributes() {
        for candidate in member.instances().iter().filter(|candidate| !expired(candidate, at)) {
            stand(&mut state, name, candidate, origin, at)?;
        }
    }
    Ok(match current {
        Some(current) if leaves_unchanged(current, &state) => None,
        Some(_) | None => Some(state),
    })
}

/// Whether the fold turned `current` into a `folded` state holding the same
/// types and attribute content, system times aside.
///
/// Clause 4.8 moves `modifiedAt` when an Entity "was last modified" and
/// clause 5.8.6 notifies a change only for a value "different than the
/// existing one". The end of an instance current state does not hold, a
/// restatement of a held instance and a backfill older than it all leave
/// current state as it was, and so does a fragment whose later instance
/// undoes an earlier one, so the test reads the folded state whole rather
/// than each candidate's standing.
fn leaves_unchanged(current: &EntityState, folded: &EntityState) -> bool {
    current.types() == folded.types() && current.attributes().same_content(folded.attributes())
}

/// Let `candidate` stand over the instance `state` holds under its identity
/// when clause 4.5.5.3 does not make it the older one.
///
/// A candidate recording a deletion (it carries `deletedAt`, clause 4.5.7)
/// removes the held instance instead of replacing it.
fn stand(state: &mut EntityState, name: &AttributeName, candidate: &InstanceDocument, origin: EvolutionOrigin, at: DateTime<Utc>) -> Result<(), MutationError> {
    let dataset_id = candidate.dataset_id();
    let held = state.attributes().get(name).and_then(|instances| instances.get(dataset_id));
    let answered = InstanceRecency::of_document(candidate);
    let candidate_recency = InstanceRecency {
        modified_at: match origin {
            // The candidate is the newest write, so only `observedAt` can make
            // it the older instance.
            EvolutionOrigin::Written => Some(at),
            EvolutionOrigin::Captured => answered.modified_at.or(Some(at)),
        },
        ..answered
    };
    if held.is_some_and(|held| InstanceRecency::of(held).order(&candidate_recency) == Ordering::Greater) {
        return Ok(());
    }
    match (held, candidate.deleted_at()) {
        (Some(_), Some(_)) => {
            remove_instance(state.attributes_mut(), name, dataset_id);
        }
        (None, Some(_)) => {}
        (Some(_) | None, None) => {
            let mut instance = new_instance(name, candidate, None)?;
            if origin == EvolutionOrigin::Captured {
                instance.set_created_at(candidate.created_at());
                instance.set_modified_at(candidate.modified_at());
            }
            let instance = instance;
            match state.attributes_mut().get_mut(name) {
                Some(instances) => {
                    instances.insert(dataset_id.cloned(), instance);
                }
                None => {
                    state
                        .attributes_mut()
                        .insert(name.clone(), AttributeInstances::one(dataset_id.cloned(), instance));
                }
            }
        }
    }
    Ok(())
}

/// Whether a candidate is already past its `expiresAt` (clause 4.22).
fn expired(candidate: &InstanceDocument, at: DateTime<Utc>) -> bool {
    candidate.expires_at().and_then(Slot::as_set).is_some_and(|expires_at| expires_at.get() <= at)
}

/// A new entity with the fragment's identifier, types and scope.
fn new_entity(evolution: &EntityDocument) -> Result<EntityState, CurrentStateFoldError> {
    // clone: the new entity owns its copy of the borrowed fragment's identity.
    let id = evolution.id().cloned().ok_or(CurrentStateFoldError::MissingId)?;
    // clone: the new entity owns its copy of the borrowed fragment's types.
    let types = EntityTypes::try_from_names(evolution.types().iter().cloned()).map_err(|_| CurrentStateFoldError::MissingType)?;
    // clone: the new entity owns its copy of the borrowed fragment's scope.
    let scope = evolution.scope().and_then(Slot::as_set).cloned();
    Ok(EntityState::from_parts(id, types, scope, None, Attributes::new()))
}

#[cfg(test)]
mod tests {
    use crate::{
        document::{
            EntityDocument,
            attribute_member::AttributeMember,
            instance_document::InstanceDocument,
            slot::Slot,
            value_carrier::ValueCarrier,
            written_value::{ValueSlot, WrittenValue},
        },
        entity_state::EntityState,
        history::current_state_fold::{EvolutionOrigin, fold_into_current_state},
        instance::Instance,
        operation::speed_entity::{dataset, date_time, entity, instances, integer_of, name, number, observed_document, property, property_document},
    };
    use andromeda_ngsi_ld_lexicon::{
        attribute_type::AttributeType,
        time::{date_time::NgsiLdDateTime, system_instant::SystemInstant},
    };
    use chrono::{DateTime, Utc};
    use pretty_assertions::assert_eq;

    const V: &str = "https://example.org/v";
    /// The type of the entity [`entity`] builds.
    const VEHICLE: &str = "https://example.com/Vehicle";

    fn at(raw: &str) -> DateTime<Utc> {
        raw.parse::<NgsiLdDateTime>().expect("a valid instant").get()
    }

    /// A Temporal Evolution instance carrying `value` and its own
    /// `instanceId`.
    fn instance(value: i64, observed_at: Option<&str>) -> InstanceDocument {
        let mut document = match observed_at {
            Some(observed_at) => observed_document(value, None, observed_at),
            None => property_document(number(value), None),
        };
        document.set_instance_id(Some("urn:ngsi-ld:instance:x".parse().expect("a valid identifier")));
        document
    }

    fn evolution(instances: Vec<InstanceDocument>) -> EntityDocument {
        evolution_of("https://example.org/TQ", instances)
    }

    /// A fragment of type `entity_type` carrying `instances` of `V`.
    fn evolution_of(entity_type: &str, instances: Vec<InstanceDocument>) -> EntityDocument {
        EntityDocument::new(
            Some("urn:ngsi-ld:TQ:1".parse().expect("a valid identifier")),
            vec![entity_type.parse().expect("a valid type")],
            None,
            None,
            [(name(V), AttributeMember::Instances(instances))].into_iter().collect(),
        )
    }

    fn values(state: &EntityState) -> Vec<i64> {
        state
            .attributes()
            .get(V)
            .expect("the attribute is present")
            .iter()
            .filter_map(|(_, instance)| integer_of(instance))
            .collect()
    }

    /// Current state holding `V` = 5, observed and modified on 2021-01-01.
    fn held_five() -> EntityState {
        let mut held = property(number(5));
        held.set_observed_at(Some(date_time("2021-01-01T00:00:00Z")));
        held.set_modified_at(Some("2021-01-01T00:00:00Z".parse::<SystemInstant>().expect("a valid instant")));
        entity(vec![(V, instances(vec![(None, held)]))])
    }

    /// A Property instance recording a deletion at `deleted_at`, observed
    /// then (clause 4.5.7).
    fn deletion(deleted_at: &str) -> InstanceDocument {
        InstanceDocument::builder()
            .family(Some(AttributeType::Property))
            .value(ValueSlot::Remove(ValueCarrier::Value))
            .observed_at(Some(Slot::Set(date_time(deleted_at))))
            .deleted_at(Some(date_time(deleted_at)))
            .build()
    }

    /// Clause 4.5.5: a new entity holds one default instance, the one with the
    /// most recent `observedAt`, whatever order the series was written in.
    #[test]
    fn a_new_entity_holds_the_most_recently_observed_instance_alone() {
        let series = evolution(vec![
            instance(10, Some("2020-01-01T00:00:00Z")),
            instance(200, Some("2020-01-03T00:00:00Z")),
            instance(50, Some("2020-01-02T00:00:00Z")),
        ]);
        let fold = fold_into_current_state(None, &series, EvolutionOrigin::Written, at("2026-01-01T00:00:00Z"))
            .expect("a foldable fragment")
            .expect("a new entity is always created");
        assert_eq!(values(&fold), vec![200]);
        assert_eq!(fold.types().as_slice(), &["https://example.org/TQ".parse().expect("a valid type")]);
    }

    /// Instances without `observedAt` tie, and the later one stands.
    #[test]
    fn instances_without_observed_at_resolve_to_the_later_one() {
        let series = evolution(vec![instance(1, None), instance(2, None)]);
        let fold = fold_into_current_state(None, &series, EvolutionOrigin::Written, at("2026-01-01T00:00:00Z"))
            .expect("foldable")
            .expect("created");
        assert_eq!(values(&fold), vec![2]);
    }

    /// A newer observation replaces the current instance; a backfill of an
    /// older one changes nothing.
    #[test]
    fn a_newer_observation_stands_and_a_backfill_changes_nothing() {
        let mut held = property(number(5));
        held.set_observed_at(Some(date_time("2021-01-01T00:00:00Z")));
        held.set_modified_at(Some("2021-01-01T00:00:00Z".parse::<SystemInstant>().expect("a valid instant")));
        let current = entity(vec![(V, instances(vec![(None, held)]))]);

        let newer = fold_into_current_state(
            Some(&current),
            &evolution(vec![instance(7, Some("2022-01-01T00:00:00Z"))]),
            EvolutionOrigin::Written,
            at("2026-01-01T00:00:00Z"),
        )
        .expect("foldable")
        .expect("the newer observation stands");
        assert_eq!(values(&newer), vec![7]);

        let backfill = fold_into_current_state(
            Some(&current),
            &evolution_of(VEHICLE, vec![instance(1, Some("2019-01-01T00:00:00Z"))]),
            EvolutionOrigin::Written,
            at("2026-01-01T00:00:00Z"),
        )
        .expect("foldable");
        assert!(backfill.is_none(), "an older observation leaves current state as it was");
    }

    /// Clause 4.5.5.3: the held instance carries the only `observedAt`, so it
    /// is the most current although the unobserved instance is written later.
    #[test]
    fn an_unobserved_instance_leaves_an_observed_one_standing() {
        let mut held = property(number(5));
        held.set_observed_at(Some(date_time("2021-01-01T00:00:00Z")));
        held.set_modified_at(Some("2021-01-01T00:00:00Z".parse::<SystemInstant>().expect("a valid instant")));
        let current = entity(vec![(V, instances(vec![(None, held)]))]);
        let fold = fold_into_current_state(
            Some(&current),
            &evolution_of(VEHICLE, vec![instance(7, None)]),
            EvolutionOrigin::Written,
            at("2026-01-01T00:00:00Z"),
        )
        .expect("foldable");
        assert!(fold.is_none(), "the observed instance stands");
    }

    /// Clause 4.5.5.3 orders instances, never types: a backfill naming a type
    /// the entity lacks keeps every attribute and adds the type, after the
    /// ones the entity held, as clauses 5.6.11.4 and 5.6.12.4 add it to the
    /// Temporal Evolution.
    #[test]
    fn a_backfill_naming_a_new_type_adds_the_type_and_keeps_the_attributes() {
        let mut held = property(number(5));
        held.set_observed_at(Some(date_time("2021-01-01T00:00:00Z")));
        held.set_modified_at(Some("2021-01-01T00:00:00Z".parse::<SystemInstant>().expect("a valid instant")));
        let current = entity(vec![(V, instances(vec![(None, held)]))]);

        let fold = fold_into_current_state(
            Some(&current),
            &evolution(vec![instance(1, Some("2019-01-01T00:00:00Z"))]),
            EvolutionOrigin::Written,
            at("2026-01-01T00:00:00Z"),
        )
        .expect("foldable")
        .expect("the new type changes current state");

        assert_eq!(values(&fold), vec![5]);
        assert_eq!(
            fold.types().as_slice(),
            &[VEHICLE.parse().expect("a valid type"), "https://example.org/TQ".parse().expect("a valid type")]
        );
    }

    /// Clause 4.5.5.3 orders two instances of one `observedAt` by their
    /// `modifiedAt`. A captured one was modified when its holder says, so it
    /// stands only over one modified before, and keeps that time.
    #[test]
    fn a_captured_instance_is_ordered_by_the_time_it_was_answered_with() {
        let observed_at = "2020-01-01T00:00:00Z";
        let recorded = |raw: &str| Some(raw.parse::<SystemInstant>().expect("a valid instant"));
        let mut held = property(number(5));
        held.set_observed_at(Some(date_time(observed_at)));
        held.set_modified_at(recorded("2021-06-01T00:00:00Z"));
        let current = entity(vec![(V, instances(vec![(None, held)]))]);
        let answered = |modified_at: &str| {
            InstanceDocument::builder()
                .family(Some(AttributeType::Property))
                .value(ValueSlot::Set(WrittenValue::Value(vec![number(1)])))
                .observed_at(Some(Slot::Set(date_time(observed_at))))
                .modified_at(recorded(modified_at))
                .build()
        };
        for (modified_at, stands) in [("2021-01-01T00:00:00Z", false), ("2021-12-01T00:00:00Z", true)] {
            let captured = evolution_of(VEHICLE, vec![answered(modified_at)]);
            let fold = fold_into_current_state(Some(&current), &captured, EvolutionOrigin::Captured, at("2026-01-01T00:00:00Z")).expect("foldable");
            assert_eq!(fold.is_some(), stands, "modified {modified_at}");
            let modified = fold.as_ref().and_then(|fold| fold.attributes().get(V)?.get(None)?.modified_at());
            assert_eq!(modified, recorded(modified_at).filter(|_| stands), "modified {modified_at}");
        }
    }

    /// Each `datasetId` is its own instance of the attribute.
    #[test]
    fn each_dataset_keeps_its_own_standing_instance() {
        let named = observed_document(9, Some("urn:ngsi-ld:Dataset:x"), "2020-01-01T00:00:00Z");
        let series = evolution(vec![instance(1, Some("2020-01-02T00:00:00Z")), named]);
        let fold = fold_into_current_state(None, &series, EvolutionOrigin::Written, at("2026-01-01T00:00:00Z"))
            .expect("foldable")
            .expect("created");
        let mut held = values(&fold);
        held.sort_unstable();
        assert_eq!(held, vec![1, 9]);
        assert!(
            fold.attributes()
                .get(V)
                .is_some_and(|instances| instances.contains(Some(&dataset("urn:ngsi-ld:Dataset:x"))))
        );
    }

    /// Clause 4.22: an instance already past its `expiresAt` never stands.
    #[test]
    fn an_expired_instance_never_stands() {
        let expired = InstanceDocument::builder()
            .family(Some(AttributeType::Property))
            .value(ValueSlot::Set(WrittenValue::Value(vec![number(99)])))
            .observed_at(Some(Slot::Set(date_time("2025-01-01T00:00:00Z"))))
            .expires_at(Some(Slot::Set(date_time("2025-06-01T00:00:00Z"))))
            .build();
        let series = evolution(vec![instance(1, Some("2020-01-01T00:00:00Z")), expired]);
        let fold = fold_into_current_state(None, &series, EvolutionOrigin::Written, at("2026-01-01T00:00:00Z"))
            .expect("foldable")
            .expect("created");
        assert_eq!(values(&fold), vec![1]);
    }

    /// A standing deletion instance ends the current one.
    #[test]
    fn a_standing_deletion_removes_the_current_instance() {
        let mut held: Instance = property(number(5));
        held.set_observed_at(Some(date_time("2021-01-01T00:00:00Z")));
        let current = entity(vec![(V, instances(vec![(None, held)]))]);

        let fold = fold_into_current_state(
            Some(&current),
            &evolution(vec![deletion("2022-01-01T00:00:00Z")]),
            EvolutionOrigin::Written,
            at("2026-01-01T00:00:00Z"),
        )
        .expect("foldable")
        .expect("the deletion stands");

        assert!(!fold.attributes().contains(V));
    }

    /// Clause 4.8: the end of an instance current state does not hold
    /// modifies nothing there, so the entity keeps its `modifiedAt`.
    #[test]
    fn the_end_of_an_instance_current_state_does_not_hold_leaves_it_unchanged() {
        let current = held_five();
        let absent = EntityDocument::new(
            Some("urn:ngsi-ld:TQ:1".parse().expect("a valid identifier")),
            vec![VEHICLE.parse().expect("a valid type")],
            None,
            None,
            [(
                name("https://example.org/absent"),
                AttributeMember::Instances(vec![deletion("2022-01-01T00:00:00Z")]),
            )]
            .into_iter()
            .collect(),
        );

        let fold = fold_into_current_state(Some(&current), &absent, EvolutionOrigin::Written, at("2026-01-01T00:00:00Z")).expect("foldable");

        assert!(fold.is_none(), "{fold:?}");
    }

    /// Clause 5.8.6 changes an attribute only for "a value different than the
    /// existing one": restating the held instance stands over it with itself.
    #[test]
    fn restating_the_held_instance_leaves_current_state_unchanged() {
        let current = held_five();

        let fold = fold_into_current_state(
            Some(&current),
            &evolution_of(VEHICLE, vec![instance(5, Some("2021-01-01T00:00:00Z"))]),
            EvolutionOrigin::Written,
            at("2026-01-01T00:00:00Z"),
        )
        .expect("foldable");

        assert!(fold.is_none(), "{fold:?}");
    }

    /// Both instances tie on `observedAt` and take the write instant, so the
    /// later one stands over the earlier and current state ends as it began.
    #[test]
    fn a_fragment_whose_later_instance_undoes_its_earlier_one_leaves_current_state_unchanged() {
        let current = held_five();

        let fold = fold_into_current_state(
            Some(&current),
            &evolution_of(
                VEHICLE,
                vec![instance(7, Some("2021-01-01T00:00:00Z")), instance(5, Some("2021-01-01T00:00:00Z"))],
            ),
            EvolutionOrigin::Written,
            at("2026-01-01T00:00:00Z"),
        )
        .expect("foldable");

        assert!(fold.is_none(), "{fold:?}");
    }

    /// A restatement naming a type the entity lacks still changes its types.
    #[test]
    fn restating_the_held_instance_under_a_new_type_adds_the_type() {
        let current = held_five();

        let fold = fold_into_current_state(
            Some(&current),
            &evolution(vec![instance(5, Some("2021-01-01T00:00:00Z"))]),
            EvolutionOrigin::Written,
            at("2026-01-01T00:00:00Z"),
        )
        .expect("foldable")
        .expect("the new type changes current state");

        assert_eq!(values(&fold), vec![5]);
        assert!(fold.types().contains(&"https://example.org/TQ".parse().expect("a valid type")));
    }

    /// A restatement with a different value is a modification.
    #[test]
    fn an_instance_at_the_held_observed_at_with_another_value_stands() {
        let current = held_five();

        let fold = fold_into_current_state(
            Some(&current),
            &evolution_of(VEHICLE, vec![instance(6, Some("2021-01-01T00:00:00Z"))]),
            EvolutionOrigin::Written,
            at("2026-01-01T00:00:00Z"),
        )
        .expect("foldable")
        .expect("the new value changes current state");

        assert_eq!(values(&fold), vec![6]);
    }
}
