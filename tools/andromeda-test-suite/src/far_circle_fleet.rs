//! A fleet of Vehicles for a page ordered by distance from an `orderFrom` reference and filtered by a `near` circle far
//! from it (clause 4.23.1). The Vehicles inside the circle differ in distance from the reference by at least 5.8 m and
//! carry identifiers that run against their distance order. The Vehicles around the reference stand outside the
//! circle, enough of them that the type counts more than the 2 000 Entities below which a page ordered by distance
//! sorts its whole selection.

use crate::namespace::{Namespace, NamespaceError};
use ngsi_ld::model::{
    BuildError,
    Entity,
    EntityId,
    EntityTypeName,
    Input,
    geometry::{GeometryError, Position, Shape},
};
use std::f64::consts::PI;

/// The `orderFrom` reference, as longitude and latitude.
pub const ORIGIN: (f64, f64) = (14.5, 46.05);

/// The centre of the `near` circle, 0.065 degrees of longitude (5.02 km) east of the reference.
pub const CENTRE: (f64, f64) = (14.565, 46.05);

/// The radius of the `near` circle, in metres.
pub const RADIUS_M: u32 = 1_000;

/// How many Vehicles stand inside the circle.
pub const INSIDE: u32 = 150;

/// How many Vehicles stand around the reference, outside the circle.
pub const AROUND: u32 = 1_950;

/// The radius of the sphere `ST_DistanceSphere` measures on, in metres.
const SPHERE_RADIUS_M: f64 = 6_371_008.8;

/// Why the fleet could not be built.
#[derive(Debug, thiserror::Error)]
pub enum FarCircleFleetError {
    /// An identifier is not valid.
    #[error("an identifier is not valid")]
    Namespace(#[from] NamespaceError),
    /// A position is outside the WGS 84 ranges.
    #[error("a position is not valid")]
    Geometry(#[from] GeometryError),
    /// A Vehicle is not valid.
    #[error("a vehicle could not be built")]
    Entity(#[from] BuildError),
}

/// The Vehicles of the fleet, and the identifiers of those inside the circle.
#[derive(Debug)]
pub struct FarCircleFleet {
    /// Every Vehicle, those inside the circle first.
    pub entities: Vec<Entity<Input>>,
    /// The Vehicles inside the circle, nearest the reference first by their distance on the sphere.
    pub inside_nearest_first: Vec<EntityId>,
}

/// The fleet of type `vehicle_type`, identified in `namespace`: [`INSIDE`] Vehicles inside the circle, spread from
/// 780 m west to 785 m east of its centre in steps of 10.5 m and up to 200 m north or south of it, and [`AROUND`]
/// Vehicles from 30 m to 2.6 km of the reference, at least 2.4 km from the centre.
///
/// # Errors
///
/// Returns [`FarCircleFleetError`] when an identifier, a position or a Vehicle is not valid.
pub fn far_circle_fleet(namespace: &Namespace, vehicle_type: &EntityTypeName) -> Result<FarCircleFleet, FarCircleFleetError> {
    let mut entities = Vec::new();
    let mut inside = Vec::new();
    for k in 0..INSIDE {
        // 37 is prime to 150, so the identifiers are a permutation of 0 to 149 that no distance order follows.
        let id = namespace.urn("Vehicle", format!("inside-{:03}", (k * 37) % INSIDE))?;
        // At 4.24 km or more from the reference, 200 m north or south lengthens a distance by at most 4.7 m.
        let at = offset(CENTRE, -780.0 + 10.5 * f64::from(k), 200.0 * (2.4 * f64::from(k)).sin());
        inside.push((sphere_distance(ORIGIN, at), id.clone()));
        entities.push(
            Entity::builder()
                .id(id)
                .entity_type(vehicle_type.clone())
                .geo_property("location", point(at)?)
                .build()?,
        );
    }
    entities.extend(around_reference(namespace, vehicle_type)?);
    inside.sort_by(|left, right| left.0.total_cmp(&right.0));
    Ok(FarCircleFleet {
        entities,
        inside_nearest_first: inside.into_iter().map(|(_, id)| id).collect(),
    })
}

/// [`AROUND`] Vehicles of type `vehicle_type`, identified in `namespace`, from 30 m to 2.6 km of the reference along
/// bearings turning by 137.5 degrees, so a page ordered by distance from the reference has more Entities of the type
/// than the 2 000 below which it sorts its whole selection, none of them in a circle at least 2.6 km from the reference.
///
/// # Errors
///
/// Returns [`FarCircleFleetError`] when an identifier, a position or a Vehicle is not valid.
pub fn around_reference(namespace: &Namespace, vehicle_type: &EntityTypeName) -> Result<Vec<Entity<Input>>, FarCircleFleetError> {
    (0..AROUND)
        .map(|k| {
            let (metres, bearing) = (30.0 + 1.3 * f64::from(k), (137.5 * f64::from(k)).to_radians());
            Ok(Entity::builder()
                .id(namespace.urn("Vehicle", format!("around-{k:04}"))?)
                .entity_type(vehicle_type.clone())
                .geo_property("location", point(offset(ORIGIN, metres * bearing.sin(), metres * bearing.cos()))?)
                .build()?)
        })
        .collect()
}

/// The longitude and latitude `east` and `north` metres from `centre` on the local plane.
#[must_use]
pub fn offset(centre: (f64, f64), east: f64, north: f64) -> (f64, f64) {
    let metres_per_degree = SPHERE_RADIUS_M * PI / 180.0;
    (
        centre.0 + east / (metres_per_degree * centre.1.to_radians().cos()),
        centre.1 + north / metres_per_degree,
    )
}

/// A `Point` at a longitude and latitude.
///
/// # Errors
///
/// Returns [`GeometryError`] when the position is outside the WGS 84 ranges.
pub fn point(at: (f64, f64)) -> Result<Shape, GeometryError> {
    Ok(Shape::Point(Position::try_new(at.0, at.1)?))
}

/// The great-circle distance between two longitude and latitude pairs on the sphere `ST_DistanceSphere` measures
/// on, in metres.
#[must_use]
pub fn sphere_distance(from: (f64, f64), to: (f64, f64)) -> f64 {
    let (from_longitude, from_latitude) = (from.0.to_radians(), from.1.to_radians());
    let (to_longitude, to_latitude) = (to.0.to_radians(), to.1.to_radians());
    let haversine =
        ((to_latitude - from_latitude) / 2.0).sin().powi(2) + from_latitude.cos() * to_latitude.cos() * ((to_longitude - from_longitude) / 2.0).sin().powi(2);
    2.0 * SPHERE_RADIUS_M * haversine.sqrt().asin()
}

#[cfg(test)]
mod tests {
    use crate::far_circle_fleet::{CENTRE, ORIGIN, RADIUS_M, offset, sphere_distance};

    /// A point offset 1 km east on the local plane lies 1 km away on the sphere, to within a metre.
    #[test]
    fn an_offset_of_a_kilometre_measures_a_kilometre_on_the_sphere() {
        let east = offset(ORIGIN, 1_000.0, 0.0);
        assert!((sphere_distance(ORIGIN, east) - 1_000.0).abs() < 1.0);
    }

    /// The circle's centre lies 5.02 km from the reference, so the circle holds no point within 4 km of it.
    #[test]
    fn the_circle_stands_more_than_four_kilometres_from_the_reference() {
        assert!(sphere_distance(ORIGIN, CENTRE) - f64::from(RADIUS_M) > 4_000.0);
    }
}
