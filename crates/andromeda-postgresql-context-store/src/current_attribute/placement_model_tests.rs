//! Every sequence of edits keeps an Entity's ordinals strictly increasing
//! along its written order, each edit applied to the stored ordinals as the
//! update statement applies it.

use crate::current_attribute::{
    placement::{Placement, RowOrdinal},
    round_trip_tests::{committed, document, ex, property},
    row_edit::{EditReach, InstanceGrain, Ordinals, RowEdit},
};
use andromeda_ngsi_ld_entity::{attribute_instances::AttributeInstances, entity_state::EntityState, instance::Instance};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use proptest::prelude::*;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

/// The attribute names an edit draws from.
const NAMES: [&str; 5] = ["a", "b", "c", "d", "e"];

/// The `datasetId`s an edit draws from, beside the default instance.
const DATASETS: [&str; 5] = [
    "urn:ngsi-ld:Dataset:ds0",
    "urn:ngsi-ld:Dataset:ds1",
    "urn:ngsi-ld:Dataset:ds2",
    "urn:ngsi-ld:Dataset:ds3",
    "urn:ngsi-ld:Dataset:ds4",
];

/// The number of distinct instance values an edit draws from.
const VALUES: usize = 4;

/// The identity of one stored row, as the model keys it.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct StoredGrain {
    /// The attribute name.
    name: String,
    /// The `datasetId`, `None` on the default instance.
    dataset: Option<String>,
}

impl StoredGrain {
    fn of(grain: InstanceGrain<'_>) -> StoredGrain {
        StoredGrain {
            name: grain.name.as_str().to_owned(),
            dataset: grain.dataset_id.map(|dataset| dataset.as_str().to_owned()),
        }
    }
}

/// One change a write makes to the state it replaces, its indices read
/// modulo what the state holds.
#[derive(Clone, Debug)]
enum Mutation {
    /// A new attribute, after every other, with one instance.
    AppendAttribute { attribute: usize, dataset: usize, value: usize },
    /// An attribute removed with every instance.
    RemoveAttribute { attribute: usize },
    /// A new instance of an attribute, after its other instances.
    AddInstance { attribute: usize, dataset: usize, value: usize },
    /// One instance removed, its attribute with it when it was the last.
    RemoveInstance { attribute: usize, instance: usize },
    /// One instance's value replaced in place.
    Rewrite { attribute: usize, instance: usize, value: usize },
    /// An attribute removed and put back after every other, which no partial
    /// operation does.
    Reorder { attribute: usize },
}

/// One write: the changes it makes and how it states the ordinals it keeps.
#[derive(Clone, Debug)]
struct Write {
    /// The changes, in order.
    mutations: Vec<Mutation>,
    /// The ordinals the write states.
    ordinals: Ordinals,
}

/// What the edits draw from: the attribute names, the `datasetId`s and the
/// instance values.
struct Pool {
    names: Vec<AttributeName>,
    datasets: Vec<Identifier>,
    instances: Vec<Instance>,
}

impl Pool {
    fn new() -> Pool {
        let instances = (0..VALUES)
            .map(|value| {
                let state = committed(&document(&json!({ex("v"): [property(&json!([{"@value": value}]))]})));
                state
                    .attributes()
                    .get(&ex("v"))
                    .and_then(|instances| instances.get(None))
                    .expect("the committed instance")
                    .clone()
            })
            .collect();
        Pool {
            names: NAMES.iter().map(|term| ex(term).parse().expect("a valid attribute name")).collect(),
            datasets: DATASETS.iter().map(|raw| raw.parse().expect("a valid dataset identifier")).collect(),
            instances,
        }
    }

    /// The `datasetId` of index `dataset`: the default instance at 0.
    fn dataset(&self, dataset: usize) -> Option<Identifier> {
        dataset.checked_sub(1).map(|index| self.datasets[index % self.datasets.len()].clone())
    }

    fn instance(&self, value: usize) -> Instance {
        self.instances[value % self.instances.len()].clone()
    }
}

/// The name of the attribute of `state` at `index`, modulo how many it holds.
fn held_attribute(state: &EntityState, index: usize) -> Option<AttributeName> {
    let count = state.attributes().len();
    if count == 0 {
        return None;
    }
    state.attributes().names().nth(index % count).cloned()
}

/// The `datasetId` of the instance of `name` at `index`, modulo how many
/// `name` holds, and how many it holds.
fn held_instance(state: &EntityState, name: &AttributeName, index: usize) -> Option<(Option<Identifier>, usize)> {
    let instances = state.attributes().get(name)?;
    let (dataset, _) = instances.iter().nth(index % instances.len())?;
    Some((dataset.cloned(), instances.len()))
}

/// `state` with `mutation` made to it.
fn mutate(state: &mut EntityState, mutation: &Mutation, pool: &Pool) {
    match *mutation {
        Mutation::AppendAttribute { attribute, dataset, value } => {
            let name = &pool.names[attribute % pool.names.len()];
            if !state.attributes().contains(name) {
                state
                    .attributes_mut()
                    .insert(name.clone(), AttributeInstances::one(pool.dataset(dataset), pool.instance(value)));
            }
        }
        Mutation::RemoveAttribute { attribute } => {
            if let Some(name) = held_attribute(state, attribute) {
                state.attributes_mut().remove(&name);
            }
        }
        Mutation::AddInstance { attribute, dataset, value } => {
            let dataset = pool.dataset(dataset);
            if let Some(name) = held_attribute(state, attribute)
                && let Some(instances) = state.attributes_mut().get_mut(&name)
                && !instances.contains(dataset.as_ref())
            {
                instances.insert(dataset, pool.instance(value));
            }
        }
        Mutation::RemoveInstance { attribute, instance } => {
            if let Some(name) = held_attribute(state, attribute)
                && let Some((dataset, count)) = held_instance(state, &name, instance)
            {
                if count == 1 {
                    state.attributes_mut().remove(&name);
                } else if let Some(instances) = state.attributes_mut().get_mut(&name) {
                    instances.remove(dataset.as_ref());
                }
            }
        }
        Mutation::Rewrite { attribute, instance, value } => {
            if let Some(name) = held_attribute(state, attribute)
                && let Some((dataset, _)) = held_instance(state, &name, instance)
                && let Some(instances) = state.attributes_mut().get_mut(&name)
            {
                instances.insert(dataset, pool.instance(value));
            }
        }
        Mutation::Reorder { attribute } => {
            if let Some(name) = held_attribute(state, attribute)
                && let Some(instances) = state.attributes_mut().remove(&name)
            {
                state.attributes_mut().insert_shared(name, instances);
            }
        }
    }
}

/// The grains `state` holds, in written order.
fn grains(state: &EntityState) -> Vec<StoredGrain> {
    state
        .attributes()
        .iter()
        .flat_map(|(name, instances)| {
            instances.iter().map(move |(dataset, _)| StoredGrain {
                name: name.as_str().to_owned(),
                dataset: dataset.map(|dataset| dataset.as_str().to_owned()),
            })
        })
        .collect()
}

/// A row the statement would write with a NULL ordinal, which `NOT NULL`
/// refuses.
#[derive(Debug)]
struct NullOrdinal(StoredGrain);

/// The ordinal a kept row holding `held` takes.
const fn kept(held: i32, ordinal: RowOrdinal) -> i32 {
    match ordinal {
        RowOrdinal::Absolute(ordinal) => ordinal,
        RowOrdinal::Shifted(shift) => held + shift,
    }
}

/// The rows after `edit`, from the rows `stored` before it, as the update
/// statement writes them: every sub-statement reads the rows as they stood
/// before the statement, a move or a rewrite reaches only a stored row, and an
/// insert only a grain no row stores.
fn applied(stored: &BTreeMap<StoredGrain, i32>, edit: &RowEdit<'_>) -> Result<BTreeMap<StoredGrain, i32>, NullOrdinal> {
    let mut rows = stored.clone();
    if edit.reach == EditReach::EveryRow {
        let written: BTreeSet<StoredGrain> = edit.written.iter().map(|written| StoredGrain::of(written.grain)).collect();
        rows.retain(|grain, _| written.contains(grain));
    }
    for grain in &edit.removed {
        rows.remove(&StoredGrain::of(*grain));
    }
    for moved in &edit.moved {
        let grain = StoredGrain::of(moved.grain);
        if let Some(&held) = stored.get(&grain) {
            rows.insert(grain, kept(held, moved.ordinal));
        }
    }
    for written in &edit.written {
        let grain = StoredGrain::of(written.grain);
        let ordinal = match (stored.get(&grain), written.placement) {
            (Some(&held), Placement::At(ordinal)) => Some(kept(held, ordinal)),
            (Some(_), Placement::After { .. }) | (None, Placement::At(RowOrdinal::Shifted(_))) => None,
            (None, Placement::At(RowOrdinal::Absolute(ordinal))) => Some(ordinal),
            (None, Placement::After { after: None, rank }) => Some(rank - 1),
            (None, Placement::After { after: Some(after), rank }) => stored.get(&StoredGrain::of(after)).map(|before| before + rank),
        };
        let ordinal = ordinal.ok_or_else(|| NullOrdinal(grain.clone()))?;
        rows.insert(grain, ordinal);
    }
    Ok(rows)
}

/// The grains `edit` names: written, moved or removed.
fn named(edit: &RowEdit<'_>) -> BTreeSet<StoredGrain> {
    edit.written
        .iter()
        .map(|written| written.grain)
        .chain(edit.moved.iter().map(|moved| moved.grain))
        .chain(edit.removed.iter().copied())
        .map(StoredGrain::of)
        .collect()
}

/// The properties every edit keeps: (a) the rows are the grains `current`
/// holds, (b) their ordinals are non-negative and strictly increase along its
/// written order, (c) no row the edit does not name changed, and (d) an edit
/// stating relative ordinals that keeps the order of its kept grains and
/// adds no instance moves no row.
fn check(
    previous: &EntityState,
    current: &EntityState,
    write: &Write,
    edit: &RowEdit<'_>,
    before: &BTreeMap<StoredGrain, i32>,
    after: &BTreeMap<StoredGrain, i32>,
) -> Result<(), TestCaseError> {
    let order = grains(current);
    let held: BTreeSet<StoredGrain> = order.iter().cloned().collect();
    prop_assert_eq!(&after.keys().cloned().collect::<BTreeSet<_>>(), &held, "{:?}", edit);
    let ordinals: Vec<i32> = order.iter().map(|grain| after[grain]).collect();
    prop_assert!(ordinals.first().is_none_or(|first| *first >= 0), "{:?}", ordinals);
    prop_assert!(ordinals.windows(2).all(|pair| pair[0] < pair[1]), "{:?} along {:?}", ordinals, order);
    let named = named(edit);
    for (grain, ordinal) in before.iter().filter(|(grain, _)| !named.contains(*grain)) {
        prop_assert_eq!(after.get(grain), Some(ordinal), "{:?}", grain);
    }
    let replaced: BTreeSet<StoredGrain> = grains(previous).into_iter().collect();
    let kept_before: Vec<StoredGrain> = grains(previous).into_iter().filter(|grain| held.contains(grain)).collect();
    let kept_after: Vec<StoredGrain> = order.iter().filter(|grain| replaced.contains(*grain)).cloned().collect();
    let adds = order.iter().any(|grain| !replaced.contains(grain));
    if write.ordinals == Ordinals::Relative && kept_before == kept_after && !adds {
        prop_assert!(edit.moved.is_empty(), "{:?}", edit);
    }
    Ok(())
}

fn mutation() -> impl Strategy<Value = Mutation> {
    let attribute = 0..NAMES.len();
    let dataset = 0..=DATASETS.len();
    let value = 0..VALUES;
    prop_oneof![
        3 => (attribute.clone(), dataset.clone(), value.clone()).prop_map(|(attribute, dataset, value)| Mutation::AppendAttribute { attribute, dataset, value }),
        2 => attribute.clone().prop_map(|attribute| Mutation::RemoveAttribute { attribute }),
        4 => (attribute.clone(), dataset, value.clone()).prop_map(|(attribute, dataset, value)| Mutation::AddInstance { attribute, dataset, value }),
        3 => (attribute.clone(), 0..8_usize).prop_map(|(attribute, instance)| Mutation::RemoveInstance { attribute, instance }),
        3 => (attribute.clone(), 0..8_usize, value).prop_map(|(attribute, instance, value)| Mutation::Rewrite { attribute, instance, value }),
        1 => attribute.prop_map(|attribute| Mutation::Reorder { attribute }),
    ]
}

fn write() -> impl Strategy<Value = Write> {
    let ordinals = prop_oneof![9 => Just(Ordinals::Relative), 1 => Just(Ordinals::Absolute)];
    (prop::collection::vec(mutation(), 1..=3), ordinals).prop_map(|(mutations, ordinals)| Write { mutations, ordinals })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn every_edit_sequence_keeps_ordinals_strictly_increasing_in_written_order(
        created in prop::collection::vec(mutation(), 0..=8),
        writes in prop::collection::vec(write(), 1..=20),
    ) {
        let pool = Pool::new();
        let mut state = committed(&document(&json!({})));
        for mutation in &created {
            mutate(&mut state, mutation, &pool);
        }
        let creation = RowEdit::between(None, &state, Ordinals::Relative).expect("an edit");
        let mut rows = applied(&BTreeMap::new(), &creation).expect("a create places every row");
        for write in &writes {
            let mut current = EntityState::clone(&state);
            for mutation in &write.mutations {
                mutate(&mut current, mutation, &pool);
            }
            let next = {
                let edit = RowEdit::between(Some(&state), &current, write.ordinals).expect("an edit");
                let next = applied(&rows, &edit).map_err(|NullOrdinal(grain)| TestCaseError::fail(format!("{grain:?} written without an ordinal by {edit:?}")))?;
                check(&state, &current, write, &edit, &rows, &next)?;
                next
            };
            rows = next;
            state = current;
        }
    }
}
