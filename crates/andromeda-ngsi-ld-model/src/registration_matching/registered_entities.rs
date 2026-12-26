//! What a registration block registers of the entities one names: the types it
//! registers one of them by, the identifiers and the types a request narrowed to
//! it names, itself narrowed to some of them, and the identifiers it registers
//! those of a type by (clauses 4.3.6.1, 5.2.8, 5.2.10 and 5.12).

use crate::{
    entity_info::{EntityInfo, EntityTypeSelection},
    registration::info::RegistrationInfo,
    registration_matching::entity_specification::{EntitySpecification, TypeConstraint},
};
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_query::filter::listed_holders::RegisteredIdentifiers;
use std::slice;

/// Those of `types` that `block` registers the entity `id` by: all of them for a
/// block that registers no entity, which matches every one.
pub fn registered_types<'t>(block: &RegistrationInfo, id: &Identifier, types: &'t [EntityTypeName]) -> impl Iterator<Item = &'t EntityTypeName> {
    types
        .iter()
        .filter(move |entity_type| EntitySpecification::of_entity(slice::from_ref(*entity_type), id).matches_entity_axis(block))
}

/// Those of `ids` an entity `block` registers may have, whatever its types: what a
/// request narrowed to the block names of them (clause 4.3.6.1).
pub fn registered_ids<'i>(block: &RegistrationInfo, ids: impl Iterator<Item = &'i Identifier>) -> impl Iterator<Item = &'i Identifier> {
    ids.filter(|id| EntitySpecification::of_entity(&[], id).matches_entity_axis(block))
}

/// Those of `ids` an entity that one of `entries` registers may have, whatever its types,
/// as [`registered_ids`] gives them for a whole block.
pub fn ids_registered_by<'i>(entries: &[&EntityInfo], ids: impl Iterator<Item = &'i Identifier>) -> impl Iterator<Item = &'i Identifier> {
    ids.filter(|id| {
        let entity = EntitySpecification::of_entity(&[], id);
        entries.iter().any(|entry| entity.matches_entity_info(entry))
    })
}

/// Those of `types` an entity `block` registers may be of, whatever its
/// identifier: what a request narrowed to the block names of them (clause
/// 4.3.6.1).
pub fn named_types<'t>(block: &RegistrationInfo, types: impl Iterator<Item = &'t EntityTypeName>) -> impl Iterator<Item = &'t EntityTypeName> {
    types.filter(|entity_type| {
        let of_the_type = EntitySpecification {
            types: TypeConstraint::OneOf(slice::from_ref(*entity_type)),
            ids: &[],
            id_pattern: None,
        };
        of_the_type.matches_entity_axis(block)
    })
}

/// `block` registering what it does of the entities `ids` alone, each of any of
/// `types`.
#[must_use]
pub fn narrowed_to_entities(block: &RegistrationInfo, ids: &[&Identifier], types: &[&EntityTypeName]) -> RegistrationInfo {
    let types: Vec<EntityTypeName> = types.iter().copied().cloned().collect(); // clone: the narrowed block owns the types it names
    let entities = ids.iter().map(|id| EntityInfo {
        type_: EntityTypeSelection::Several(types.clone()), // clone: each entity is registered by the types itself
        id: Some((*id).clone()),                            // clone: the narrowed block owns the entities it names
        id_pattern: None,
    });
    RegistrationInfo {
        entities: Some(entities.collect()),
        property_names: block.property_names.clone(), // clone: the block keeps what it registers
        relationship_names: block.relationship_names.clone(),
    }
}

/// The identifiers `blocks` register entities of `entity_type` by, none where
/// none registers one. `None` where a block registers every entity of the type.
pub fn registered_identifiers<'b>(blocks: impl IntoIterator<Item = &'b RegistrationInfo>, entity_type: &EntityTypeName) -> Option<RegisteredIdentifiers> {
    let mut registered = RegisteredIdentifiers::default();
    for block in blocks {
        for entity in block.entities.as_ref()?.iter().filter(|entity| entity.type_.names().contains(entity_type)) {
            match (&entity.id, &entity.id_pattern) {
                // clone: the identifiers outlive the registrations they are read from
                (Some(id), _) => registered.ids.push(id.clone()),
                (None, Some(pattern)) => registered.patterns.push(pattern.clone()),
                (None, None) => return None,
            }
        }
    }
    Some(registered)
}

#[cfg(test)]
mod tests {
    use crate::{
        registration::info::RegistrationInfo,
        registration_matching::registered_entities::{
            ids_registered_by,
            named_types,
            narrowed_to_entities,
            registered_identifiers,
            registered_ids,
            registered_types,
        },
    };
    use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
    use sonic_rs::json;

    fn block(value: &sonic_rs::Value) -> RegistrationInfo {
        sonic_rs::from_value(value).expect("a registration block")
    }

    fn types(names: &[&str]) -> Vec<EntityTypeName> {
        names.iter().map(|name| name.parse().expect("a type")).collect()
    }

    fn id(id: &str) -> Identifier {
        id.parse().expect("an identifier")
    }

    /// Clause 5.12: the type and the identifier are matched on one entry, so the
    /// type of an entry for another entity registers this one by nothing.
    #[test]
    fn an_entity_is_registered_by_the_types_of_the_entries_that_name_it() {
        let rooms = block(&json!({"entities": [{"type": "Room", "id": "urn:r:1"}, {"type": ["Hall", "Floor"], "idPattern": "^urn:r:"}]}));
        let named = types(&["Room", "Hall", "Cellar"]);
        let registered =
            |block: &RegistrationInfo, entity: &str| -> Vec<String> { registered_types(block, &id(entity), &named).map(ToString::to_string).collect() };
        pretty_assertions::assert_eq!(registered(&rooms, "urn:r:1"), ["Room", "Hall"]);
        pretty_assertions::assert_eq!(registered(&rooms, "urn:r:2"), ["Hall"]);
        pretty_assertions::assert_eq!(registered(&rooms, "urn:f:1"), Vec::<String>::new());
        let attributes = block(&json!({"propertyNames": ["temperature"]}));
        pretty_assertions::assert_eq!(registered(&attributes, "urn:f:1"), ["Room", "Hall", "Cellar"]);
    }

    /// Clause 5.2.8: an entry registers the entity of its `id`, else those its `idPattern`
    /// matches, else every one.
    #[test]
    fn some_entries_of_a_block_register_identifiers_of_their_own() {
        let block = block(&json!({"entities": [
            {"type": "Room", "id": "urn:r:1", "idPattern": "^urn:"},
            {"type": "Hall", "idPattern": "^urn:h:"},
            {"type": "Cellar"}
        ]}));
        let ids = ["urn:r:1", "urn:h:1", "urn:c:1"].map(id);
        let entries: Vec<_> = block.entities.iter().flatten().collect();
        for (chosen, expected) in [
            (&entries[..1], &ids[..1]),
            (&entries[1..2], &ids[1..2]),
            (&entries[..2], &ids[..2]),
            (&entries[1..], &ids[..]),
            (&[], &[]),
        ] {
            let registered: Vec<_> = ids_registered_by(chosen, ids.iter()).cloned().collect();
            pretty_assertions::assert_eq!(registered, expected);
        }
    }

    /// A request names the identifiers and the types a block covers each on its
    /// own, so it can name an entity and a type no entry registers together.
    #[test]
    fn a_block_covers_identifiers_and_types_apart() {
        let block = block(&json!({"entities": [{"type": "Room", "id": "urn:r:1"}, {"type": "Hall", "idPattern": "^urn:r:"}]}));
        let ids = [id("urn:r:1"), id("urn:r:2"), id("urn:f:1")];
        pretty_assertions::assert_eq!(registered_ids(&block, ids.iter()).collect::<Vec<_>>(), [&ids[0], &ids[1]]);
        let names = types(&["Room", "Cellar", "Hall"]);
        pretty_assertions::assert_eq!(named_types(&block, names.iter()).collect::<Vec<_>>(), [&names[0], &names[2]]);
    }

    /// The narrowed block names the entities one by one and declares the
    /// Attributes the whole one does.
    #[test]
    fn a_block_is_narrowed_to_entities_by_their_identifiers() {
        let whole = block(&json!({
            "entities": [{"type": "Room", "id": "urn:r:1"}, {"type": "Hall"}],
            "propertyNames": ["temperature"],
            "relationshipNames": ["floor"]
        }));
        let (first, second, names) = (id("urn:r:1"), id("urn:r:2"), types(&["Room", "Hall"]));
        pretty_assertions::assert_eq!(
            narrowed_to_entities(&whole, &[&first, &second], &names.iter().collect::<Vec<_>>()),
            block(&json!({
                "entities": [{"type": ["Room", "Hall"], "id": "urn:r:1"}, {"type": ["Room", "Hall"], "id": "urn:r:2"}],
                "propertyNames": ["temperature"],
                "relationshipNames": ["floor"]
            }))
        );
    }

    /// Clause 5.2.8: an `id` takes precedence over an `idPattern` beside it, and
    /// an entry with neither names every entity of its type.
    #[test]
    fn a_type_is_registered_whole_or_by_the_identifiers_of_its_entries() {
        let blocks = [
            block(&json!({"entities": [{"type": "Room", "id": "urn:r:1", "idPattern": "^urn:r:"}, {"type": "Floor"}]})),
            block(&json!({"entities": [{"type": "Room", "idPattern": "^urn:a:"}]})),
        ];
        let identifiers = |entity_type: &str| {
            registered_identifiers(&blocks, &entity_type.parse().expect("a type")).map(|registered| {
                let ids: Vec<String> = registered.ids.iter().map(ToString::to_string).collect();
                let patterns: Vec<String> = registered.patterns.iter().map(ToString::to_string).collect();
                (ids, patterns)
            })
        };
        pretty_assertions::assert_eq!(identifiers("Room"), Some((vec!["urn:r:1".to_owned()], vec!["^urn:a:".to_owned()])));
        pretty_assertions::assert_eq!(identifiers("Floor"), None);
        pretty_assertions::assert_eq!(identifiers("Hall"), Some((Vec::new(), Vec::new())));
        let every = block(&json!({"propertyNames": ["temperature"]}));
        assert!(registered_identifiers([&every], &"Hall".parse().expect("a type")).is_none());
    }
}
