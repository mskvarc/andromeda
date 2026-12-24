use crate::merged_aggregation::held_versions::{StagedRoles, StagedRow, moments_held, set_apart, take_out, versions_held};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, instance_identity::InstanceIdentity, time_prop::TimeProp};
use andromeda_ngsi_ld_query::dataset_selector::DatasetFilter;
use andromeda_postgresql_seaquery::assert_statement_snapshot;
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};
use andromeda_temporal::merged_instances::held_instance::InstanceRole;
use chrono::{DateTime, Utc};
use pretty_assertions::assert_eq;
use sea_query::Expr;
use std::collections::HashMap;
use uuid::Uuid;

fn vehicle() -> Identifier {
    "urn:ngsi-ld:Vehicle:1".parse().expect("a valid identifier")
}

fn at(hour: u32) -> DateTime<Utc> {
    format!("2030-01-01T{hour:02}:00:00Z").parse().expect("an instant")
}

/// An identity is looked for in the column its form is stored in, and what
/// orders the versions of an instance is all that is read of a row.
#[test]
fn a_version_is_read_by_what_orders_it() {
    let verbatim = InstanceIdentity::from_identifier("urn:i:x".parse().expect("an identifier"));
    let both = vec![InstanceIdentity::Generated(Uuid::from_u128(7)), verbatim];
    assert_statement_snapshot!("held-versions-a-version-is-read-by-what-orders-it", versions_held(&vehicle(), both));
}

fn attribute(term: &str) -> AttributeName {
    format!("https://example.com/{term}").parse().expect("an Attribute")
}

/// The dictionary holds `speed` under key 7 and `brand` under key 8.
fn keys() -> ResolvedNames<AttributeName> {
    ResolvedNames::from_pairs([(attribute("speed"), AttributeNameKey::from(7)), (attribute("brand"), AttributeNameKey::from(8))])
}

/// A row that carries an earlier dating property is of another moment, so a
/// bulk write that shares its `modifiedAt` with an answered instance is not
/// read for it. Nor is the row of another Attribute that shares its instant, as
/// a holder that reports its Attributes together gives every one.
#[test]
fn a_moment_is_looked_for_among_its_attribute_on_the_property_that_dates_it() {
    let dated = HashMap::from([
        (attribute("speed"), [(TimeProp::Observed, at(8))].into()),
        (attribute("brand"), [(TimeProp::Modified, at(9))].into()),
    ]);
    assert_statement_snapshot!(
        "held-versions-a-moment-is-looked-for-among-its-attribute-on-the-property-that-dates-it",
        moments_held(&vehicle(), &dated, &keys()).expect("two moments to look for")
    );
}

/// An Attribute the dictionary holds no name of has no row, and a read without a
/// condition would be of the whole history.
#[test]
fn nothing_is_read_for_an_attribute_held_nowhere() {
    let dated = HashMap::from([(attribute("fuel"), [(TimeProp::Observed, at(8))].into())]);
    assert!(moments_held(&vehicle(), &dated, &keys()).is_none());
    assert!(moments_held(&vehicle(), &HashMap::new(), &keys()).is_none());
}

/// The row `ordinal` of the write `write`.
fn row(write: u128, ordinal: i32) -> StagedRow {
    StagedRow {
        recorded_at: at(8),
        write_id: Uuid::from_u128(write),
        write_ordinal: ordinal,
    }
}

/// A row is named by its write, its place in it and its write clock, whether it is
/// taken out or given another write.
#[test]
fn the_rows_displaced_are_taken_out_by_name() {
    assert_statement_snapshot!("held-versions-the-rows-displaced-are-taken-out-by-name", take_out(&[row(1, 0), row(2, 5)]));
    assert_statement_snapshot!("held-versions-the-rows-left-out-are-set-apart-by-name", set_apart(&[row(1, 0)], Expr::val(7)));
}

/// Clause 5.7.4.4 keeps the instances of the named datasets of the merged entity,
/// so a row of another one is read for the version it holds.
#[test]
fn a_row_of_another_dataset_is_none_the_aggregate_is_of() {
    let named: Identifier = "urn:ngsi-ld:Dataset:a".parse().expect("an identifier");
    let default_instance = DatasetFilter::from_selectors(&["@none".parse().expect("a dataset selector")]);
    let roles = |datasets| StagedRoles {
        apart: Uuid::from_u128(2),
        datasets,
    };
    assert_eq!(roles(&default_instance).of(row(1, 0), None), InstanceRole::Aggregated);
    assert_eq!(roles(&default_instance).of(row(1, 0), Some(&named)), InstanceRole::OfAnotherDataset);
    assert_eq!(roles(&DatasetFilter::Unfiltered).of(row(1, 0), Some(&named)), InstanceRole::Aggregated);
    for dataset_id in [None, Some(&named)] {
        assert_eq!(roles(&default_instance).of(row(2, 0), dataset_id), InstanceRole::KeyAlone);
    }
}
