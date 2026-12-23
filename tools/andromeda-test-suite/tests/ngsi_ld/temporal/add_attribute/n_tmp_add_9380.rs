//! An instance written again under its instance id is replaced, whatever form the id has.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    evolution_matcher::has_evolution,
    minted_instance_id::minted_instance_id,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{DatasetId, Input, InstanceId, Property, evolution::TemporalEntity},
};

/// Pins: a Room holds the level 1 of 08:00 under an `instanceId`, a URN of the client's own, a URL, or one in the form
/// Andromeda makes up. Add Attributes writes the level 2 of 20:00 under that `instanceId`, then the level 3 of 21:00
/// under it in another `datasetId`. After each write Retrieve Temporal Evolution answers one level, the last one written
/// Clause: 4.5.2.2, 4.5.7, 5.6.12.4
#[gtest]
#[tokio::test]
async fn n_tmp_add_9380_an_instance_written_again_is_replaced_whatever_form_its_id_has() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room_type = namespace.entity_type("Room")?;
    let chosen = [
        namespace.urn_text("instance", 1).parse::<InstanceId>()?,
        format!("https://example.org/{namespace}/instances/1").parse()?,
    ];
    for (number, instance_id) in chosen.into_iter().chain([minted_instance_id(1)?]).enumerate() {
        let room_id = namespace.urn("Room", number)?;
        let holding = |value: i64, observed_at: &str, dataset_id: Option<DatasetId>| -> Result<TemporalEntity<Input>> {
            let level = Property::builder(value).observed_at(observed_at.parse()?).maybe_dataset_id(dataset_id);
            Ok(TemporalEntity::builder()
                .id(room_id.clone())
                .entity_type(room_type.clone())
                .identified("level", instance_id.clone(), level)
                .build()?)
        };
        broker
            .temporal()
            .create_or_update(&holding(1, "2026-11-06T08:00:00Z", None)?)
            .send()
            .await?
            .created()?;
        let versions = [
            (2, "2026-11-06T20:00:00Z", None),
            (3, "2026-11-06T21:00:00Z", Some(namespace.dataset_id("Dataset", "second")?)),
        ];
        for (value, observed_at, dataset_id) in versions {
            let added = holding(value, observed_at, dataset_id.clone())?.attributes;
            broker.temporal().add_attributes(&room_id, &added).send().await?;
            let retrieved = broker.with_accept(Accept::any()).temporal().retrieve(&room_id).send().await?;
            let held = property().value(value).observed_at(observed_at.parse()?).instance_id(&instance_id);
            let held = match dataset_id {
                Some(dataset_id) => held.with_dataset_id(dataset_id),
                None => held,
            };
            expect_that!(
                retrieved.body(),
                has_evolution("level", all!(len(eq(1)), nth(0, held))),
                "{value} under {instance_id}"
            );
        }
    }
    Ok(())
}
