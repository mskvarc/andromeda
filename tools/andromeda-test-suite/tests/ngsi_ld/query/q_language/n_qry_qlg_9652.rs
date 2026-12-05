//! A time value object inside a JSON literal is no time value.

use andromeda_test_suite::{
    broker,
    identity_matcher::has_id,
    namespace::Namespace,
    outcome::Done,
    value::{json_literal, object},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{CoreDatatype, DateTime, Entity, NgsiLdMediaType, TypedValue, Value},
    query::q,
};

/// Pins: over a Clock whose `seen` is the JSON literal holding `{"@type": "https://uri.etsi.org/ngsi-ld/DateTime",
/// "@value": "2024-01-15T12:00:00Z"}` and one whose `seen` is that `DateTime` value itself, Query Entities with q
/// seen==2024-01-15T12:00:00Z and with q seen>2024-01-01T00:00:00Z answer the second Clock alone, and with q
/// seen!=2024-01-15T12:00:00Z the first alone
/// Clause: 4.9, 4.5.24.2, 5.5.7, 4.6.3; JSON-LD 1.1 section 4.2.2, expansion algorithm step 13.6
///
/// The JSON a literal holds is not available for JSON-LD interpretation, so the object inside it is an object, of
/// another data type than a `DateTime` operand.
#[gtest]
#[tokio::test]
async fn n_qry_qlg_9652_a_time_value_object_inside_a_json_literal_is_no_time_value() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let clock_type = namespace.entity_type("Clock")?;
    let literal_id = namespace.urn("Clock", "literal")?;
    let plain_id = namespace.urn("Clock", "plain")?;
    let instant = "2024-01-15T12:00:00Z";
    let inside = json_literal(object([
        ("@type", Value::from("https://uri.etsi.org/ngsi-ld/DateTime")),
        ("@value", Value::from(instant)),
    ]));
    let outside = Value::Typed(TypedValue::try_new(CoreDatatype::DateTime, instant)?);
    for (id, seen) in [(&literal_id, inside), (&plain_id, outside)] {
        let clock = Entity::builder()
            .id(id.clone())
            .entity_type(clock_type.clone())
            .property("seen", seen)
            .build()?;
        broker.entities().create(&clock).send().await?.done()?;
    }
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let at = instant.parse::<DateTime>()?;
    let equal = json.entities().query().entity_type(&clock_type).q(q::attr("seen").eq(at)).send().await?;
    expect_that!(equal.items(), elements_are![has_id(&plain_id)]);
    let after = "2024-01-01T00:00:00Z".parse::<DateTime>()?;
    let later = json.entities().query().entity_type(&clock_type).q(q::attr("seen").gt(after)).send().await?;
    expect_that!(later.items(), elements_are![has_id(&plain_id)]);
    let unequal = json.entities().query().entity_type(&clock_type).q(q::attr("seen").ne(at)).send().await?;
    expect_that!(unequal.items(), elements_are![has_id(&literal_id)]);
    Ok(())
}
