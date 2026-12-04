//! A timestamp, unit code, scope or expiry written under a term that changes its type is refused.

use andromeda_test_suite::{
    broker,
    core_term_alias::{Aliasing, Core, Probes, TERM, Written},
    namespace::Namespace,
};
use googletest::prelude::*;

/// The `observedAt` written under the term.
const OBSERVED: &str = r#""2020-01-01T00:00:00Z""#;

/// The `unitCode` written under the term.
const UNIT: &str = r#""CEL""#;

/// Pins: Create Entity with the `observedAt` of a Property under a term typed `@json`, typed `@id` and with the
/// container `@list`, its `unitCode` under a term typed `@json` and typed `@id`, and the `scope` and the `expiresAt` of
/// the Entity under a term typed `@json`, typed `@id` and with the container `@list`, each under a body @context and
/// under a Link header naming a stored @context, answers 400 `BadRequestData`
/// Clause: 4.8, 4.18, 4.22, 5.2.4, 5.2.5, 5.5.4, 5.5.7, JSON-LD 1.1 API section 5.3.2 (Value Expansion), Expansion Algorithm
/// steps 13.6 and 13.11
///
/// Each of these members holds a plain string (a `DateTime`, a unit code, a scope), and the type mapping or container
/// turns it into a JSON literal, a node reference or a list, none of which is an NGSI-LD value for the member.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9104_a_timestamp_unit_scope_or_expiry_written_under_a_term_that_changes_its_type_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let mut probes = Probes::new(&namespace);
    for (core, members, written) in [
        (Core::ObservedAt, r#""@type": "@json""#, OBSERVED),
        (Core::ObservedAt, r#""@type": "@id""#, OBSERVED),
        (Core::ObservedAt, r#""@container": "@list""#, OBSERVED),
        (Core::UnitCode, r#""@type": "@json""#, UNIT),
        (Core::UnitCode, r#""@type": "@id""#, UNIT),
    ] {
        let writers = Aliasing::of(core, members).writers(&broker).await?;
        let node = format!(r#"{{"type": "Property", "value": 1, "{TERM}": {written}}}"#);
        writers.expect_refused(&mut probes, Written::Attribute(&node)).await?;
    }
    for (core, members, text) in [
        (Core::Scope, r#""@type": "@json""#, r#"["/a/b", "/c"]"#),
        (Core::Scope, r#""@type": "@id""#, r#""/a/b""#),
        (Core::Scope, r#""@container": "@list""#, r#""/a/b""#),
        (Core::ExpiresAt, r#""@type": "@json""#, r#""2030-01-01T00:00:00Z""#),
        (Core::ExpiresAt, r#""@type": "@id""#, r#""2030-01-01T00:00:00Z""#),
        (Core::ExpiresAt, r#""@container": "@list""#, r#""2030-01-01T00:00:00Z""#),
    ] {
        let writers = Aliasing::of(core, members).writers(&broker).await?;
        writers.expect_refused(&mut probes, Written::Member { name: TERM, text }).await?;
    }
    Ok(())
}
