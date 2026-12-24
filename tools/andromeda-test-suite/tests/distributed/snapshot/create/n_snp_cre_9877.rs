//! A Snapshot captures what a hop of q selects over linked Entities in parts.

use andromeda_test_suite::{
    broker,
    captured_rooms::capture_current,
    split_garages::{GarageFilter, SplitGarages},
};
use googletest::prelude::*;
use ngsi_ld::{http::headers::Accept, model::NgsiLdMediaType, query::Join, snapshot::QueryDocument};

/// Pins: over Garages with a `speed` here and a `level` at broker B, Garages at broker B alone, and Cars at either broker
/// parked in one of them, a Snapshot of the Cars whose Garage has a `level` above 5 holds every Car with `splitEntities`
/// true, one of those whose Garage has a `speed` below 5, or both, the Cars of the Garages in parts, and with
/// `splitEntities` false the Cars each broker selects by the Garage it reaches first
/// Clause: 5.16.1.4, 5.7.2.4, 4.3.6.7
#[gtest]
#[tokio::test]
async fn n_snp_cre_9877_a_capture_judges_a_linked_entity_in_parts_by_all_of_them() -> Result<()> {
    let broker = broker::front()?;
    for (index, GarageFilter { q, splitting, cars }) in GarageFilter::all().into_iter().enumerate() {
        let garages = SplitGarages::place().await?;
        let query = QueryDocument::builder()
            .entities([garages.car_type.as_str()])
            .q(q)
            .join(Join::Inline)
            .split_entities(splitting)
            .build()?;
        let snapshot_id = capture_current(&broker, garages.namespace(), [query]).await?;
        let page = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .on_snapshot(&snapshot_id)
            .entities()
            .query()
            .entity_type(&garages.car_type)
            .send()
            .await?;
        let captured: Vec<_> = page.items().iter().map(|car| car.id.clone()).collect();
        expect_that!(captured, container_eq(garages.cars(cars)?), "filter {index}");
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
