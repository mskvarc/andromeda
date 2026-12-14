//! Add Attributes to a Temporal Evolution drops an attribute whose name the request's @context maps to null.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    evolution_matcher::{has_evolution, lacks_evolution},
    namespace::Namespace,
    nth::nth,
    null_mapped_names::{DROPPED_NAMES, NullMappingClients},
    outcome::Upserted,
    problem::answered,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{NgsiLdMediaType, Property, evolution::TemporalEntity},
};

/// Pins: Add Attributes to a Temporal Evolution holding other 0, under a body @context mapping dropped to null, with an
/// instance of dropped 1 and one of kept 2, answers 204, and Retrieve Temporal Evolution answers other 0 and kept 2 and
/// no attribute dropped
/// Clause: 5.6.12.4, 5.5.7, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm step 13.3)
#[gtest]
#[tokio::test]
async fn o_tmp_add_9379_add_attributes_to_a_temporal_evolution_drops_an_attribute_the_context_maps_to_null() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let clients = NullMappingClients::of(&broker).await?;
    let probe_id = namespace.urn("Probe", "temporal-added")?;
    let probe_type = namespace.entity_type("Probe")?;
    let evolution = TemporalEntity::builder()
        .id(probe_id.clone())
        .entity_type(probe_type.clone())
        .property("other", Property::builder(0).observed_at("2026-01-01T00:00:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&evolution).send().await?.created()?;
    let instances = TemporalEntity::builder()
        .id(probe_id.clone())
        .entity_type(probe_type)
        .property("dropped", Property::builder(1).observed_at("2026-01-01T01:00:00Z".parse()?))
        .property("kept", Property::builder(2).observed_at("2026-01-01T01:00:00Z".parse()?))
        .build()?
        .attributes;
    let added = clients.writer.with_responses().temporal().add_attributes(&probe_id, &instances).send().await;
    expect_that!(&added, answered(StatusCode::NO_CONTENT));
    let retrieved = clients
        .linked
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .retrieve(&probe_id)
        .send()
        .await?;
    expect_that!(retrieved.body(), has_evolution("other", nth(0, property().value(0))));
    expect_that!(retrieved.body(), has_evolution("kept", nth(0, property().value(2))));
    for name in DROPPED_NAMES {
        expect_that!(retrieved.body(), lacks_evolution(name), "{name}");
    }
    Ok(())
}
