//! A JSON null literal is a value of its own to a distinct count.

use andromeda_test_suite::{
    broker,
    counted_values::{CountedValues, expect_counts},
    namespace::Namespace,
};
use googletest::prelude::*;

/// Pins: Retrieve as `aggregatedValues` distinctCount and totalCount of a Property whose values are JSON literals answers 1
/// of 1 for a null, 2 of 3 for two nulls beside the number 5, 2 of 2 for a null beside the String null, for a null beside
/// an array holding one and for an object with a null member beside an empty one, and 1 of 2 for an array of one null
/// observed twice
/// Clause: 4.5.0, Table 4.5.19.1-1, 5.7.3.4
#[gtest]
#[tokio::test]
async fn n_tmp_agg_9068_a_json_null_literal_is_a_value_of_its_own_to_a_distinct_count() -> Result<()> {
    expect_counts(
        &broker::front()?,
        &Namespace::fresh(),
        &[
            CountedValues {
                name: "alone",
                instances: &[r#"{"type": "Property", "value": {"@type": "@json", "@value": null}}"#],
                distinct: 1,
            },
            CountedValues {
                name: "besideNumber",
                instances: &[
                    r#"{"type": "Property", "value": {"@type": "@json", "@value": null}}"#,
                    r#"{"type": "Property", "value": {"@type": "@json", "@value": null}}"#,
                    r#"{"type": "Property", "value": 5}"#,
                ],
                distinct: 2,
            },
            CountedValues {
                name: "besideString",
                instances: &[
                    r#"{"type": "Property", "value": {"@type": "@json", "@value": null}}"#,
                    r#"{"type": "Property", "value": "null"}"#,
                ],
                distinct: 2,
            },
            CountedValues {
                name: "besideArray",
                instances: &[
                    r#"{"type": "Property", "value": {"@type": "@json", "@value": null}}"#,
                    r#"{"type": "Property", "value": {"@type": "@json", "@value": [null]}}"#,
                ],
                distinct: 2,
            },
            CountedValues {
                name: "insideObject",
                instances: &[
                    r#"{"type": "Property", "value": {"@type": "@json", "@value": {"a": null}}}"#,
                    r#"{"type": "Property", "value": {"@type": "@json", "@value": {}}}"#,
                ],
                distinct: 2,
            },
            CountedValues {
                name: "insideArray",
                instances: &[
                    r#"{"type": "Property", "value": {"@type": "@json", "@value": [null]}}"#,
                    r#"{"type": "Property", "value": {"@type": "@json", "@value": [null]}}"#,
                ],
                distinct: 1,
            },
        ],
    )
    .await
}
