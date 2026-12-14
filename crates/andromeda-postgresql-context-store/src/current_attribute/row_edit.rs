//! What a write does to an Entity's `current_attributes` rows.
//!
//! An update knows the state it replaces, so it writes only what differs from
//! it: an instance that is new or not equal to the one it replaces is written
//! whole, an equal one whose ordinal changes gets its new ordinal and nothing
//! else, and a grain (clause 4.5.5) the new state no longer holds is removed.
//! An attribute both states share by pointer is equal without a look at its
//! instances. Everything is compared, system times included, because the rows
//! hold every member: an instance a write left as it was keeps its times, and
//! one it restated equal took the times it had (clause 4.8). A change anywhere
//! in an instance's sub-attribute tree rewrites its row, the elements included.
//!
//! An Entity's ordinals strictly increase along its written order, the
//! attributes in order and then each attribute's instances, gaps allowed, and
//! each stays below 2^30. The stored ordinals are not the positions of the
//! state an update replaces, so an update whose kept grains keep their order
//! states their ordinals relative to the stored ones: a deletion moves no row,
//! a kept grain moves by the number of new instances written before it, and a
//! new instance is placed after the kept grain before it. NGSI-LD's partial
//! operations insert new attributes and instances at the end and replace in
//! place, so they always keep that order. An update that reorders its kept
//! grains, or one told to state absolute ordinals, restages every kept grain at
//! its written position, which brings the Entity's ordinals back to 0 to n - 1.
//!
//! A write that replaces no state its writer read writes every instance at its
//! written position, and every stored grain it does not write is removed.

use crate::current_attribute::{
    flatten::{flatten_instance, ordinal},
    placement::{KeyedGrain, Placement, RowOrdinal},
    row::{CurrentAttributeRow, RowSystemTimes, WrittenTree},
};
use andromeda_ngsi_ld_entity::{entity_state::EntityState, instance::Instance};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_postgresql_attribute_instance::{flatten::FlattenError, name_keys::NameKeys};
use std::{collections::HashMap, sync::Arc};

/// The clause 4.5.5 identity of one top-level attribute instance.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InstanceGrain<'a> {
    /// The attribute name.
    pub name: &'a AttributeName,
    /// The `datasetId`, absent on the default instance.
    pub dataset_id: Option<&'a Identifier>,
}

/// Which stored rows a write accounts for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditReach {
    /// The written rows are every row the Entity keeps: a stored grain none of
    /// them has is removed.
    EveryRow,
    /// The edit names every row it writes, moves or removes; any other stored
    /// row stays as it is.
    NamedRows,
}

/// How an update states the ordinals of the rows it keeps.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ordinals {
    /// Relative to the stored ordinals, wherever the kept grains keep their
    /// order: a kept grain moves only past new instances written before it.
    Relative,
    /// At the written positions: every kept grain is restaged, which brings
    /// the Entity's ordinals back to 0 to n - 1.
    Absolute,
}

/// One instance a write stores whole.
#[derive(Clone, Copy, Debug)]
pub struct WrittenInstance<'a> {
    /// Its identity.
    pub grain: InstanceGrain<'a>,
    /// The instance.
    pub instance: &'a Instance,
    /// Where it lands among the Entity's instances.
    pub placement: Placement<InstanceGrain<'a>>,
}

/// One stored row a write keeps as it is but at another ordinal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MovedInstance<'a> {
    /// Its identity.
    pub grain: InstanceGrain<'a>,
    /// The ordinal it takes.
    pub ordinal: RowOrdinal,
}

/// What one write does to an Entity's rows.
#[derive(Debug)]
pub struct RowEdit<'a> {
    /// Which stored rows the edit accounts for.
    pub reach: EditReach,
    /// The instances written whole, in written order.
    pub written: Vec<WrittenInstance<'a>>,
    /// The rows that only take a new ordinal, in written order.
    pub moved: Vec<MovedInstance<'a>>,
    /// The grains removed.
    pub removed: Vec<InstanceGrain<'a>>,
}

impl<'a> RowEdit<'a> {
    /// The edit storing `current` in place of `replaced`, the state the write
    /// was computed from, or in place of whatever is stored when the writer
    /// read nothing, stating the ordinals of the rows it keeps as `ordinals`
    /// asks where the kept grains keep their order, and absolutely otherwise.
    ///
    /// # Errors
    ///
    /// Returns [`FlattenError::TooManyInstances`] when `current` holds more
    /// instances than an ordinal counts.
    pub fn between(replaced: Option<&'a EntityState>, current: &'a EntityState, ordinals: Ordinals) -> Result<RowEdit<'a>, FlattenError> {
        let Some(replaced) = replaced else {
            return Ok(RowEdit {
                reach: EditReach::EveryRow,
                written: placed(current)?
                    .into_iter()
                    .map(|(grain, instance, position)| WrittenInstance {
                        grain,
                        instance,
                        placement: Placement::At(RowOrdinal::Absolute(position)),
                    })
                    .collect(),
                moved: Vec::new(),
                removed: Vec::new(),
            });
        };
        let replacement = Replacement::of(replaced, current);
        let mut edit = RowEdit {
            reach: EditReach::NamedRows,
            written: Vec::new(),
            moved: Vec::new(),
            removed: replacement.removed(),
        };
        match ordinals {
            Ordinals::Relative if replacement.keeps_order() => replacement.place_relative(&mut edit)?,
            Ordinals::Relative | Ordinals::Absolute => replacement.place_absolute(&mut edit)?,
        }
        Ok(edit)
    }

    /// The rows of the instances written whole, each at its placement and
    /// its tree keyed, the kept row a new instance follows named by its keys.
    ///
    /// # Errors
    ///
    /// Returns [`FlattenError`] when a name has no key in `keys`, when an
    /// instance is not one a write commits, or when the keys of its tree
    /// cannot be computed.
    pub fn rows(&self, keys: &NameKeys) -> Result<Vec<CurrentAttributeRow<RowSystemTimes, Placement<KeyedGrain<'a>>, WrittenTree>>, FlattenError> {
        self.written
            .iter()
            .map(|written| {
                let placement = match written.placement {
                    Placement::At(ordinal) => Placement::At(ordinal),
                    Placement::After { after, rank } => Placement::After {
                        after: after.map(|grain| KeyedGrain::of(grain, keys)).transpose()?,
                        rank,
                    },
                };
                flatten_instance(written.grain.name, written.grain.dataset_id, written.instance, placement, keys)
            })
            .collect()
    }
}

/// What became of an instance the replaced state held.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kept {
    /// It is equal to the one held, so its row keeps its content.
    Unchanged,
    /// It differs from the one held, so its row is written whole.
    Rewritten,
}

/// The state an update replaces and the one it stores in its place.
struct Replacement<'a> {
    /// The state the update was computed from.
    replaced: &'a EntityState,
    /// The state it stores.
    current: &'a EntityState,
    /// Every instance `replaced` holds, by grain.
    stored: HashMap<InstanceGrain<'a>, &'a Instance>,
}

impl<'a> Replacement<'a> {
    /// The replacement of `replaced` by `current`.
    fn of(replaced: &'a EntityState, current: &'a EntityState) -> Replacement<'a> {
        Replacement {
            replaced,
            current,
            stored: grains(replaced).collect(),
        }
    }

    /// What became of the instance `replaced` held at `grain`, now
    /// `instance`; `None` when it held none there.
    fn kept(&self, grain: InstanceGrain<'a>, instance: &Instance) -> Option<Kept> {
        let held = self.stored.get(&grain)?;
        let shared = self
            .replaced
            .attributes()
            .get_shared(grain.name)
            .zip(self.current.attributes().get_shared(grain.name))
            .is_some_and(|(before, after)| Arc::ptr_eq(before, after));
        Some(if shared || *held == instance { Kept::Unchanged } else { Kept::Rewritten })
    }

    /// The grains `replaced` holds and `current` does not, in written order.
    fn removed(&self) -> Vec<InstanceGrain<'a>> {
        grains(self.replaced)
            .map(|(grain, _)| grain)
            .filter(|grain| !holds(self.current, *grain))
            .collect()
    }

    /// Whether the grains both states hold stand in the same order in each.
    fn keeps_order(&self) -> bool {
        let before = grains(self.replaced).map(|(grain, _)| grain).filter(|grain| holds(self.current, *grain));
        let after = grains(self.current).map(|(grain, _)| grain).filter(|grain| self.stored.contains_key(grain));
        before.eq(after)
    }

    /// Stage each instance of `current` relative to the stored ordinals: a
    /// kept grain shifted by the number of new instances before it, moved only
    /// when that number is not zero, and a new instance after the kept grain
    /// before it, ranked by the number of new instances up to it.
    fn place_relative(&self, edit: &mut RowEdit<'a>) -> Result<(), FlattenError> {
        let mut inserted = 0;
        let mut after = None;
        for (grain, instance) in grains(self.current) {
            let Some(kept) = self.kept(grain, instance) else {
                inserted += 1;
                edit.written.push(WrittenInstance {
                    grain,
                    instance,
                    placement: Placement::After {
                        after,
                        rank: ordinal(grain.name, inserted)?,
                    },
                });
                continue;
            };
            let shift = RowOrdinal::Shifted(ordinal(grain.name, inserted)?);
            match (kept, inserted) {
                (Kept::Unchanged, 0) => {}
                (Kept::Unchanged, _) => edit.moved.push(MovedInstance { grain, ordinal: shift }),
                (Kept::Rewritten, _) => edit.written.push(WrittenInstance {
                    grain,
                    instance,
                    placement: Placement::At(shift),
                }),
            }
            after = Some(grain);
        }
        Ok(())
    }

    /// Stage each instance of `current` at its written position: a kept grain
    /// moved there, a rewritten or new one written there.
    fn place_absolute(&self, edit: &mut RowEdit<'a>) -> Result<(), FlattenError> {
        for (grain, instance, position) in placed(self.current)? {
            let at = RowOrdinal::Absolute(position);
            match self.kept(grain, instance) {
                Some(Kept::Unchanged) => edit.moved.push(MovedInstance { grain, ordinal: at }),
                Some(Kept::Rewritten) | None => edit.written.push(WrittenInstance {
                    grain,
                    instance,
                    placement: Placement::At(at),
                }),
            }
        }
        Ok(())
    }
}

/// Whether `state` holds an instance at `grain`.
fn holds(state: &EntityState, grain: InstanceGrain<'_>) -> bool {
    state.attributes().get(grain.name).is_some_and(|instances| instances.contains(grain.dataset_id))
}

/// Every top-level instance of `state` with its identity, in written order.
fn grains(state: &EntityState) -> impl Iterator<Item = (InstanceGrain<'_>, &Instance)> {
    state.attributes().iter().flat_map(|(name, instances)| {
        instances
            .iter()
            .map(move |(dataset_id, instance)| (InstanceGrain { name, dataset_id }, instance))
    })
}

/// Every top-level instance of `state` with its identity and written position.
fn placed(state: &EntityState) -> Result<Vec<(InstanceGrain<'_>, &Instance, i32)>, FlattenError> {
    grains(state)
        .enumerate()
        .map(|(position, (grain, instance))| Ok((grain, instance, ordinal(grain.name, position)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::current_attribute::{
        placement::{Placement, RowOrdinal},
        round_trip_tests::{committed, dictionary, document, ex, ngsi, property, with},
        row_edit::{EditReach, InstanceGrain, MovedInstance, Ordinals, RowEdit},
    };
    use andromeda_ngsi_ld_entity::{attributes::Attributes, entity_state::EntityState, instance::Instance};
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, time::system_instant::SystemInstant};
    use chrono::{TimeZone, Utc};
    use sonic_rs::{Object, Value, json};

    /// The instant an update is committed at, after every fixture's creation.
    fn later() -> SystemInstant {
        SystemInstant::new(Utc.with_ymd_and_hms(2026, 10, 9, 13, 0, 0).single().expect("a valid instant"))
    }

    fn name(term: &str) -> AttributeName {
        ex(term).parse().expect("a valid attribute name")
    }

    fn dataset(raw: &str) -> Identifier {
        raw.parse().expect("a valid dataset identifier")
    }

    /// A Property holding the number `value`.
    fn number(value: f64) -> Value {
        property(&json!([{"@value": value}]))
    }

    /// The default instance at `default`, then one instance per `(datasetId,
    /// value)` of `datasets`, in that order.
    fn instances(default: f64, datasets: &[(&str, f64)]) -> Value {
        let mut held = vec![number(default)];
        held.extend(
            datasets
                .iter()
                .map(|(id, value)| with(number(*value), &json!({ngsi("datasetId"): [{"@id": id}]}))),
        );
        Value::from(held)
    }

    /// `temperature` at `value`, its `accuracy` sub-attribute at `accuracy`,
    /// beside 49 more attributes: 50 in all. The members are written in key
    /// order, so `temperature` is the last.
    fn sensor(value: f64, accuracy: f64) -> Value {
        let mut attributes = Object::new();
        attributes.insert(&ex("temperature"), json!([with(number(value), &json!({ex("accuracy"): [number(accuracy)]}))]));
        for index in 0..49 {
            attributes.insert(&ex(&format!("reading{index:02}")), json!([number(f64::from(index))]));
        }
        document(&Value::from(attributes))
    }

    /// `state` with its attributes put in the order of the terms `order`.
    fn in_order(mut state: EntityState, order: &[&str]) -> EntityState {
        let attributes: Attributes = order
            .iter()
            .map(|term| {
                let instances = state.attributes().get(ex(term)).expect("an attribute of the state").clone();
                (name(term), instances)
            })
            .collect();
        *state.attributes_mut() = attributes;
        state
    }

    /// The state a create commits from `attributes`, its attributes in the
    /// order of `order`.
    fn created(attributes: &Value, order: &[&str]) -> EntityState {
        in_order(committed(&document(attributes)), order)
    }

    /// The state an update commits from `attributes` in place of `previous`,
    /// its attributes in the order of `order`.
    fn updated(previous: &EntityState, attributes: &Value, order: &[&str]) -> EntityState {
        let parsed = EntityState::from_slice(document(attributes).to_string().as_bytes()).expect("a stored entity");
        let mut state = in_order(parsed, order);
        state.settle(Some(previous), later());
        state
    }

    /// The state an update commits from the whole stored `document` in place
    /// of `previous`.
    fn updated_document(previous: &EntityState, document: &Value) -> EntityState {
        let mut state = EntityState::from_slice(document.to_string().as_bytes()).expect("a stored entity");
        state.settle(Some(previous), later());
        state
    }

    fn grain<'a>(name: &'a AttributeName, dataset_id: Option<&'a Identifier>) -> InstanceGrain<'a> {
        InstanceGrain { name, dataset_id }
    }

    /// The grain and placement of every instance `edit` writes whole.
    fn written<'a>(edit: &RowEdit<'a>) -> Vec<(InstanceGrain<'a>, Placement<InstanceGrain<'a>>)> {
        edit.written.iter().map(|written| (written.grain, written.placement)).collect()
    }

    fn moved(grain: InstanceGrain<'_>, ordinal: RowOrdinal) -> MovedInstance<'_> {
        MovedInstance { grain, ordinal }
    }

    /// `level` holding its default and `urn:ds:1`, then `pressure` and `flow`.
    fn inner_attribute_fixture(level: &Value, pressure: f64) -> Value {
        json!({ex("level"): level, ex("pressure"): [number(pressure)], ex("flow"): [number(4.0)]})
    }

    /// The order `level`, `pressure`, `flow`, which no key order gives.
    const INNER_ORDER: [&str; 3] = ["level", "pressure", "flow"];

    #[test]
    fn an_update_binds_only_the_changed_attribute() {
        let previous = committed(&sensor(20.0, 0.5));
        let current = updated_document(&previous, &sensor(21.0, 0.5));
        let edit = RowEdit::between(Some(&previous), &current, Ordinals::Relative).expect("an edit");
        let temperature = name("temperature");
        pretty_assertions::assert_eq!(written(&edit), vec![(grain(&temperature, None), Placement::At(RowOrdinal::Shifted(0)))]);
        assert!(edit.moved.is_empty() && edit.removed.is_empty(), "{edit:?}");
        pretty_assertions::assert_eq!(edit.reach, EditReach::NamedRows);
    }

    /// U2: a change anywhere in an instance's sub-attribute tree rewrites the
    /// row that holds it, with its whole element array.
    #[test]
    fn a_sub_attribute_change_rewrites_its_row_only() {
        let previous = committed(&sensor(20.0, 0.5));
        let current = updated_document(&previous, &sensor(20.0, 0.25));
        let edit = RowEdit::between(Some(&previous), &current, Ordinals::Relative).expect("an edit");
        let (keys, _) = dictionary(&current);
        let rows = edit.rows(&keys).expect("the written instances flatten");
        pretty_assertions::assert_eq!(rows.len(), 1);
        pretty_assertions::assert_eq!(edit.written[0].grain.name.as_str(), ex("temperature"));
        pretty_assertions::assert_eq!(rows[0].sub_attributes.elements.len(), 1, "the accuracy element travels with its row");
        assert!(rows[0].sub_attributes.elements[0].modified_at.is_some_and(|instant| instant == later().get()));
    }

    /// Clause 4.8: an instance restated with the content it had keeps its
    /// system times, so it equals the stored one and nothing is written.
    #[test]
    fn an_unchanged_restatement_binds_no_rows() {
        let previous = committed(&sensor(20.0, 0.5));
        let current = updated_document(&previous, &sensor(20.0, 0.5));
        let edit = RowEdit::between(Some(&previous), &current, Ordinals::Relative).expect("an edit");
        assert!(edit.written.is_empty() && edit.moved.is_empty() && edit.removed.is_empty(), "{edit:?}");
    }

    /// A changed instance keeps the `createdAt` it was created with; only its
    /// `modifiedAt` moves (clause 4.8).
    #[test]
    fn a_changed_instance_keeps_its_created_at_in_its_row() {
        let previous = committed(&sensor(20.0, 0.5));
        let current = updated_document(&previous, &sensor(21.0, 0.5));
        let edit = RowEdit::between(Some(&previous), &current, Ordinals::Relative).expect("an edit");
        let (keys, _) = dictionary(&current);
        let rows = edit.rows(&keys).expect("the written instances flatten");
        let created = previous
            .attributes()
            .get(ex("temperature"))
            .and_then(|instances| instances.get(None))
            .and_then(Instance::created_at)
            .expect("a stamped instance");
        pretty_assertions::assert_eq!(rows[0].system_times.created_at, created.get());
        pretty_assertions::assert_eq!(rows[0].system_times.modified_at, later().get());
    }

    /// Clause 4.5.5: removing one dataset instance removes its grain alone,
    /// and the rows after it keep their ordinals, gaps being allowed.
    #[test]
    fn removing_a_dataset_instance_moves_no_other_row() {
        let previous = committed(&document(
            &json!({ex("level"): instances(1.0, &[("urn:ds:1", 2.0), ("urn:ds:2", 2.0)]), ex("pressure"): [number(3.0)]}),
        ));
        let current = updated_document(
            &previous,
            &document(&json!({ex("level"): instances(1.0, &[("urn:ds:2", 2.0)]), ex("pressure"): [number(3.0)]})),
        );
        let edit = RowEdit::between(Some(&previous), &current, Ordinals::Relative).expect("an edit");
        let (level, first) = (name("level"), dataset("urn:ds:1"));
        pretty_assertions::assert_eq!(edit.removed, vec![grain(&level, Some(&first))]);
        assert!(edit.written.is_empty() && edit.moved.is_empty(), "{edit:?}");
    }

    /// A removed attribute takes every one of its grains with it, its
    /// sub-attributes inside them; removing the last attribute moves no other
    /// row.
    #[test]
    fn a_removed_attribute_removes_every_grain_it_held() {
        let previous = committed(&sensor(20.0, 0.5));
        let mut current = EntityState::clone(&previous);
        current.attributes_mut().remove(ex("temperature"));
        let edit = RowEdit::between(Some(&previous), &current, Ordinals::Relative).expect("an edit");
        let removed = name("temperature");
        pretty_assertions::assert_eq!(edit.removed, vec![grain(&removed, None)]);
        assert!(edit.written.is_empty() && edit.moved.is_empty(), "the last attribute moves nothing: {edit:?}");
    }

    #[test]
    fn removing_the_first_attribute_moves_no_row() {
        let previous = committed(&sensor(20.0, 0.5));
        let mut current = EntityState::clone(&previous);
        current.attributes_mut().remove(ex("reading00"));
        let edit = RowEdit::between(Some(&previous), &current, Ordinals::Relative).expect("an edit");
        let removed = name("reading00");
        pretty_assertions::assert_eq!(edit.removed, vec![grain(&removed, None)]);
        assert!(edit.written.is_empty() && edit.moved.is_empty(), "{edit:?}");
    }

    /// A new attribute goes after every other, as a merge places it (clause
    /// 5.6.17), after the last instance the Entity keeps, and moves nothing.
    #[test]
    fn a_new_attribute_is_placed_after_the_last_instance() {
        let previous = committed(&sensor(20.0, 0.5));
        let humidity_state = committed(&document(&json!({ex("humidity"): [number(40.0)]})));
        let mut current = EntityState::clone(&previous);
        let instances = humidity_state.attributes().get_shared(ex("humidity")).expect("the attribute").clone();
        current.attributes_mut().insert_shared(name("humidity"), instances);
        let edit = RowEdit::between(Some(&previous), &current, Ordinals::Relative).expect("an edit");
        let (humidity, temperature) = (name("humidity"), name("temperature"));
        pretty_assertions::assert_eq!(
            written(&edit),
            vec![(
                grain(&humidity, None),
                Placement::After {
                    after: Some(grain(&temperature, None)),
                    rank: 1
                }
            )]
        );
        assert!(edit.moved.is_empty() && edit.removed.is_empty(), "{edit:?}");
    }

    /// Clause 4.5.5: a new dataset instance goes after the attribute's other
    /// instances, so the instances of every later attribute move by one.
    #[test]
    fn a_new_dataset_instance_of_an_inner_attribute_shifts_the_instances_after_it() {
        let previous = created(&inner_attribute_fixture(&instances(1.0, &[("urn:ds:1", 2.0)]), 3.0), &INNER_ORDER);
        let current = updated(
            &previous,
            &inner_attribute_fixture(&instances(1.0, &[("urn:ds:1", 2.0), ("urn:ds:2", 2.5)]), 3.0),
            &INNER_ORDER,
        );
        let edit = RowEdit::between(Some(&previous), &current, Ordinals::Relative).expect("an edit");
        let (level, pressure, flow, first, second) = (name("level"), name("pressure"), name("flow"), dataset("urn:ds:1"), dataset("urn:ds:2"));
        pretty_assertions::assert_eq!(
            written(&edit),
            vec![(
                grain(&level, Some(&second)),
                Placement::After {
                    after: Some(grain(&level, Some(&first))),
                    rank: 1
                }
            )]
        );
        pretty_assertions::assert_eq!(
            edit.moved,
            vec![
                moved(grain(&pressure, None), RowOrdinal::Shifted(1)),
                moved(grain(&flow, None), RowOrdinal::Shifted(1)),
            ]
        );
        assert!(edit.removed.is_empty(), "{edit:?}");
    }

    #[test]
    fn new_instances_after_one_kept_grain_take_consecutive_ranks() {
        let previous = created(&inner_attribute_fixture(&instances(1.0, &[("urn:ds:1", 2.0)]), 3.0), &INNER_ORDER);
        let current = updated(
            &previous,
            &inner_attribute_fixture(&instances(1.0, &[("urn:ds:1", 2.0), ("urn:ds:2", 2.5), ("urn:ds:3", 2.75)]), 3.0),
            &INNER_ORDER,
        );
        let edit = RowEdit::between(Some(&previous), &current, Ordinals::Relative).expect("an edit");
        let (level, pressure, flow) = (name("level"), name("pressure"), name("flow"));
        let (first, second, third) = (dataset("urn:ds:1"), dataset("urn:ds:2"), dataset("urn:ds:3"));
        let after_first = Some(grain(&level, Some(&first)));
        pretty_assertions::assert_eq!(
            written(&edit),
            vec![
                (grain(&level, Some(&second)), Placement::After { after: after_first, rank: 1 }),
                (grain(&level, Some(&third)), Placement::After { after: after_first, rank: 2 }),
            ]
        );
        pretty_assertions::assert_eq!(
            edit.moved,
            vec![
                moved(grain(&pressure, None), RowOrdinal::Shifted(2)),
                moved(grain(&flow, None), RowOrdinal::Shifted(2)),
            ]
        );
    }

    #[test]
    fn a_rewritten_instance_after_an_insertion_is_written_with_its_shift() {
        let previous = created(&inner_attribute_fixture(&instances(1.0, &[("urn:ds:1", 2.0)]), 3.0), &INNER_ORDER);
        let current = updated(
            &previous,
            &inner_attribute_fixture(&instances(1.0, &[("urn:ds:1", 2.0), ("urn:ds:2", 2.5)]), 3.5),
            &INNER_ORDER,
        );
        let edit = RowEdit::between(Some(&previous), &current, Ordinals::Relative).expect("an edit");
        let (level, pressure, flow, first, second) = (name("level"), name("pressure"), name("flow"), dataset("urn:ds:1"), dataset("urn:ds:2"));
        pretty_assertions::assert_eq!(
            written(&edit),
            vec![
                (
                    grain(&level, Some(&second)),
                    Placement::After {
                        after: Some(grain(&level, Some(&first))),
                        rank: 1
                    }
                ),
                (grain(&pressure, None), Placement::At(RowOrdinal::Shifted(1))),
            ]
        );
        pretty_assertions::assert_eq!(edit.moved, vec![moved(grain(&flow, None), RowOrdinal::Shifted(1))]);
    }

    #[test]
    fn a_rewritten_instance_before_any_insertion_keeps_its_stored_ordinal() {
        let previous = created(&inner_attribute_fixture(&instances(1.0, &[("urn:ds:1", 2.0)]), 3.0), &INNER_ORDER);
        let current = updated(&previous, &inner_attribute_fixture(&instances(1.5, &[("urn:ds:1", 2.0)]), 3.0), &INNER_ORDER);
        let edit = RowEdit::between(Some(&previous), &current, Ordinals::Relative).expect("an edit");
        let level = name("level");
        pretty_assertions::assert_eq!(written(&edit), vec![(grain(&level, None), Placement::At(RowOrdinal::Shifted(0)))]);
        assert!(edit.moved.is_empty() && edit.removed.is_empty(), "{edit:?}");
    }

    /// No kept grain precedes a new first instance, so it is placed from
    /// `rank - 1`, ordinal 0, and every kept grain moves past it.
    #[test]
    fn a_new_first_instance_is_placed_from_rank_minus_one() {
        let previous = committed(&document(&json!({ex("b"): [number(2.0)]})));
        let current = updated(&previous, &json!({ex("a"): [number(1.0)], ex("b"): [number(2.0)]}), &["a", "b"]);
        let edit = RowEdit::between(Some(&previous), &current, Ordinals::Relative).expect("an edit");
        let (first, second) = (name("a"), name("b"));
        pretty_assertions::assert_eq!(written(&edit), vec![(grain(&first, None), Placement::After { after: None, rank: 1 })]);
        pretty_assertions::assert_eq!(edit.moved, vec![moved(grain(&second, None), RowOrdinal::Shifted(1))]);
    }

    /// No partial operation reorders the instances it keeps, but an edit that
    /// does is staged at the written positions, as an overwrite is.
    #[test]
    fn kept_grains_in_another_order_are_restaged_at_their_positions() {
        let attributes = json!({ex("a"): [number(1.0)], ex("b"): [number(2.0)], ex("c"): [number(3.0)]});
        let previous = created(&attributes, &["a", "b", "c"]);
        let current = updated(&previous, &attributes, &["c", "a", "b"]);
        let edit = RowEdit::between(Some(&previous), &current, Ordinals::Relative).expect("an edit");
        let (a, b, c) = (name("a"), name("b"), name("c"));
        pretty_assertions::assert_eq!(
            edit.moved,
            vec![
                moved(grain(&c, None), RowOrdinal::Absolute(0)),
                moved(grain(&a, None), RowOrdinal::Absolute(1)),
                moved(grain(&b, None), RowOrdinal::Absolute(2)),
            ]
        );
        assert!(edit.written.is_empty() && edit.removed.is_empty(), "{edit:?}");
    }

    /// A write rerun with absolute ordinals cannot know which stored ordinals
    /// equal their positions, so it restages every kept grain.
    #[test]
    fn absolute_ordinals_restage_every_kept_grain() {
        let previous = committed(&document(
            &json!({ex("level"): instances(1.0, &[("urn:ds:1", 2.0), ("urn:ds:2", 2.0)]), ex("pressure"): [number(3.0)]}),
        ));
        let current = updated_document(
            &previous,
            &document(&json!({ex("level"): instances(1.0, &[("urn:ds:2", 2.0), ("urn:ds:3", 2.0)]), ex("pressure"): [number(3.0)]})),
        );
        let edit = RowEdit::between(Some(&previous), &current, Ordinals::Absolute).expect("an edit");
        let (level, pressure) = (name("level"), name("pressure"));
        let (first, second, third) = (dataset("urn:ds:1"), dataset("urn:ds:2"), dataset("urn:ds:3"));
        pretty_assertions::assert_eq!(edit.removed, vec![grain(&level, Some(&first))]);
        pretty_assertions::assert_eq!(
            edit.moved,
            vec![
                moved(grain(&level, None), RowOrdinal::Absolute(0)),
                moved(grain(&level, Some(&second)), RowOrdinal::Absolute(1)),
                moved(grain(&pressure, None), RowOrdinal::Absolute(3)),
            ]
        );
        pretty_assertions::assert_eq!(written(&edit), vec![(grain(&level, Some(&third)), Placement::At(RowOrdinal::Absolute(2)))]);
    }

    /// An update whose writer read nothing writes every instance at its
    /// written position, and lets the statement remove every grain it does not
    /// write.
    #[test]
    fn an_update_that_read_nothing_writes_every_row_at_its_position() {
        let current = committed(&sensor(20.0, 0.5));
        let edit = RowEdit::between(None, &current, Ordinals::Relative).expect("an edit");
        pretty_assertions::assert_eq!(edit.reach, EditReach::EveryRow);
        let placements: Vec<Placement<InstanceGrain<'_>>> = edit.written.iter().map(|written| written.placement).collect();
        let positions: Vec<Placement<InstanceGrain<'_>>> = (0..50).map(|position| Placement::At(RowOrdinal::Absolute(position))).collect();
        pretty_assertions::assert_eq!(placements, positions);
        assert!(edit.moved.is_empty() && edit.removed.is_empty(), "{edit:?}");
    }
}
