//! A distinct count tells values of different data types apart however alike they read.

use andromeda_test_suite::{
    broker,
    counted_values::{CountedValues, expect_counts},
    namespace::Namespace,
};
use googletest::prelude::*;

/// Pins: Retrieve as `aggregatedValues` distinctCount and totalCount answers 2 of 2 for the number 5 beside the String 5,
/// true beside the String true, an array beside the String of its JSON, a Date beside the String of its spelling, a
/// Relationship beside a String of its target, one text in two languages and one Point with and without a bbox, and 1 of
/// 2 for the number 5 beside a JSON literal of it and for a String beside a JSON literal of it
/// Clause: Tables 4.5.19.1-1 to 4.5.19.1-3, 5.7.3.4
/// Recorded: Tables 4.5.19.1-1 to 4.5.19.1-3 count the distinct values and do not say when two values are one; Andromeda
/// tells them apart by data type, by the language of a string and by the members of a geometry, and a JSON literal is the
/// JSON it holds
#[gtest]
#[tokio::test]
async fn o_tmp_agg_9069_a_distinct_count_tells_values_of_different_data_types_apart() -> Result<()> {
    expect_counts(
        &broker::front()?,
        &Namespace::fresh(),
        &[
            CountedValues {
                name: "number",
                instances: &[r#"{"type": "Property", "value": 5}"#, r#"{"type": "Property", "value": "5"}"#],
                distinct: 2,
            },
            CountedValues {
                name: "boolean",
                instances: &[r#"{"type": "Property", "value": true}"#, r#"{"type": "Property", "value": "true"}"#],
                distinct: 2,
            },
            CountedValues {
                name: "array",
                instances: &[
                    r#"{"type": "Property", "value": {"@type": "@json", "@value": [1, 2]}}"#,
                    r#"{"type": "Property", "value": "[1, 2]"}"#,
                ],
                distinct: 2,
            },
            CountedValues {
                name: "date",
                instances: &[
                    r#"{"type": "Property", "value": {"@type": "Date", "@value": "2026-01-01"}}"#,
                    r#"{"type": "Property", "value": "2026-01-01"}"#,
                ],
                distinct: 2,
            },
            CountedValues {
                name: "target",
                instances: &[
                    r#"{"type": "Relationship", "object": "urn:ngsi-ld:Room:1"}"#,
                    r#"{"type": "Property", "value": "urn:ngsi-ld:Room:1"}"#,
                ],
                distinct: 2,
            },
            CountedValues {
                name: "language",
                instances: &[
                    r#"{"type": "Property", "value": {"@value": "chat", "@language": "en"}}"#,
                    r#"{"type": "Property", "value": {"@value": "chat", "@language": "fr"}}"#,
                ],
                distinct: 2,
            },
            CountedValues {
                name: "point",
                instances: &[
                    r#"{"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]}}"#,
                    r#"{"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2], "bbox": [1, 2, 1, 2]}}"#,
                ],
                distinct: 2,
            },
            CountedValues {
                name: "literalNumber",
                instances: &[
                    r#"{"type": "Property", "value": 5}"#,
                    r#"{"type": "Property", "value": {"@type": "@json", "@value": 5}}"#,
                ],
                distinct: 1,
            },
            CountedValues {
                name: "literalString",
                instances: &[
                    r#"{"type": "Property", "value": "a"}"#,
                    r#"{"type": "Property", "value": {"@type": "@json", "@value": "a"}}"#,
                ],
                distinct: 1,
            },
        ],
    )
    .await
}
