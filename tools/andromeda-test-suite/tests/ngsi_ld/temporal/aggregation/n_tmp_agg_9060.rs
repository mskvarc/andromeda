//! A datasetId no instance carries leaves an aggregated evolution its id and type.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    outcome::Upserted,
    projected_rooms::{Lists, hourly, members, room},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{NgsiLdMediaType, evolution::AggregationMethod},
};

/// Pins: max over a Room asked for a `datasetId` none of its instances carries answers 200 with `id` and `type` alone
/// on Retrieve Temporal Evolution and on Query Temporal Evolution of Entities, without a list and under
/// pick=id,type,temperature
/// Clause: 5.7.3.4, 5.7.4.4, 5.7.3.5, 5.7.4.5, 4.5.5
#[gtest]
#[tokio::test]
async fn n_tmp_agg_9060_a_dataset_no_instance_carries_leaves_an_aggregated_evolution_its_id_and_type() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let evolution = room(&room_id, &room_type, 21, 40)?;
    broker.temporal().create_or_update(&evolution).send().await?.created()?;
    let absent = namespace.dataset_id("Dataset", "absent")?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    for lists in [Lists::default(), Lists::picking("id,type,temperature")?] {
        let retrieved = json
            .temporal()
            .retrieve_projected_aggregated(&room_id)
            .selection(hourly(AggregationMethod::Max)?)
            .maybe_pick(lists.pick.clone())
            .dataset_ids([absent.clone()])
            .send()
            .await?;
        expect_that!(members(retrieved.body()), elements_are![eq(&"id"), eq(&"type")], "under {lists:?}");
        let page = json
            .temporal()
            .query_projected_aggregated(hourly(AggregationMethod::Max)?)
            .entity_type(&room_type)
            .maybe_pick(lists.pick.clone())
            .dataset_ids([absent.clone()])
            .send()
            .await?;
        expect_that!(page.items(), len(eq(1)), "under {lists:?}");
        expect_that!(
            members(page.items().first().or_fail()?),
            elements_are![eq(&"id"), eq(&"type")],
            "under {lists:?}"
        );
    }
    Ok(())
}
