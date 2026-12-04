//! A JSON literal array is queried by the elements it holds.

use andromeda_test_suite::{broker, identity_matcher::has_id, namespace::Namespace, outcome::Done, value::json_literal};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType, Value},
    query::q,
};

/// Pins: over a Gauge whose `levels` is the JSON literal `[1, 2]` and one whose `levels` is the JSON literal `[3]`,
/// Query Entities with q levels==1 answers the first Gauge alone, and with q levels>0 answers none
/// Clause: 4.9, 4.5.2, 5.7.2
///
/// The literal holds a JSON array, which clause 4.9 compares by inclusion under `equal` ("Is included in the target
/// value, if the latter is an array") and which no ordering matches.
#[gtest]
#[tokio::test]
async fn n_qry_qlg_9651_a_json_literal_array_is_queried_by_the_elements_it_holds() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let gauge_type = namespace.entity_type("Gauge")?;
    let pair_id = namespace.urn("Gauge", "pair")?;
    let three_id = namespace.urn("Gauge", "three")?;
    for (id, levels) in [(&pair_id, vec![1, 2]), (&three_id, vec![3])] {
        let gauge = Entity::builder()
            .id(id.clone())
            .entity_type(gauge_type.clone())
            .property("levels", json_literal(Value::Array(levels.into_iter().map(Value::from).collect())))
            .build()?;
        broker.entities().create(&gauge).send().await?.done()?;
    }
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let including = json.entities().query().entity_type(&gauge_type).q(q::attr("levels").eq(1)).send().await?;
    expect_that!(including.items(), elements_are![has_id(&pair_id)]);
    let ordered = json.entities().query().entity_type(&gauge_type).q(q::attr("levels").gt(0)).send().await?;
    expect_that!(ordered.items(), is_empty());
    Ok(())
}
