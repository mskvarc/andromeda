//! The Core Strings are answered bare where the @context aliases the @value keyword.

use andromeda_test_suite::{
    broker,
    core_string_reads::{CoreString, CoreStringProbes, NOTE, SCOPES, Spelling, expect_core_string, point_object},
    json_literal_contexts::{Route, Terms, reader},
    namespace::Namespace,
};
use googletest::prelude::*;
use sonic_rs::json;

/// Pins: an Entity created with the `unitCode` `CEL` on a Property, `MTR` on a `GeoProperty` and `CEL` on a
/// `ListProperty`, the `scope` `["/Madrid", "/Fleet"]`, a Property holding `"plain"` and a `GeoProperty` whose value is
/// the clause 4.7.2 string of a Point, and an Entity whose Property carries an `ngsildproof` sealing it, read in every
/// representation that holds each, answer 200 with each String bare, the geometry as the object the string encodes and
/// the Property value as the value object `{"val": "plain"}`, under a stored @context setting `"@language": "fr"` and
/// aliasing `@value` as `val`, that the walk decides alone, that adds an `@index` term and that adds an `@nest` term
/// Clause: 4.5.2.2, 4.6.4, 4.7.2, 5.5.7, Table 5.2.4-1, Table 5.2.5-1, JSON-LD 1.1 section 4.1.6, JSON-LD 1.1 API
/// section 6.3.2
/// Recorded: `unitCode`, `scope` and `entityIdSealed` are Strings (Tables 5.2.4-1 and 5.2.5-1, clause 4.5.2.2), which
/// Andromeda answers as JSON strings under every @context, so no alias of `@value` reaches them. A Property value is
/// data, whose value object is written under the alias the @context gives `@value` (JSON-LD 1.1 section 4.1.6).
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9605_the_core_strings_are_answered_bare_where_the_context_aliases_the_value_keyword() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let probes = CoreStringProbes::create(&broker, &namespace, 0, Spelling::Bare).await?;
    let (probe, names) = (&probes.probe, &probes.names);
    for route in [Route::Walk, Route::Index, Route::Nest] {
        let client = reader(&broker, &namespace, route, Terms::LanguageValueAlias).await?;
        let label = format!("{route:?}");
        for (string, code) in names.unit_codes() {
            expect_core_string(&client, probe, string, &json!(code), &label).await?;
        }
        expect_core_string(&client, probe, CoreString::Scope, &json!(SCOPES), &label).await?;
        let seal = CoreString::Seal(&probes.seal);
        expect_core_string(&client, &probes.sealed, seal, &json!(probes.sealed.id.as_str()), &label).await?;
        expect_core_string(&client, probe, CoreString::GeoValue(&names.footprint), &point_object(), &label).await?;
        expect_core_string(&client, probe, CoreString::Value(&names.note), &json!({"val": NOTE}), &label).await?;
    }
    Ok(())
}
