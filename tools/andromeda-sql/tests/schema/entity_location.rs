//! The location row of an Entity, `entity_location`, and its indexes.
//!
//! A move of a located Entity rewrites this row alone, so its indexes are the
//! primary key, the spatial index over the hoisted `location` and the B-tree
//! the spatial index catch-up reads by `written_xid`, and its columns are laid
//! out so a move's new version shares the key as a prefix and the type keys as
//! a suffix with the old one.

use crate::repository::{PinError, constraint_definition, index_definition, schema};
use andromeda_sql::declared_schema::{column::DeclaredColumn, index::DeclaredIndex};
use pretty_assertions::assert_eq;

/// The relation the tests describe.
const TABLE: &str = "entity_location";

#[test]
fn the_unchanging_columns_lead_and_close_the_row() -> Result<(), PinError> {
    let schema = schema()?;
    let columns: Vec<&str> = schema
        .columns()
        .iter()
        .filter(|column| column.relation() == TABLE)
        .map(DeclaredColumn::name)
        .collect();
    assert_eq!(
        columns,
        [
            "entity_key",
            "location_expires_at",
            "written_xid",
            "location",
            "location_reach",
            "location_written",
            "entity_type_name_keys",
        ]
    );
    Ok(())
}

/// A move changes the indexed `location` and `written_xid`, so its update is
/// never heap-only and adds one entry to each of the row's three indexes: the
/// primary key, the spatial index and the B-tree on `written_xid`, and to no
/// other.
#[test]
fn a_move_adds_an_entry_to_the_primary_key_the_spatial_index_and_the_written_transaction_index_alone() -> Result<(), PinError> {
    let schema = schema()?;
    assert_eq!(constraint_definition(&schema, "pk_entity_location")?, "primary key (entity_key)");
    let indexes: Vec<&str> = schema
        .indexes()
        .iter()
        .filter(|index| index.table() == TABLE)
        .map(DeclaredIndex::name)
        .collect();
    assert_eq!(indexes, ["idx_entity_location_location", "idx_entity_location_written_xid"]);
    assert_eq!(
        index_definition(&schema, "idx_entity_location_location")?,
        "on entity_location using gist (coalesce(location_reach, location)) where location is not null"
    );
    assert_eq!(
        index_definition(&schema, "idx_entity_location_written_xid")?,
        "on entity_location (written_xid)"
    );
    Ok(())
}
