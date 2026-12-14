//! Create or Update Temporal Evolution drops an attribute whose name the request's @context maps to null.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    evolution_matcher::{has_evolution, lacks_evolution},
    namespace::Namespace,
    nth::nth,
    null_mapped_names::{DROPPED_NAMES, NullMappingClients},
    outcome::Upserted,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{NgsiLdMediaType, Property, evolution::TemporalEntity},
};

/// Pins: Create or Update Temporal Evolution under a body @context mapping dropped to null, with an instance of
/// dropped 1 and one of kept 2, answers 201, and Retrieve Temporal Evolution answers kept 2 and no attribute dropped
/// Clause: 5.6.11.4, 5.5.7, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm step 13.3)
#[gtest]
#[tokio::test]
async fn o_tmp_ups_9551_create_or_update_temporal_drops_an_attribute_the_context_maps_to_null() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let clients = NullMappingClients::of(&broker).await?;
    let probe_id = namespace.urn("Probe", "temporal")?;
    let evolution = TemporalEntity::builder()
        .id(probe_id.clone())
        .entity_type(namespace.entity_type("Probe")?)
        .property("dropped", Property::builder(1).observed_at("2026-01-01T00:00:00Z".parse()?))
        .property("kept", Property::builder(2).observed_at("2026-01-01T00:00:00Z".parse()?))
        .build()?;
    clients.writer.temporal().create_or_update(&evolution).send().await?.created()?;
    let retrieved = clients
        .linked
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .retrieve(&probe_id)
        .send()
        .await?;
    expect_that!(retrieved.body(), has_evolution("kept", nth(0, property().value(2))));
    for name in DROPPED_NAMES {
        expect_that!(retrieved.body(), lacks_evolution(name), "{name}");
    }
    Ok(())
}
