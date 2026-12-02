//! A Vehicle whose `location` line runs from within the horizon into a far circle beside the cells a page of its
//! nearest matches keeps answers at its distance, as the plain sort places it.

use andromeda_test_suite::{
    broker,
    far_circle_fleet::{ORIGIN, offset, point, sphere_distance},
    identity_matcher::ids_in_order,
    lens_circle_fleet::{CENTRE, PlacedVehicle, RADIUS_M, lens_circle_fleet, nearest_first},
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{
        Entity,
        NgsiLdMediaType,
        geometry::{LineString, Position, Shape},
    },
    query::{
        Locality,
        geoquery,
        ordering::{OrderBy, builders::EntityOrderingBuilder},
    },
};
use std::iter::once;

/// The page size.
const PAGE: u32 = 3;

/// Pins: 400 Vehicles on a spiral inside a 2 km circle centred 7.0 km east of the reference, the nearest of them 5.08,
/// 5.10, 5.15, 5.20 and 5.22 km from it, with identifiers running against their distance order; 1 950 Vehicles within
/// 2.6 km of the reference, outside the circle; and one Vehicle whose `location` is a `LineString` 1.1 km north of the
/// reference's parallel, from 5.05 km east of it, 5.17 km from the reference, to 5.45 km east, 1.89 km from the
/// circle's centre: `near;maxDistance==2000` around the centre with `orderBy=location;dist-asc` from the reference
/// answers the line fourth, at its distance from the reference, on every page of 3 up to the 9th match, and each page
/// equals the counted page, which sorts the whole selection. Each of those pages, reading one match past itself, is
/// narrowed to a horizon of 5.17 to 5.30 km, whose lens across the circle's western edge keeps no cell the line's box
/// meets; the box reaches the lens only through its thin crossing rectangles, the one along the band's eastern edge
/// and the one along the meridian between a cell beyond the horizon and a cell out of the circle's reach
/// Clause: 4.10, 4.23.1, 4.23.2, 5.5.9
#[gtest]
#[tokio::test]
async fn n_qry_ord_9408_a_line_from_the_horizon_into_a_far_circle_beside_the_kept_cells_answers_at_its_distance() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let line_id = namespace.urn("Vehicle", "crossing-line")?;
    let fleet = lens_circle_fleet(&namespace, &vehicle_type)?;
    let (west_end, east_end) = (offset(ORIGIN, 5_050.0, 1_100.0), offset(ORIGIN, 5_450.0, 1_100.0));
    let line = Entity::builder()
        .id(line_id.clone())
        .entity_type(vehicle_type.clone())
        .geo_property(
            "location",
            Shape::LineString(LineString::try_new(vec![
                Position::try_new(west_end.0, west_end.1)?,
                Position::try_new(east_end.0, east_end.1)?,
            ])?),
        )
        .build()?;
    let entities: Vec<_> = once(line).chain(fleet.entities).collect();
    for batch in entities.chunks(1_000) {
        broker.entities().batch_create(batch).send().await?.done()?;
    }
    // The line runs due east, away from the reference, so its nearest point to it is its western end.
    let line_placed = PlacedVehicle {
        metres: sphere_distance(ORIGIN, west_end),
        id: line_id,
        at: west_end,
    };
    let expected = nearest_first(once(line_placed).chain(fleet.inside));
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let ordering = || -> Result<EntityOrderingBuilder> { Ok(EntityOrderingBuilder::from("location;dist-asc".parse::<OrderBy>()?).origin(point(ORIGIN)?)) };
    for skipped in (0..9).step_by(usize::try_from(PAGE)?) {
        let held = expected.get(skipped..skipped + usize::try_from(PAGE)?).unwrap_or_default();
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
