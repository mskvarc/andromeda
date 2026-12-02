//! A Vehicle matching a circle the horizon cuts across through a `datasetId` instance of `location` alone pages as
//! the plain sort places it.

use andromeda_test_suite::{
    broker,
    far_circle_fleet::{ORIGIN, offset, point},
    identity_matcher::ids_in_order,
    lens_circle_fleet::{CENTRE, PlacedVehicle, RADIUS_M, lens_circle_fleet, nearest_first},
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{Entity, GeoProperty, NgsiLdMediaType},
    query::{
        Locality,
        geoquery,
        ordering::{OrderBy, builders::EntityOrderingBuilder},
    },
};
use std::iter::once;

/// The page size.
const PAGE: u32 = 100;

/// Pins: one Vehicle whose default `location` stands 10 m north of the reference, outside a 2 km circle centred
/// 7.0 km east of it, and whose `location` instance with a `datasetId` stands at the circle's centre, beside 400
/// Vehicles on a spiral inside the circle, with identifiers running against their distance order, and 1 950 Vehicles
/// within 2.6 km of the reference, outside the circle: `near;maxDistance==2000` around the centre with
/// `orderBy=location;dist-asc` from the reference matches the first Vehicle through its `datasetId` instance and
/// measures it by its default instance, so it heads the first page of 100 before the 99 nearest inside, and every
/// page of 100 equals the counted page, which sorts the whole selection, though the page's horizon cuts across the
/// circle far from the default instance
/// Clause: 4.10, 4.23.1, 5.5.9, 5.7.2.4
#[gtest]
#[tokio::test]
async fn n_qry_ord_9406_a_vehicle_matching_a_cut_circle_through_a_dataset_location_alone_pages_as_the_plain_sort() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let dataset_only = namespace.urn("Vehicle", "dataset-only")?;
    let fleet = lens_circle_fleet(&namespace, &vehicle_type)?;
    let default_at = offset(ORIGIN, 0.0, 10.0);
    let dataset_located = Entity::builder()
        .id(dataset_only.clone())
        .entity_type(vehicle_type.clone())
        .geo_property("location", point(default_at)?)
        .geo_property(
            "location",
            GeoProperty::builder(point(CENTRE)?).dataset_id(namespace.dataset_id("Dataset", "inside")?),
        )
        .build()?;
    let entities: Vec<_> = once(dataset_located).chain(fleet.entities).collect();
    for batch in entities.chunks(1_000) {
        broker.entities().batch_create(batch).send().await?.done()?;
    }
    let dataset_placed = PlacedVehicle {
        metres: 10.0,
        id: dataset_only,
        at: default_at,
    };
    let expected = nearest_first(once(dataset_placed).chain(fleet.inside));
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let ordering = || -> Result<EntityOrderingBuilder> { Ok(EntityOrderingBuilder::from("location;dist-asc".parse::<OrderBy>()?).origin(point(ORIGIN)?)) };
    for skipped in (0..expected.len()).step_by(usize::try_from(PAGE)?) {
        let held = expected.get(skipped..expected.len().min(skipped + usize::try_from(PAGE)?)).unwrap_or_default();
        let page = json
            .entities()
            .query()
            .entity_type(&vehicle_type)
            .locality(Locality::Local)
            .geo_q(geoquery::near_max(RADIUS_M, point(CENTRE)?).build()?)
            .ordering(ordering()?)
            .limit(PAGE)
            .offset(u32::try_from(skipped)?)
            .send()
            .await?;
        expect_that!(page.items(), ids_in_order(held), "offset {skipped}");
        let counted = json
            .entities()
            .query()
            .entity_type(&vehicle_type)
            .locality(Locality::Local)
            .geo_q(geoquery::near_max(RADIUS_M, point(CENTRE)?).build()?)
            .ordering(ordering()?)
            .limit(PAGE)
            .offset(u32::try_from(skipped)?)
            .count(ResultsCount::Include)
            .send()
            .await?;
        expect_that!(counted.items(), ids_in_order(held), "counted, offset {skipped}");
    }
    Ok(())
}
