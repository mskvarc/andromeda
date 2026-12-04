//! A JSON literal number is queried in a temporal evolution as the number it holds.

use andromeda_test_suite::{
    broker,
    identity_matcher::has_id,
    namespace::Namespace,
    outcome::{Done, Upserted},
    value::json_literal,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{DateTime, Entity, NgsiLdMediaType, Property, Value, evolution::TemporalEntity},
    query::{q, temporal_query},
};

/// Pins: over a Gauge whose `level` was observed as the JSON literal 5 through Create or Update Temporal Evolution, one
/// whose `level` was observed as the JSON literal 5 through Create Entity, and one whose `level` was observed as the JSON
/// literal 2 through Create or Update Temporal Evolution, Query Temporal Evolution of Entities after
/// 2023-12-31T00:00:00Z with q level==5 and with q level>3 answers the first two Gauges alone
/// Clause: 4.9, 4.5.2, 5.7.4.4
///
/// The target value data type of a JSON literal is the type of the JSON it holds, so the instance recording the
/// literal 5 holds the Number 5.
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9650_a_json_literal_number_is_queried_in_a_temporal_evolution_as_the_number_it_holds() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let gauge_type = namespace.entity_type("Gauge")?;
    let temporal_id = namespace.urn("Gauge", "temporal")?;
    let core_id = namespace.urn("Gauge", "core")?;
    let two_id = namespace.urn("Gauge", "two")?;
    let observed = "2024-01-01T00:00:00Z".parse::<DateTime>()?;
    for (id, level) in [(&temporal_id, 5), (&two_id, 2)] {
        let evolution = TemporalEntity::builder()
            .id(id.clone())
            .entity_type(gauge_type.clone())
            .property("level", Property::builder(json_literal(Value::from(level))).observed_at(observed))
            .build()?;
        broker.temporal().create_or_update(&evolution).send().await?.created()?;
    }
    let core = Entity::builder()
        .id(core_id.clone())
        .entity_type(gauge_type.clone())
        .property("level", Property::builder(json_literal(Value::from(5))).observed_at(observed))
        .build()?;
    broker.entities().create(&core).send().await?.done()?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    for term in [q::attr("level").eq(5), q::attr("level").gt(3)] {
        let page = json
            .temporal()
            .query(temporal_query::after("2023-12-31T00:00:00Z".parse()?))
            .entity_type(&gauge_type)
            .q(term)
            .send()
            .await?;
        expect_that!(page.items(), unordered_elements_are![has_id(&temporal_id), has_id(&core_id)]);
    }
    Ok(())
}
