//! The rows of a branch whose sub-attribute equality keys the broker writes
//! again once, which a migration lists when the reading of a JSON literal it
//! keys changes.

use sea_query::Iden;

/// The `sub_attribute_rekeys` table - the `current_attributes` rows, by grain,
/// whose `sub_eq_keys` the broker has yet to write again.
#[derive(Iden, Clone, Copy)]
pub enum SubAttributeRekeys {
    /// Table name: `sub_attribute_rekeys`
    Table,
    /// The listed row's Entity key
    EntityKey,
    /// The listed row's `attribute_names` key
    AttributeNameKey,
    /// The listed row's `datasetId` grain, the empty string for the default
    /// instance
    DatasetKey,
}
