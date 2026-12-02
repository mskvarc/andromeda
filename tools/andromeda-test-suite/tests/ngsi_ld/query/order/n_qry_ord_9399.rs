//! Every page of a distance ordering is the page of the full order.

use andromeda_test_suite::{broker, identity_matcher::ids_in_order, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{
        Entity,
        EntityId,
        NgsiLdMediaType,
        geometry::{LineString, LinearRing, Polygon, Position, Shape},
    },
    query::{
        Locality,
        geoquery,
        ordering::{OrderBy, builders::EntityOrderingBuilder},
    },
};

/// The `orderFrom` reference, as longitude and latitude.
const ORIGIN: (f64, f64) = (14.5, 46.05);

/// The radius of the sphere `ST_DistanceSphere` measures on, in metres.
const SPHERE_RADIUS_M: f64 = 6_371_008.8;

/// How many Points stand around the reference.
const POINTS: u32 = 60;

/// The position `metres` from the reference along the great circle leaving it at `bearing` degrees.
fn destination(bearing: f64, metres: f64) -> Result<Position> {
    let (longitude, latitude) = (ORIGIN.0.to_radians(), ORIGIN.1.to_radians());
    let (angle, bearing) = (metres / SPHERE_RADIUS_M, bearing.to_radians());
    let reached = (latitude.sin() * angle.cos() + latitude.cos() * angle.sin() * bearing.cos()).asin();
    let turned = (bearing.sin() * angle.sin() * latitude.cos()).atan2(angle.cos() - latitude.sin() * reached.sin());
    Ok(Position::try_new((longitude + turned).to_degrees(), reached.to_degrees())?)
}

/// The distance of the `k`-th Point, in metres.
fn point_distance(k: u32) -> f64 {
    20.0 + 31.0 * f64::from(k)
}

/// Pins: among 60 `Point`s 20 m to 1 849 m from the reference, 31 m apart along bearings turning by 137.5 degrees, a
/// `Polygon` holding the reference, a `LineString` whose vertices lie 3.9 km away but whose edge passes 68 m north of
/// it, and four Entities without `location`, every offset page of `orderBy=location;dist-asc` with `orderFrom` the
/// reference, at limits 1, 7 and 20, counted or not, is the page of the full order: the `Polygon`, the `Point`s and
/// the `LineString` by distance, then the four by identifier; beside `near;maxDistance==500` only the 18 within it;
/// and `dist-desc` reverses the located ones and keeps the four last
/// Clause: 4.23.1, 4.23.2, 5.5.9, 4.10
#[gtest]
#[tokio::test]
async fn n_qry_ord_9399_every_page_of_a_distance_ordering_is_the_page_of_the_full_order() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let place_type = namespace.entity_type("Place")?;
    let place = |n: u32| namespace.urn("Place", format!("{n:03}"));
    let mut entities = Vec::new();
    // Identifiers run against distance, so no page is in identifier order by chance.
    let mut points = Vec::new();
    for k in 0..POINTS {
        let id = place(997 - k * 7)?;
        let at = destination(f64::from(k) * 137.5, point_distance(k))?;
        entities.push(
            Entity::builder()
                .id(id.clone())
                .entity_type(place_type.clone())
                .geo_property("location", Shape::Point(at))
                .build()?,
        );
        points.push((point_distance(k), id));
    }
    let around = place(500)?;
    entities.push(
        Entity::builder()
            .id(around.clone())
            .entity_type(place_type.clone())
            .geo_property(
                "location",
                Shape::Polygon(Polygon::try_new(vec![LinearRing::try_new(vec![
                    Position::try_new(14.4995, 46.0495)?,
                    Position::try_new(14.5005, 46.0495)?,
                    Position::try_new(14.5005, 46.0505)?,
                    Position::try_new(14.4995, 46.0505)?,
                    Position::try_new(14.4995, 46.0495)?,
                ])?])?),
            )
            .build()?,
    );
    // 0.0006 degrees of latitude is 66.7 m; the great-circle edge between the vertices bows about 1.2 m further
    // north, so the line lies between the Points at 51 m and at 82 m.
    let line = place(501)?;
    entities.push(
        Entity::builder()
            .id(line.clone())
            .entity_type(place_type.clone())
            .geo_property(
                "location",
                Shape::LineString(LineString::try_new(vec![
                    Position::try_new(14.45, 46.0506)?,
                    Position::try_new(14.55, 46.0506)?,
                ])?),
            )
            .build()?,
    );
    let unlocated = [place(2)?, place(1)?, place(4)?, place(3)?];
    for id in &unlocated {
        entities.push(
            Entity::builder()
                .id(id.clone())
                .entity_type(place_type.clone())
                .property("name", "unlocated")
                .build()?,
        );
    }
    broker.entities().batch_create(&entities).send().await?.done()?;
    let mut located = vec![(0.0, around), (67.9, line)];
    located.extend(points);
    located.sort_by(|left, right| left.0.total_cmp(&right.0));
    let mut without = unlocated.to_vec();
    without.sort_by_key(ToString::to_string);
    let nearest_first: Vec<EntityId> = located.iter().map(|(_, id)| id.clone()).chain(without.iter().cloned()).collect();
    let within_500: Vec<EntityId> = located.iter().filter(|(metres, _)| *metres <= 500.0).map(|(_, id)| id.clone()).collect();
    let farthest_first: Vec<EntityId> = located.iter().rev().map(|(_, id)| id.clone()).chain(without.iter().cloned()).collect();
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let queried = json.entities();
    let ordered = |order: &str| -> Result<EntityOrderingBuilder> {
        Ok(EntityOrderingBuilder::from(order.parse::<OrderBy>()?).origin(Shape::Point(Position::try_new(ORIGIN.0, ORIGIN.1)?)))
    };
    let total = nearest_first.len();
    for limit in [1_usize, 7, 20] {
        for offset in (0..=total).step_by(limit) {
            let held = nearest_first.get(offset..total.min(offset + limit)).unwrap_or_default();
            let page = queried
                .query()
                .entity_type(&place_type)
                .locality(Locality::Local)
                .ordering(ordered("location;dist-asc")?)
                .limit(u32::try_from(limit)?)
                .offset(u32::try_from(offset)?)
                .send()
                .await?;
            expect_that!(page.items(), ids_in_order(held), "limit {limit} offset {offset}");
            let counted = queried
                .query()
                .entity_type(&place_type)
                .locality(Locality::Local)
                .ordering(ordered("location;dist-asc")?)
                .limit(u32::try_from(limit)?)
                .offset(u32::try_from(offset)?)
                .count(ResultsCount::Include)
                .send()
                .await?;
            expect_that!(counted.items(), ids_in_order(held), "counted, limit {limit} offset {offset}");
            expect_that!(counted.total(), some(eq(u64::try_from(total)?)), "counted, limit {limit} offset {offset}");
        }
    }
    for offset in (0..=within_500.len()).step_by(7) {
        let held = within_500.get(offset..within_500.len().min(offset + 7)).unwrap_or_default();
        let page = queried
            .query()
            .entity_type(&place_type)
            .locality(Locality::Local)
            .geo_q(geoquery::near_max(500, Shape::Point(Position::try_new(ORIGIN.0, ORIGIN.1)?)).build()?)
            .ordering(ordered("location;dist-asc")?)
            .limit(7)
            .offset(u32::try_from(offset)?)
            .send()
            .await?;
        expect_that!(page.items(), ids_in_order(held), "near, offset {offset}");
    }
    for offset in (0..=total).step_by(20) {
        let held = farthest_first.get(offset..total.min(offset + 20)).unwrap_or_default();
        let page = queried
            .query()
            .entity_type(&place_type)
            .locality(Locality::Local)
            .ordering(ordered("location;dist-desc")?)
            .limit(20)
            .offset(u32::try_from(offset)?)
            .send()
            .await?;
        expect_that!(page.items(), ids_in_order(held), "farthest first, offset {offset}");
    }
    Ok(())
}
