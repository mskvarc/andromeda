//! A distinct count tells a value of a datatype of its own from the JSON value it is written as.

use andromeda_test_suite::{
    broker,
    counted_values::{CountedValues, expect_counts},
    namespace::Namespace,
};
use googletest::prelude::*;

/// Pins: Retrieve as `aggregatedValues` distinctCount and totalCount answers 2 of 2 for a String, a number, a Boolean and an
/// array beside the same value of a datatype of its own, for one text of two such datatypes and for an `xsd:duration`
/// beside the String of its text, and 1 for a value typed by its `@type` and by its `valueType`, for an `xsd:string` beside
/// a String, for the number 5 beside an `xsd:integer`, an `xsd:double` and a number of `valueType` `xsd:integer`, for an
/// `xsd:boolean` beside a Boolean and for a Date, a `DateTime` and a Time typed both ways
/// Clause: Tables 4.5.19.1-1 and 4.5.19.1-2, 4.5.2, 5.7.3.4
/// Recorded: the tables count the distinct values and do not say when two values are one; Andromeda takes the datatype for
/// part of the value, as RDF 1.1 Concepts section 3.3 does, one declared by the value or by its `valueType` alike, and a
/// datatype a JSON value has without declaring it for none
#[gtest]
#[tokio::test]
async fn o_tmp_agg_9071_a_distinct_count_tells_a_typed_value_from_the_untyped_one() -> Result<()> {
    expect_counts(
        &broker::front()?,
        &Namespace::fresh(),
        &[
            CountedValues {
                name: "typed",
                instances: &[
                    r#"{"type": "Property", "value": {"@type": "https://example.com/Colour", "@value": "x"}}"#,
                    r#"{"type": "Property", "value": "x"}"#,
                ],
                distinct: 2,
            },
            CountedValues {
                name: "typedApart",
                instances: &[
                    r#"{"type": "Property", "value": {"@type": "https://example.com/Colour", "@value": "x"}}"#,
                    r#"{"type": "Property", "value": {"@type": "https://example.com/Letter", "@value": "x"}}"#,
                ],
                distinct: 2,
            },
            CountedValues {
                name: "declared",
                instances: &[
                    r#"{"type": "Property", "value": "x", "valueType": "https://example.com/Colour"}"#,
                    r#"{"type": "Property", "value": "x"}"#,
                ],
                distinct: 2,
            },
            CountedValues {
                name: "bothWays",
                instances: &[
                    r#"{"type": "Property", "value": {"@type": "https://example.com/Colour", "@value": "x"}}"#,
                    r#"{"type": "Property", "value": "x", "valueType": "https://example.com/Colour"}"#,
                ],
                distinct: 1,
            },
            CountedValues {
                name: "typedNumber",
                instances: &[
                    r#"{"type": "Property", "value": {"@type": "https://example.com/Colour", "@value": 5}}"#,
                    r#"{"type": "Property", "value": 5}"#,
                ],
                distinct: 2,
            },
            CountedValues {
                name: "typedBoolean",
                instances: &[
                    r#"{"type": "Property", "value": {"@type": "https://example.com/Colour", "@value": true}}"#,
                    r#"{"type": "Property", "value": true}"#,
                ],
                distinct: 2,
            },
            CountedValues {
                name: "typedArray",
                instances: &[
                    r#"{"type": "Property", "value": ["x", "y"], "valueType": "https://example.com/Colour"}"#,
                    r#"{"type": "Property", "value": ["x", "y"]}"#,
                ],
                distinct: 2,
            },
            CountedValues {
                name: "duration",
                instances: &[
                    r#"{"type": "Property", "value": {"@type": "http://www.w3.org/2001/XMLSchema#duration", "@value": "PT1H"}}"#,
                    r#"{"type": "Property", "value": "PT1H"}"#,
                ],
                distinct: 2,
            },
            CountedValues {
                name: "string",
                instances: &[
                    r#"{"type": "Property", "value": {"@type": "http://www.w3.org/2001/XMLSchema#string", "@value": "x"}}"#,
                    r#"{"type": "Property", "value": "x", "valueType": "http://www.w3.org/2001/XMLSchema#string"}"#,
                    r#"{"type": "Property", "value": "x"}"#,
                ],
                distinct: 1,
            },
            CountedValues {
                name: "number",
                instances: &[
                    r#"{"type": "Property", "value": {"@type": "http://www.w3.org/2001/XMLSchema#integer", "@value": "5"}}"#,
                    r#"{"type": "Property", "value": {"@type": "http://www.w3.org/2001/XMLSchema#double", "@value": "5"}}"#,
                    r#"{"type": "Property", "value": 5, "valueType": "http://www.w3.org/2001/XMLSchema#integer"}"#,
                    r#"{"type": "Property", "value": 5}"#,
                ],
                distinct: 1,
            },
            CountedValues {
                name: "boolean",
                instances: &[
                    r#"{"type": "Property", "value": {"@type": "http://www.w3.org/2001/XMLSchema#boolean", "@value": "true"}}"#,
                    r#"{"type": "Property", "value": true}"#,
                ],
                distinct: 1,
            },
            CountedValues {
                name: "date",
                instances: &[
                    r#"{"type": "Property", "value": {"@type": "Date", "@value": "2026-01-01"}}"#,
                    r#"{"type": "Property", "value": "2026-01-01", "valueType": "Date"}"#,
                ],
                distinct: 1,
            },
            CountedValues {
                name: "dateTime",
                instances: &[
                    r#"{"type": "Property", "value": {"@type": "DateTime", "@value": "2026-01-01T00:00:00Z"}}"#,
                    r#"{"type": "Property", "value": "2026-01-01T00:00:00.000Z", "valueType": "DateTime"}"#,
                ],
                distinct: 1,
            },
            CountedValues {
                name: "time",
                instances: &[
                    r#"{"type": "Property", "value": {"@type": "Time", "@value": "08:00:00Z"}}"#,
                    r#"{"type": "Property", "value": "08:00:00Z", "valueType": "Time"}"#,
                ],
                distinct: 1,
            },
        ],
    )
    .await
}
