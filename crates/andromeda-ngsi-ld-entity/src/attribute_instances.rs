//! The instances of one attribute (clause 4.5.5).
//!
//! An attribute holds at most one default instance (no `datasetId`) and at most
//! one instance per `datasetId`: clause 4.5.5.1 says "There can only be one
//! default Attribute instance for an Attribute with a given Attribute name in
//! any request or response", and named instances are told apart by their
//! `datasetId`. The instances are keyed by that identity, so a repeated one is
//! unrepresentable, and kept in stored order, wherever the default sits.
//!
//! Nearly every attribute holds one instance, so one instance is held in a box
//! of its own, with no map: building, reading and comparing it hashes nothing,
//! and building it allocates the box alone, where a map allocates its entries
//! and its table. A second instance moves both into a map keyed by
//! `datasetId`, hashed with foldhash, a fast hasher randomly seeded per
//! process, and an attribute left with one instance holds it without the map
//! again.

use crate::instance::Instance;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use either::Either;
use foldhash::fast::RandomState;
use indexmap::{Equivalent, IndexMap, map::Entry};
use std::{iter, mem};
use thiserror::Error;

/// Two instances of one attribute claim the same identity.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum RepeatedInstance {
    /// Two instances carry no `datasetId`.
    #[error("more than one default instance")]
    Default,
    /// Two instances carry this `datasetId`.
    #[error("more than one instance with datasetId '{0}'")]
    Dataset(Identifier),
}

impl RepeatedInstance {
    /// The repetition of the identity `dataset_id`.
    fn of(dataset_id: Option<Identifier>) -> RepeatedInstance {
        dataset_id.map_or(RepeatedInstance::Default, RepeatedInstance::Dataset)
    }
}

/// What removing an instance left of the attribute.
#[derive(Clone, Debug, PartialEq)]
pub enum InstanceRemoval {
    /// No instance had the identity; nothing changed.
    Absent,
    /// The instance was removed and others remain.
    Removed(Instance),
    /// The instance was the attribute's last one: the attribute is gone as a
    /// whole, which only the owner of the attribute map can carry out.
    Emptied(Instance),
}

/// A borrowed instance identity, hashing exactly as the owned key does.
///
/// `Option<&Identifier>` and `Option<Identifier>` derive `Hash` the same way
/// (discriminant, then the identifier), so a lookup needs no owned key.
#[derive(Clone, Copy, Debug, Hash)]
struct DatasetKey<'a>(Option<&'a Identifier>);

impl Equivalent<Option<Identifier>> for DatasetKey<'_> {
    fn equivalent(&self, key: &Option<Identifier>) -> bool {
        self.0 == key.as_ref()
    }
}

/// How the instances of an attribute are held.
///
/// Every operation leaves exactly one instance in [`Held::One`] and never in
/// [`Held::Many`], so the derived equality compares like with like.
#[derive(Clone, Debug, PartialEq)]
enum Held {
    /// The one instance, with its `datasetId`, boxed so an attribute of one
    /// instance is no larger than one of many.
    One(Option<Identifier>, Box<Instance>),
    /// Two or more instances keyed by `datasetId`, in stored order. Empty only
    /// once the last instance was removed, when the owner of the attribute
    /// map is to remove the attribute.
    Many(IndexMap<Option<Identifier>, Instance, RandomState>),
}

impl Held {
    /// The instances `map` holds, one of them without the map.
    fn of_map(mut map: IndexMap<Option<Identifier>, Instance, RandomState>) -> Held {
        if map.len() == 1
            && let Some((dataset_id, instance)) = map.pop()
        {
            return Held::One(dataset_id, Box::new(instance));
        }
        Held::Many(map)
    }
}

/// The instances of one attribute, keyed by `datasetId`, in stored order;
/// never empty.
#[derive(Clone, Debug, PartialEq)]
pub struct AttributeInstances(Held);

impl AttributeInstances {
    /// An attribute of one instance.
    #[must_use]
    pub fn one(dataset_id: Option<Identifier>, instance: Instance) -> AttributeInstances {
        AttributeInstances(Held::One(dataset_id, Box::new(instance)))
    }

    /// An attribute of the given instances, in order.
    ///
    /// Returns `Ok(None)` when `instances` is empty: an attribute without an
    /// instance does not exist.
    ///
    /// # Errors
    ///
    /// Returns [`RepeatedInstance`] when two instances share an identity
    /// (clause 4.5.5).
    pub fn try_from_instances(instances: impl IntoIterator<Item = (Option<Identifier>, Instance)>) -> Result<Option<AttributeInstances>, RepeatedInstance> {
        let mut instances = instances.into_iter();
        let Some((dataset_id, instance)) = instances.next() else {
            return Ok(None);
        };
        let mut held = AttributeInstances::one(dataset_id, instance);
        for (dataset_id, instance) in instances {
            held.insert_new(dataset_id, instance)?;
        }
        Ok(Some(held))
    }

    /// The instance with `dataset_id` (`None` selects the default instance).
    #[must_use]
    pub fn get(&self, dataset_id: Option<&Identifier>) -> Option<&Instance> {
        match &self.0 {
            Held::One(held_id, instance) => (held_id.as_ref() == dataset_id).then_some(instance.as_ref()),
            Held::Many(instances) => instances.get(&DatasetKey(dataset_id)),
        }
    }

    /// The instance with `dataset_id`, for a mutation.
    pub fn get_mut(&mut self, dataset_id: Option<&Identifier>) -> Option<&mut Instance> {
        match &mut self.0 {
            Held::One(held_id, instance) => (held_id.as_ref() == dataset_id).then_some(instance.as_mut()),
            Held::Many(instances) => instances.get_mut(&DatasetKey(dataset_id)),
        }
    }

    /// Whether an instance has `dataset_id`.
    #[must_use]
    pub fn contains(&self, dataset_id: Option<&Identifier>) -> bool {
        self.get(dataset_id).is_some()
    }

    /// Put `instance` under `dataset_id`: in place of the instance holding
    /// that identity, else after the last instance. Returns the replaced one.
    pub fn insert(&mut self, dataset_id: Option<Identifier>, instance: Instance) -> Option<Instance> {
        let (held, replaced) = match mem::replace(&mut self.0, Held::Many(IndexMap::default())) {
            Held::One(held_id, mut held) if held_id == dataset_id => {
                let replaced = mem::replace(held.as_mut(), instance);
                (Held::One(held_id, held), Some(replaced))
            }
            Held::One(held_id, held) => (Held::Many(IndexMap::from_iter([(held_id, *held), (dataset_id, instance)])), None),
            Held::Many(mut instances) => {
                let replaced = instances.insert(dataset_id, instance);
                (Held::Many(instances), replaced)
            }
        };
        self.0 = held;
        replaced
    }

    /// Put `instance` under `dataset_id` after the last instance.
    ///
    /// # Errors
    ///
    /// Returns [`RepeatedInstance`], and changes nothing, when an instance
    /// already holds `dataset_id` (clause 4.5.5).
    pub fn insert_new(&mut self, dataset_id: Option<Identifier>, instance: Instance) -> Result<(), RepeatedInstance> {
        match &mut self.0 {
            Held::One(held_id, _) if *held_id == dataset_id => Err(RepeatedInstance::of(dataset_id)),
            Held::One(..) => {
                self.insert(dataset_id, instance);
                Ok(())
            }
            Held::Many(instances) => match instances.entry(dataset_id) {
                Entry::Occupied(occupied) => Err(RepeatedInstance::of(occupied.key().clone())),
                Entry::Vacant(vacant) => {
                    vacant.insert(instance);
                    Ok(())
                }
            },
        }
    }

    /// Remove the instance with `dataset_id`, keeping the others in order.
    pub fn remove(&mut self, dataset_id: Option<&Identifier>) -> InstanceRemoval {
        match mem::replace(&mut self.0, Held::Many(IndexMap::default())) {
            Held::One(held_id, held) if held_id.as_ref() == dataset_id => InstanceRemoval::Emptied(*held),
            one @ Held::One(..) => {
                self.0 = one;
                InstanceRemoval::Absent
            }
            Held::Many(mut instances) => {
                let removed = instances.shift_remove(&DatasetKey(dataset_id));
                self.0 = Held::of_map(instances);
                removed.map_or(InstanceRemoval::Absent, InstanceRemoval::Removed)
            }
        }
    }

    /// Every instance with its `datasetId`, in stored order.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (Option<&Identifier>, &Instance)> {
        match &self.0 {
            Held::One(dataset_id, instance) => Either::Left(iter::once((dataset_id.as_ref(), instance.as_ref()))),
            Held::Many(instances) => Either::Right(instances.iter().map(|(dataset_id, instance)| (dataset_id.as_ref(), instance))),
        }
    }

    /// Every instance with its `datasetId`, in stored order, for a mutation.
    pub fn iter_mut(&mut self) -> impl ExactSizeIterator<Item = (Option<&Identifier>, &mut Instance)> {
        match &mut self.0 {
            Held::One(dataset_id, instance) => Either::Left(iter::once((dataset_id.as_ref(), instance.as_mut()))),
            Held::Many(instances) => Either::Right(instances.iter_mut().map(|(dataset_id, instance)| (dataset_id.as_ref(), instance))),
        }
    }

    /// Keep only the instances `keep` accepts, in order. Returns `false` when
    /// none is left, in which case the attribute no longer exists and must be
    /// removed by its owner.
    pub fn retain(&mut self, mut keep: impl FnMut(Option<&Identifier>, &Instance) -> bool) -> bool {
        match mem::replace(&mut self.0, Held::Many(IndexMap::default())) {
            Held::One(dataset_id, instance) => {
                let kept = keep(dataset_id.as_ref(), &instance);
                if kept {
                    self.0 = Held::One(dataset_id, instance);
                }
                kept
            }
            Held::Many(mut instances) => {
                instances.retain(|dataset_id, instance| keep(dataset_id.as_ref(), instance));
                let kept = !instances.is_empty();
                self.0 = Held::of_map(instances);
                kept
            }
        }
    }

    /// The number of instances, at least one.
    #[must_use]
    pub fn len(&self) -> usize {
        match &self.0 {
            Held::One(..) => 1,
            Held::Many(instances) => instances.len(),
        }
    }

    /// Always `false`: an attribute holds at least one instance.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        match &self.0 {
            Held::One(..) => false,
            Held::Many(instances) => instances.is_empty(),
        }
    }

    /// The instance a representation that shows one instance shows (clause
    /// 4.5.16.1): the default instance, else the first one.
    #[must_use]
    pub fn default_instance(&self) -> Option<(Option<&Identifier>, &Instance)> {
        self.get(None).map(|instance| (None, instance)).or_else(|| self.iter().next())
    }

    /// Whether both hold the same identities with instances of the same
    /// content ([`Instance::same_content`]), system times aside. Like equality,
    /// it ignores the order of instances.
    #[must_use]
    pub fn same_content(&self, other: &AttributeInstances) -> bool {
        self.len() == other.len()
            && self
                .iter()
                .all(|(dataset_id, instance)| other.get(dataset_id).is_some_and(|another| instance.same_content(another)))
    }

    /// Give the instances up, in stored order.
    pub fn into_instances(self) -> impl Iterator<Item = (Option<Identifier>, Instance)> {
        match self.0 {
            Held::One(dataset_id, instance) => Either::Left(iter::once((dataset_id, *instance))),
            Held::Many(instances) => Either::Right(instances.into_iter()),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        attribute_instances::{AttributeInstances, InstanceRemoval, RepeatedInstance},
        instance::Instance,
        operation::speed_entity::{dataset, number, property},
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use pretty_assertions::assert_eq;

    /// The `datasetId`s of `instances`, in stored order.
    fn order(instances: &AttributeInstances) -> Vec<Option<String>> {
        instances
            .iter()
            .map(|(dataset_id, _)| dataset_id.map(|dataset_id| dataset_id.as_str().to_owned()))
            .collect()
    }

    fn reading(value: i64) -> Instance {
        property(number(value))
    }

    fn named(raw: &str) -> Option<Identifier> {
        raw.parse().ok()
    }

    #[test]
    fn one_instance_is_found_only_under_its_own_identity() {
        let mut instances = AttributeInstances::one(named("urn:ngsi-ld:Dataset:a"), reading(1));
        assert_eq!(instances.get(named("urn:ngsi-ld:Dataset:a").as_ref()), Some(&reading(1)));
        assert!(!instances.contains(None));
        assert!(instances.get_mut(named("urn:ngsi-ld:Dataset:b").as_ref()).is_none());
        assert_eq!(instances.len(), 1);
        assert_eq!(instances.default_instance(), Some((named("urn:ngsi-ld:Dataset:a").as_ref(), &reading(1))));
    }

    #[test]
    fn a_second_identity_keeps_the_first_in_its_place() {
        let mut instances = AttributeInstances::one(named("urn:ngsi-ld:Dataset:z"), reading(1));
        assert_eq!(instances.insert(None, reading(2)), None);
        assert_eq!(instances.insert(named("urn:ngsi-ld:Dataset:a"), reading(3)), None);
        assert_eq!(
            order(&instances),
            vec![Some("urn:ngsi-ld:Dataset:z".to_owned()), None, Some("urn:ngsi-ld:Dataset:a".to_owned())]
        );
        assert_eq!(instances.default_instance(), Some((None, &reading(2))));
    }

    #[test]
    fn inserting_a_held_identity_replaces_it_in_place() {
        let mut one = AttributeInstances::one(None, reading(1));
        assert_eq!(one.insert(None, reading(2)), Some(reading(1)));
        assert_eq!(one, AttributeInstances::one(None, reading(2)));
        let mut many = AttributeInstances::one(None, reading(1));
        many.insert(named("urn:ngsi-ld:Dataset:a"), reading(2));
        assert_eq!(many.insert(None, reading(3)), Some(reading(1)));
        assert_eq!(order(&many), vec![None, Some("urn:ngsi-ld:Dataset:a".to_owned())]);
    }

    /// Clause 4.5.5: a repeated identity is refused and nothing changes.
    #[test]
    fn a_new_instance_under_a_held_identity_is_refused() {
        let mut instances = AttributeInstances::one(None, reading(1));
        assert_eq!(instances.insert_new(None, reading(2)), Err(RepeatedInstance::Default));
        assert_eq!(instances, AttributeInstances::one(None, reading(1)));
        assert_eq!(instances.insert_new(named("urn:ngsi-ld:Dataset:a"), reading(2)), Ok(()));
        assert_eq!(
            instances.insert_new(named("urn:ngsi-ld:Dataset:a"), reading(3)),
            Err(RepeatedInstance::Dataset(dataset("urn:ngsi-ld:Dataset:a")))
        );
        assert_eq!(instances.len(), 2);
    }

    #[test]
    fn instances_in_order_build_the_attribute_or_refuse_a_repetition() {
        let built = AttributeInstances::try_from_instances([(named("urn:ngsi-ld:Dataset:b"), reading(1)), (None, reading(2))]);
        assert_eq!(
            built.map(|instances| instances.as_ref().map(order)),
            Ok(Some(vec![Some("urn:ngsi-ld:Dataset:b".to_owned()), None]))
        );
        assert_eq!(AttributeInstances::try_from_instances([]), Ok(None));
        assert_eq!(
            AttributeInstances::try_from_instances([(None, reading(1)), (named("urn:ngsi-ld:Dataset:b"), reading(2)), (None, reading(3))]),
            Err(RepeatedInstance::Default)
        );
    }

    /// An attribute left with one instance equals one built with it alone.
    #[test]
    fn removing_down_to_one_instance_equals_that_instance_alone() {
        let mut instances = AttributeInstances::one(None, reading(1));
        instances.insert(named("urn:ngsi-ld:Dataset:a"), reading(2));
        assert_eq!(instances.remove(None), InstanceRemoval::Removed(reading(1)));
        assert_eq!(instances, AttributeInstances::one(named("urn:ngsi-ld:Dataset:a"), reading(2)));
        assert_eq!(instances.remove(None), InstanceRemoval::Absent);
        assert_eq!(instances.remove(named("urn:ngsi-ld:Dataset:a").as_ref()), InstanceRemoval::Emptied(reading(2)));
        assert!(instances.is_empty());
    }

    #[test]
    fn retaining_keeps_the_order_and_reports_an_emptied_attribute() {
        let mut instances = AttributeInstances::one(None, reading(1));
        instances.insert(named("urn:ngsi-ld:Dataset:a"), reading(2));
        instances.insert(named("urn:ngsi-ld:Dataset:b"), reading(3));
        assert!(instances.retain(|dataset_id, _| dataset_id.is_some()));
        assert_eq!(
            order(&instances),
            vec![Some("urn:ngsi-ld:Dataset:a".to_owned()), Some("urn:ngsi-ld:Dataset:b".to_owned())]
        );
        assert!(instances.retain(|dataset_id, _| dataset_id == named("urn:ngsi-ld:Dataset:b").as_ref()));
        assert_eq!(instances, AttributeInstances::one(named("urn:ngsi-ld:Dataset:b"), reading(3)));
        assert!(!instances.retain(|_, _| false));
        assert!(instances.is_empty());
    }

    /// Equality, like the identities it compares, ignores stored order.
    #[test]
    fn equal_identities_and_instances_are_equal_in_any_order() {
        let mut forward = AttributeInstances::one(None, reading(1));
        forward.insert(named("urn:ngsi-ld:Dataset:a"), reading(2));
        let mut backward = AttributeInstances::one(named("urn:ngsi-ld:Dataset:a"), reading(2));
        backward.insert(None, reading(1));
        assert_eq!(forward, backward);
        assert!(forward.same_content(&backward));
        assert_ne!(forward, AttributeInstances::one(None, reading(1)));
    }

    #[test]
    fn the_instances_are_given_up_and_mutated_in_stored_order() {
        let mut instances = AttributeInstances::one(named("urn:ngsi-ld:Dataset:b"), reading(1));
        instances.insert(None, reading(2));
        for (_, instance) in instances.iter_mut() {
            *instance = reading(9);
        }
        assert_eq!(
            instances.into_instances().collect::<Vec<_>>(),
            vec![(named("urn:ngsi-ld:Dataset:b"), reading(9)), (None, reading(9))]
        );
        let one = AttributeInstances::one(None, reading(1));
        assert_eq!(one.into_instances().collect::<Vec<_>>(), vec![(None, reading(1))]);
    }
}
