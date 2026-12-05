//! A pattern count reads a `languageMap` written into an Attribute that held only Strings.

use andromeda_test_suite::{
    broker::{self, BrokerClient},
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{AttributeName, Entity, EntityFragment, EntityTypeName, LanguageMap, LanguageProperty, NgsiLdMediaType, Value},
    query::q,
};

/// The total Query Entities answers over the Gauges of `gauge_type` with q `label~="^north.*"|label~="^east.*"`, limit
/// 1, offset 10 and count true.
async fn counted(broker: &BrokerClient, gauge_type: &EntityTypeName, label: &AttributeName) -> Result<Option<u64>> {
    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .entity_type(gauge_type)
        .q(q::attr(label).matches("\"^north.*\"").or(q::attr(label).matches("\"^east.*\"")))
        .limit(1)
        .offset(10)
        .count(ResultsCount::Include)
        .send()
        .await?;
    Ok(page.total())
}

/// Pins: over three Gauges whose `label` is the String "north gate", "south gate" and "yard", Query Entities with q
/// label~="^north.*"|label~="^east.*", limit 1, offset 10 and count true answers the total 1; after Update Attributes
/// sets the third Gauge's `label` to a `LanguageProperty` whose `languageMap` holds "north yard" under "en" it answers 2,
/// and after Update Attributes sets the first Gauge's `label` to "west gate" it answers 1
/// Clause: 4.5.18, 4.9, 5.6.2, 5.7.2, 6.3.13
///
/// With no target language, clause 4.9 defines the target value of a `LanguageProperty` as "a value from any of
/// the key-value pairs held within the languageMap", so "north yard" matches `^north.*`. The offset passes every match, so
/// the page is empty and the total is counted over the whole selection rather than read off the page's rows.
#[gtest]
#[tokio::test]
async fn n_qry_qlg_9676_a_pattern_count_reads_a_language_map_written_into_an_attribute_that_held_only_strings() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let gauge_type = namespace.entity_type("Gauge")?;
    let label = namespace.attribute("label")?;
    let first_id = namespace.urn("Gauge", "first")?;
    let second_id = namespace.urn("Gauge", "second")?;
    let third_id = namespace.urn("Gauge", "third")?;
    for (id, value) in [(&first_id, "north gate"), (&second_id, "south gate"), (&third_id, "yard")] {
        let gauge = Entity::builder()
            .id(id.clone())
            .entity_type(gauge_type.clone())
            .property(label.clone(), Value::from(value))
            .build()?;
        broker.entities().create(&gauge).send().await?.done()?;
    }
    expect_that!(counted(&broker, &gauge_type, &label).await?, some(eq(1)));
    let mapped = EntityFragment::builder()
        .language_property(label.clone(), LanguageProperty::builder(LanguageMap::try_from_pairs([("en", "north yard")])?))
        .build()?;
    broker.entities().update_attributes(&third_id, &mapped).send().await?.done()?;
    expect_that!(counted(&broker, &gauge_type, &label).await?, some(eq(2)));
    let west = EntityFragment::builder().property(label.clone(), Value::from("west gate")).build()?;
    broker.entities().update_attributes(&first_id, &west).send().await?.done()?;
    expect_that!(counted(&broker, &gauge_type, &label).await?, some(eq(1)));
    Ok(())
}
