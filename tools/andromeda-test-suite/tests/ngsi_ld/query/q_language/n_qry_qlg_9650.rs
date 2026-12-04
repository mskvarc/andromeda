//! A JSON literal number is queried as the number it holds.

use andromeda_test_suite::{broker, identity_matcher::has_id, namespace::Namespace, outcome::Done, value::json_literal};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType, Value},
    query::q,
};

/// Pins: over a Gauge whose `level` is the JSON literal 5 and one whose `level` is the JSON literal 2, Query Entities
/// with q level==5 and with q level>3 answer the first Gauge alone
/// Clause: 4.9, 4.5.2, 5.7.2
///
/// The target value data type of a JSON literal is the type of the JSON it holds, so the literal 5 is the Number 5.
#[gtest]
#[tokio::test]
async fn n_qry_qlg_9650_a_json_literal_number_is_queried_as_the_number_it_holds() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let gauge_type = namespace.entity_type("Gauge")?;
    let five_id = namespace.urn("Gauge", "five")?;
    let two_id = namespace.urn("Gauge", "two")?;
    for (id, level) in [(&five_id, 5), (&two_id, 2)] {
        let gauge = Entity::builder()
            .id(id.clone())
            .entity_type(gauge_type.clone())
            .property("level", json_literal(Value::from(level)))
            .build()?;
        broker.entities().create(&gauge).send().await?.done()?;
    }
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let equal = json.entities().query().entity_type(&gauge_type).q(q::attr("level").eq(5)).send().await?;
    expect_that!(equal.items(), elements_are![has_id(&five_id)]);
    let greater = json.entities().query().entity_type(&gauge_type).q(q::attr("level").gt(3)).send().await?;
    expect_that!(greater.items(), elements_are![has_id(&five_id)]);
    Ok(())
}
