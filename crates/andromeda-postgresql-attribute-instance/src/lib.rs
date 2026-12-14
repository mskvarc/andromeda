//! The stored form of one NGSI-LD attribute instance, shared by current state
//! and history.
//!
//! An instance is stored as its members (its attribute name key, `datasetId`,
//! family, value in exactly one typed column or field, `valueType`,
//! `objectType`, `unitCode`, `observedAt`, `expiresAt` and seals) and its
//! sub-attributes (clause 4.5.2) as `sub_attribute` elements in pre-order. This
//! crate owns those members, the element and the composite it travels as, the
//! dictionary keys every name is held as and their minting and lookup, and the
//! flattening and assembly of one instance and its tree, and the equality keys
//! of that tree. Where an instance sits (a current-state row, a
//! history row, a queue record) and the statements that write and read it
//! belong to the stores that hold it.

/// Assembling one stored instance and its sub-attribute tree.
pub mod assemble;
/// The equality keys of the values one sub-attribute element holds.
mod element_keys;
/// Flattening one instance and its sub-attribute tree.
pub mod flatten;
/// The dictionary keys stored instances hold names as.
pub mod name_keys;
/// Minting the keys a write flattens with, and reading back the names a read
/// assembles with.
pub mod name_resolution;
/// A stored value split into the one place its value kind is held in.
pub mod placed_value;
/// The family value an instance's stored columns hold.
mod stored_family;
/// A JSON piece held as its codec wrote it.
pub mod stored_json;
/// The members of one stored instance and their reading back.
pub mod stored_members;
/// The value of the number column.
pub mod stored_number;
/// A data-integrity seal as an element stores it.
pub mod stored_proof;
/// The family value of a stored data-integrity seal.
mod stored_seal;
/// The value of one instance, by the column that holds it.
pub mod stored_value;
/// The value fields of one stored instance.
mod stored_value_fields;
/// One sub-attribute element and the composite it travels as.
pub mod sub_attribute;
/// The equality keys of one instance's sub-attribute tree.
pub mod sub_attribute_keys;

#[cfg(test)]
andromeda_architecture_checks::forbid_sql!();

#[cfg(test)]
andromeda_architecture_checks::dependency_boundary! {
    allow_workspace_dependencies: [
        "andromeda-json-literal",
        "andromeda-ngsi-ld-entity",
        "andromeda-ngsi-ld-geometry",
        "andromeda-ngsi-ld-lexicon",
        "andromeda-ngsi-ld-model",
        "andromeda-ngsi-ld-number",
        "andromeda-ngsi-ld-vocabulary",
        "andromeda-postgresql-encoding",
        "andromeda-postgresql-json",
        "andromeda-postgresql-name-dictionary",
        "andromeda-postgresql-stored-values",
    ],
    allow_workspace_dev_dependencies: [],
    allow_production_dependencies: ["sqlx"],
}
