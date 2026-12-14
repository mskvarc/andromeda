//! A declared number recorded in the temporal evolution is served in the canonical spelling of its own datatype.

use andromeda_test_suite::{attribute_matcher::any_attribute, broker, evolution_matcher::has_evolution, namespace::Namespace, outcome::Upserted};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Datatype, NgsiLdMediaType, Property, TypedValue, Value, VocabTerm, evolution::TemporalEntity},
    query::temporal_query,
};

/// The value `text` typed as `datatype`.
fn typed(datatype: &str, text: &str) -> Result<Value> {
    Ok(Value::Typed(TypedValue::try_new(Datatype::from(datatype.parse::<VocabTerm>()?), text)?))
}

/// Pins: Create or Update Temporal Evolution of an Entity recording "0.0000001" typed xsd:decimal beside `valueType`
/// xsd:double and "0.0000001" typed xsd:double beside xsd:decimal, and Retrieve Temporal Evolution of an Entity
/// answers the first as "0.0000001" and the second as "1E-7", each typed as written
/// Clause: 4.5.2, 5.6.11, 5.7.3
#[gtest]
#[tokio::test]
async fn n_tmp_ups_9852_a_recorded_declared_number_is_served_in_the_spelling_of_its_own_datatype() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let (decimal, double) = ("http://www.w3.org/2001/XMLSchema#decimal", "http://www.w3.org/2001/XMLSchema#double");
    let ratio_id = namespace.urn("Ratio", "recorded")?;
    let ratio = TemporalEntity::builder()
        .id(ratio_id.clone())
        .entity_type(namespace.entity_type("Ratio")?)
        .property(
            "plain",
            Property::builder(typed(decimal, "0.0000001")?)
                .value_type(double.parse()?)
                .observed_at("2024-01-02T00:00:00Z".parse()?),
        )
        .property(
            "floating",
            Property::builder(typed(double, "0.0000001")?)
                .value_type(decimal.parse()?)
                .observed_at("2024-01-02T00:00:00Z".parse()?),
        )
        .build()?;
    broker.temporal().create_or_update(&ratio).send().await?.created()?;
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .retrieve(&ratio_id)
        .temporal_q(temporal_query::after("2023-01-01T00:00:00Z".parse()?))
        .send()
        .await?;
    let evolution = retrieved.body();
    expect_that!(
        evolution,
        has_evolution(
            "plain",
            all!(len(eq(1)), contains(any_attribute().value_member_as_written([], typed(decimal, "0.0000001")?)))
        )
    );
    expect_that!(
        evolution,
        has_evolution(
            "floating",
            all!(len(eq(1)), contains(any_attribute().value_member_as_written([], typed(double, "1E-7")?)))
        )
    );
    Ok(())
}
