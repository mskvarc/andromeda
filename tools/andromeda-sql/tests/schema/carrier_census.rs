//! The carrier census: the Entities of each type carrying each attribute
//! name, which a page under a `pick` or an `omit` reads by type and name.
//!
//! The migration fills it from the search rows a branch already holds, and
//! from then on every write of a search row adds its own change. A count the
//! two took differently would drift from the Entities: the broker counts an
//! Entity once per name its instances carry, a `datasetId` instance adding
//! nothing to a name the Entity already carries, under each of its types. So
//! the fill crosses each row's types with the distinct names of its
//! instances, and the page's read finds its rows by type and name.

use crate::repository::{PinError, index_definition, normalized, schema};
use andromeda_sql::declared_schema::parsed_migration::ParsedMigration;

#[test]
fn the_migration_counts_each_name_of_a_search_row_once_under_each_type() -> Result<(), PinError> {
    let schema = schema()?;
    let fill: String = schema
        .migrations()
        .iter()
        .map(ParsedMigration::text)
        .filter(|text| text.contains("insert into entity_type_carrier_census"))
        .map(normalized)
        .collect();
    assert!(!fill.is_empty(), "no migration fills the carrier census");
    for spelling in [
        "cross join lateral unnest(s.entity_type_name_keys) as t (entity_type_name_key)",
        "select distinct unnest(s.attribute_instance_name_keys) as attribute_name_key",
        "group by t.entity_type_name_key, n.attribute_name_key",
    ] {
        assert!(fill.contains(spelling), "the fill does not spell {spelling}: {fill}");
    }
    Ok(())
}

#[test]
fn the_carriers_are_read_by_type_and_name() -> Result<(), PinError> {
    let schema = schema()?;
    let definition = index_definition(&schema, "idx_entity_type_carrier_census_type_attribute")?;
    assert!(
        definition.ends_with("on entity_type_carrier_census (entity_type_name_key, attribute_name_key)"),
        "{definition}"
    );
    Ok(())
}
