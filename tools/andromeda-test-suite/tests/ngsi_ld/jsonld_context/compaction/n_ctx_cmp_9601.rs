//! The Core Strings are answered bare under a @context with a default direction.

use andromeda_test_suite::{
    broker,
    core_string_reads::{CoreStringProbes, Spelling},
    json_literal_contexts::{Route, Terms, reader},
    namespace::Namespace,
};
use googletest::prelude::*;

/// Pins: an Entity created with the `unitCode` `CEL` on a Property, `MTR` on a `GeoProperty` and `CEL` on a
/// `ListProperty`, the `scope` `["/Madrid", "/Fleet"]`, a Property holding `"plain"` and a `ListProperty` holding
/// `["a", "b"]`, and an Entity whose Property carries an `ngsildproof` sealing it, read with Retrieve Entity and Query
/// Entities in the normalized, concise and `keyValues` representations and with Retrieve and Query Temporal Evolution
/// in the normalized and `temporalValues` representations, each query by GET and by POST, answer 200 with each
/// `unitCode`, the `scope`, the Scopes of the Scope history and the `entityIdSealed` as bare strings, and the Property
/// value and the `valueList` items as value objects, under a stored @context setting `"@direction": "rtl"` that the
/// walk decides alone, that adds an `@index` term and that adds an `@nest` term
/// Clause: 4.5.2.2, 4.5.6, 4.6.4, 4.18, 5.5.7, Table 5.2.4-1, Table 5.2.5-1, JSON-LD 1.1 API section 6.3.2
/// Recorded: JSON-LD 1.1 API section 6.3.2 compacts an untagged string under a term with no type mapping to a value
/// object where a default base direction is in force. Tables 5.2.4-1 and 5.2.5-1 and clause 4.5.2.2 type `scope`,
/// `unitCode` and `entityIdSealed` as Strings, which hold no direction, so Andromeda answers them as JSON strings under
/// every @context. A Property value is data, which keeps the value object that says its string has no direction.
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9601_the_core_strings_are_answered_bare_under_a_default_direction() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let probes = CoreStringProbes::create(&broker, &namespace, 0, Spelling::Bare).await?;
    for route in [Route::Walk, Route::Index, Route::Nest] {
        let client = reader(&broker, &namespace, route, Terms::Direction).await?;
        probes.expect_answered(&client, Spelling::ValueObjects, &format!("{route:?}")).await?;
    }
    Ok(())
}
