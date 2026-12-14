//! The `current_attributes` rows an Entity's attributes are stored as.
//!
//! One row holds one top-level attribute instance at the clause 4.5.5 grain of
//! Entity, attribute name and `datasetId`, its value in exactly one typed
//! column, and its sub-attributes (clause 4.5.2) as one array of
//! `sub_attribute` elements. The rows are the only copy of an Entity's
//! attributes: flattening a committed state and assembling its rows give back
//! the same state.

/// Assembling an Entity's attributes from its rows.
pub mod assemble;
/// Flattening an Entity's attributes into rows.
pub mod flatten;
/// Which row holds the instance the location row hoists, and where it holds
/// its written geometry.
pub mod hoisted_grain;
#[cfg(test)]
mod kind_agreement_tests;
/// The ordinal a statement stores for a staged placement.
pub(crate) mod placed_ordinal;
/// Where an update puts the rows it writes or moves.
pub mod placement;
#[cfg(test)]
mod placement_model_tests;
/// Reading an Entity's rows back.
pub mod read;
#[cfg(test)]
pub(crate) mod round_trip_tests;
/// One row.
pub mod row;
/// What a write does to an Entity's rows.
pub mod row_edit;
/// The grains an update moves or removes.
pub mod staged_grains;
/// The grains an update removes, as one key set per Entity and attribute.
pub mod staged_removals;
/// The bind vectors the rows of many Entities travel in.
pub mod staged_rows;
/// The `instances` staging every statement writing rows reads them from.
pub mod staging;
#[cfg(test)]
mod sub_attribute_key_parity_tests;
/// Writing again the sub-attribute equality keys of the rows a migration
/// listed.
pub mod sub_attribute_rekey;
/// The two columns a row holds its String field in, and the two its URI field.
pub mod text_columns;
/// The statements that write an Entity's rows beside its Entity row.
pub(crate) mod write;
