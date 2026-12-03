//! Assembling an Entity's attributes from its `current_attributes` rows.
//!
//! Rows are read without an order. An attribute's instances take the order of
//! their ordinals, and the attributes the order of their first instance. Rows
//! are put in order by attribute key, then ordinal, so the instances of one
//! attribute stand together whatever their ordinals: each attribute's name is
//! looked up and its instances gathered once, and the attributes are then put
//! in written order and collected in one pass.

use crate::current_attribute::row::CurrentAttributeRow;
use andromeda_ngsi_ld_entity::{attribute_instances::AttributeInstances, attributes::Attributes, instance::Instance};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_postgresql_attribute_instance::{
    assemble::{AssemblyError, attribute_name, instance, sub_attributes},
    name_keys::KeyNames,
};

/// The attributes an Entity's rows hold, in written order.
///
/// # Errors
///
/// Returns [`AssemblyError`] when a key has no name in `names`, when two rows
/// hold one instance grain (clause 4.5.5), or when the rows break another
/// invariant of the stored layout.
pub fn assemble(mut rows: Vec<CurrentAttributeRow>, names: &KeyNames) -> Result<Attributes, AssemblyError> {
    rows.sort_unstable_by_key(|row| (row.members.attribute_name_key.get(), row.ordinal));
    let mut attributes: Vec<(i32, AttributeName, AttributeInstances)> = Vec::with_capacity(rows.len());
    let mut rows = rows.into_iter().peekable();
    while let Some(first) = rows.next() {
        let key = first.members.attribute_name_key;
        let name = attribute_name(key, names)?;
        let ordinal = first.ordinal;
        let (dataset_id, assembled) = row_instance(&name, first, names)?;
        let mut instances = AttributeInstances::one(dataset_id, assembled);
        while let Some(row) = rows.next_if(|row| row.members.attribute_name_key == key) {
            let (dataset_id, assembled) = row_instance(&name, row, names)?;
            instances.insert_new(dataset_id, assembled).map_err(AssemblyError::RepeatedInstance)?;
        }
        attributes.push((ordinal, name, instances));
    }
    attributes.sort_unstable_by_key(|(ordinal, _, _)| *ordinal);
    Ok(attributes.into_iter().map(|(_, name, instances)| (name, instances)).collect())
}

/// The instance of `name` that `row` holds, with its `datasetId`.
///
/// # Errors
///
/// Returns [`AssemblyError`] when a key has no name in `names`, or when the
/// row breaks an invariant of the stored layout.
fn row_instance(name: &AttributeName, row: CurrentAttributeRow, names: &KeyNames) -> Result<(Option<Identifier>, Instance), AssemblyError> {
    let sub_attributes = sub_attributes(row.sub_attributes, names)?;
    instance(name, row.members, (Some(row.created_at), Some(row.modified_at)), sub_attributes, names)
}

#[cfg(test)]
mod tests {
    use crate::current_attribute::{
        assemble::assemble,
        flatten::flatten,
        round_trip_tests::{committed, dictionary, document, ex, ngsi, property, with},
        row::CurrentAttributeRow,
    };
    use andromeda_postgresql_attribute_instance::{assemble::AssemblyError, name_keys::KeyNames};
    use pretty_assertions::assert_eq;
    use serde_json::{Value, json};

    /// A Property instance holding `value`, in the dataset `dataset` when one
    /// is named.
    fn instance(value: i64, dataset: Option<&str>) -> Value {
        let held = property(&json!([{"@value": value}]));
        match dataset {
            Some(dataset) => with(held, &json!({ngsi("datasetId"): [{"@id": dataset}]})),
            None => held,
        }
    }

    /// The rows of an Entity holding `attributes`, renumbered to `ordinals` in
    /// written order, with the names their keys stand for.
    fn renumbered(attributes: &Value, ordinals: &[i32]) -> (Vec<CurrentAttributeRow>, KeyNames) {
        let state = committed(&document(attributes));
        let (keys, names) = dictionary(&state);
        let mut rows = flatten(state.attributes(), &keys).expect("the state flattens");
        for (row, ordinal) in rows.iter_mut().zip(ordinals) {
            row.ordinal = *ordinal;
        }
        (rows, names)
    }

    /// The attributes `rows` assemble to, each with the `datasetId` of each of
    /// its instances, in order.
    fn assembled_order(rows: Vec<CurrentAttributeRow>, names: &KeyNames) -> Vec<(String, Vec<Option<String>>)> {
        let attributes = assemble(rows, names).expect("the rows assemble");
        attributes
            .iter()
            .map(|(name, instances)| {
                let datasets = instances
                    .iter()
                    .map(|(dataset, _)| dataset.map(|dataset| dataset.as_str().to_owned()))
                    .collect();
                (name.as_str().to_owned(), datasets)
            })
            .collect()
    }

    /// An attribute takes the place of its first instance, and its instances
    /// the order of their ordinals, even when another attribute's row stands
    /// between them.
    #[test]
    fn rows_of_one_attribute_around_another_keep_both_orders() {
        let attributes = json!({
            ex("a"): [instance(1, Some("urn:ngsi-ld:Dataset:1")), instance(2, Some("urn:ngsi-ld:Dataset:2"))],
            ex("b"): [instance(3, None)]
        });
        let (rows, names) = renumbered(&attributes, &[2, 0, 1]);
        assert_eq!(
            assembled_order(rows, &names),
            vec![
                (
                    ex("a"),
                    vec![Some("urn:ngsi-ld:Dataset:2".to_owned()), Some("urn:ngsi-ld:Dataset:1".to_owned())]
                ),
                (ex("b"), vec![None]),
            ]
        );
    }

    /// Allocations assembling the rows of an Entity of 50 and of 100
    /// Properties, each holding one default instance.
    const SINGLE_INSTANCE_ASSEMBLY_ALLOCATIONS: [u64; 2] = [153, 303];

    /// The allocations of assembling, a second time, the rows of an Entity of
    /// `count` Properties that each hold one default instance.
    fn single_instance_assembly_count(count: usize) -> u64 {
        let attributes = Value::Object(
            (0..count)
                .map(|index| (ex(&format!("a{index}")), json!([instance(i64::try_from(index).expect("a small index"), None)])))
                .collect(),
        );
        let ordinals = (0..count).map(|index| i32::try_from(index).expect("a small index")).collect::<Vec<_>>();
        let (rows, names) = renumbered(&attributes, &ordinals);
        drop(assemble(rows, &names).expect("the rows assemble"));
        let (rows, names) = renumbered(&attributes, &ordinals);
        let mut assembled = None;
        let counted = allocation_counter::measure(|| assembled = Some(assemble(rows, &names)));
        assert!(assembled.is_some_and(|attributes| attributes.is_ok_and(|attributes| attributes.len() == count)));
        counted.count_total
    }

    /// An attribute of one instance holds it without a map, so assembling it
    /// costs the instance's own allocations and no table for its identity.
    #[test]
    fn assembling_single_instance_attributes_makes_the_pinned_allocations() {
        assert_eq!(
            [single_instance_assembly_count(50), single_instance_assembly_count(100)],
            SINGLE_INSTANCE_ASSEMBLY_ALLOCATIONS
        );
    }

    /// Clause 4.5.5: one grain is one instance, however far apart its two
    /// rows stand.
    #[test]
    fn two_rows_of_one_grain_far_apart_are_refused() {
        let attributes = json!({ex("a"): [instance(1, None)], ex("b"): [instance(2, None)], ex("c"): [instance(3, None)]});
        let (mut rows, names) = renumbered(&attributes, &[0, 1, 2]);
        rows[2].members.attribute_name_key = rows[0].members.attribute_name_key;
        assert!(matches!(assemble(rows, &names), Err(AssemblyError::RepeatedInstance(_))));
    }
}
