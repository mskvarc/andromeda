//! A Vehicle matching a geo-query through a `datasetId` instance of `location` alone keeps its place in distance order.

use andromeda_test_suite::{
    broker,
    far_circle_fleet::{CENTRE, ORIGIN, RADIUS_M, far_circle_fleet, offset, point},
    identity_matcher::ids_in_order,
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, EntityId, GeoProperty, NgsiLdMediaType},
    query::{
        Locality,
        geoquery,
        ordering::{OrderBy, builders::EntityOrderingBuilder},
    },
};
use std::iter::once;

/// The page size.
const PAGE: u32 = 100;

/// Pins: one Vehicle whose default `location` stands 10 m north of the reference, outside a 1 km circle centred
/// 5.02 km east of it, and whose `location` instance with a `datasetId` stands at the circle's centre, beside 150
/// Vehicles inside the circle, with identifiers running against their distance order, and 1 950 Vehicles from 30 m to
/// 2.6 km of the reference, outside the circle: `near;maxDistance==1000` around the centre with
/// `orderBy=location;dist-asc` from the reference matches the first Vehicle through its `datasetId` instance and
/// measures it by its default instance, so it heads the first page of 100, before the 99 nearest inside, and the
/// second page holds the other 51
/// Clause: 4.10, 4.23.1, 5.5.9, 5.7.2.4
#[gtest]
#[tokio::test]
async fn n_qry_ord_9404_a_vehicle_matching_through_a_dataset_location_alone_keeps_its_place_in_distance_order() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let dataset_only = namespace.urn("Vehicle", "dataset-only")?;
    let fleet = far_circle_fleet(&namespace, &vehicle_type)?;
    let dataset_located = Entity::builder()
        .id(dataset_only.clone())
        .entity_type(vehicle_type.clone())
        .geo_property("location", point(offset(ORIGIN, 0.0, 10.0))?)
        .geo_property(
            "location",
            GeoProperty::builder(point(CENTRE)?).dataset_id(namespace.dataset_id("Dataset", "inside")?),
        )
        .build()?;
    let entities: Vec<_> = once(dataset_located).chain(fleet.entities).collect();
    for batch in entities.chunks(1_000) {
        broker.entities().batch_create(batch).send().await?.done()?;
    }
    let nearest_first: Vec<EntityId> = once(dataset_only).chain(fleet.inside_nearest_first).collect();
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    for skipped in [0, PAGE] {
        let start = usize::try_from(skipped)?;
        let held = nearest_first
            .get(start..nearest_first.len().min(start + usize::try_from(PAGE)?))
            .unwrap_or_default();
        let page = json
            .entities()
            .query()
            .entity_type(&vehicle_type)
            .locality(Locality::Local)
            .geo_q(geoquery::near_max(RADIUS_M, point(CENTRE)?).build()?)
            .ordering(EntityOrderingBuilder::from("location;dist-asc".parse::<OrderBy>()?).origin(point(ORIGIN)?))
            .limit(PAGE)
            .offset(skipped)
            .send()
            .await?;
        expect_that!(page.items(), ids_in_order(held), "offset {skipped}");
    }
    Ok(())
}
