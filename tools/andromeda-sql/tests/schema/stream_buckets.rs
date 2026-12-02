//! The bucket rule the migration that creates the stream buckets fills them
//! by, tied to the rule the broker grows and reads them by.
//!
//! The migration fills every bucket from the history a branch already holds,
//! and from then on the broker grows them as it records history. A bucket the
//! two placed differently, or a box the two widened differently, would hide a
//! recorded geometry from a geo-query that reads its candidates through the
//! buckets. So the migration spells the broker's own rule: the bucket start
//! of an instant, the step of the write clock a bucket was recorded through,
//! the geometries a bucket grows by and their box, whether they share one
//! box, and the box the bucket keeps exact or widens, each found in the
//! migration's fill as the broker renders it.

use crate::repository::{PinError, schema};
use andromeda_postgresql_seaquery::{
    postgis::reach_or_geometry,
    postgis_envelope::{has_bounding_box, planar_box_of_rows},
    statement_snapshot::statement_snapshot,
};
use andromeda_postgresql_stored_form::stream_bucket::{bucket_box, bucket_start, one_box_of_rows, recorded_through};
use andromeda_sql::declared_schema::parsed_migration::ParsedMigration;
use sea_query::{Alias, Expr, Query, SimpleExpr};

/// `expression` as the broker renders it, in the form [`spelled`] compares:
/// the text of the statement selecting it, which binds no value, after its
/// `select`.
fn rendered(expression: SimpleExpr) -> String {
    let statement = spelled(&statement_snapshot(&Query::select().expr(expression).to_owned()));
    statement.strip_prefix("select").unwrap_or(&statement).to_owned()
}

/// `text` lowercased with its quotes and whitespace removed, which neither
/// side's layout nor identifier quoting changes the meaning of.
fn spelled(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_whitespace() && *character != '"')
        .flat_map(char::to_lowercase)
        .collect()
}

/// `column` of the relation the migration's fill names `relation`.
fn column(relation: &str, column: &str) -> SimpleExpr {
    Expr::col((Alias::new(relation), Alias::new(column)))
}

/// Assert that the fill of the stream buckets spells each of `rules` as the
/// broker renders it.
fn assert_fill_spells(rules: impl IntoIterator<Item = (&'static str, SimpleExpr)>) -> Result<(), PinError> {
    let schema = schema()?;
    let fill: String = schema
        .migrations()
        .iter()
        .map(ParsedMigration::text)
        .filter(|text| text.contains("insert into temporal_stream_buckets"))
        .map(spelled)
        .collect();
    assert!(!fill.is_empty(), "no migration fills the stream buckets");
    for (rule, expression) in rules {
        let spelling = rendered(expression);
        assert!(fill.contains(&spelling), "{rule}: the migration does not spell {spelling}");
    }
    Ok(())
}

#[test]
fn the_migration_fills_the_buckets_by_the_rule_the_broker_grows_them_by() -> Result<(), PinError> {
    assert_fill_spells([
        ("the bucket of an observation", bucket_start(column("h", "observed_at"))),
        ("the step the bucket was recorded through", recorded_through(column("grown", "recorded_at"))),
        (
            "the box kept exact or widened",
            bucket_box(column("grown", "one_box"), column("grown", "extent")),
        ),
    ])
}

/// A bucket whose rows share one box keeps that box exactly, so the fill
/// tests the rows' boxes by the rule the broker's growth tests them by.
#[test]
fn the_migration_keeps_a_bucket_exact_by_the_rule_the_broker_keeps_it_by() -> Result<(), PinError> {
    assert_fill_spells([(
        "whether the rows share one box",
        one_box_of_rows(&reach_or_geometry(column("h", "value_geometry_reach"), [column("h", "value_geometry")])),
    )])
}

/// IETF RFC 7946 section 3.1 lets a geometry hold no coordinates, and an
/// empty one has no box, whose corners would read as `NULL`; section 3.1.1
/// makes altitude optional per position, so one bucket can hold a geometry
/// with altitude beside one without, which `st_collect` gathers only
/// flattened.
#[test]
fn the_migration_boxes_a_bucket_by_its_non_empty_geometries_flattened() -> Result<(), PinError> {
    assert_fill_spells([
        ("the geometries a bucket grows by", has_bounding_box(column("h", "value_geometry"))),
        (
            "the box the bucket grows by",
            planar_box_of_rows(reach_or_geometry(column("h", "value_geometry_reach"), [column("h", "value_geometry")])),
        ),
    ])
}
