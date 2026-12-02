//! A fleet of Vehicles for a page ordered by distance from an `orderFrom` reference and filtered by a 2 km `near`
//! circle 7 km east of it (clause 4.23.1). The 100 Vehicles inside the circle nearest the reference reach about a
//! third of the way across it, so the horizon a page of 100 is narrowed to cuts across the circle, and the page reads
//! its matches from the lens where the circle and the horizon meet. The Vehicles inside stand on a sunflower spiral,
//! no two at one distance from the reference, with identifiers that run against that order. The Vehicles around the
//! reference stand outside the circle, enough of them that the type counts more than the 2 000 Entities below which
//! a page ordered by distance sorts its whole selection.

use crate::{
    far_circle_fleet::{FarCircleFleetError, ORIGIN, around_reference, offset, point, sphere_distance},
    namespace::Namespace,
};
use ngsi_ld::model::{Entity, EntityId, EntityTypeName, Input};

/// The centre of the `near` circle, 0.0906 degrees of longitude (7.0 km) east of the reference.
pub const CENTRE: (f64, f64) = (14.5906, 46.05);

/// The radius of the `near` circle, in metres.
pub const RADIUS_M: u32 = 2_000;

/// How many Vehicles stand inside the circle.
pub const INSIDE: u32 = 400;

/// How far from the centre the spiral of Vehicles inside reaches on the local plane, in metres: 50 m short of the
/// radius, more than the half percent by which a distance on the spheroid exceeds one on the plane there.
const SPIRAL_M: f64 = 1_950.0;

/// The turn between two neighbours of the spiral, in degrees: the golden angle, so the spiral covers the circle
/// evenly.
const GOLDEN_ANGLE_DEGREES: f64 = 137.507_764;

/// The Vehicles of the fleet, and those inside the circle with their distances from the reference.
#[derive(Debug)]
pub struct LensCircleFleet {
    /// Every Vehicle, those inside the circle first.
    pub entities: Vec<Entity<Input>>,
    /// The Vehicles inside the circle, nearest the reference first.
    pub inside: Vec<PlacedVehicle>,
}

/// A Vehicle where it stands.
#[derive(Debug, Clone)]
pub struct PlacedVehicle {
    /// Its distance from the reference on the sphere `ST_DistanceSphere` measures on, in metres.
    pub metres: f64,
    /// Its identifier.
    pub id: EntityId,
    /// Its longitude and latitude.
    pub at: (f64, f64),
}

/// The fleet of type `vehicle_type`, identified in `namespace`: [`INSIDE`] Vehicles inside the circle and the
/// Vehicles around the reference ([`around_reference`]).
///
/// # Errors
///
/// Returns [`FarCircleFleetError`] when an identifier, a position or a Vehicle is not valid.
pub fn lens_circle_fleet(namespace: &Namespace, vehicle_type: &EntityTypeName) -> Result<LensCircleFleet, FarCircleFleetError> {
    let mut entities = Vec::new();
    let mut inside = Vec::new();
    for k in 0..INSIDE {
        // 37 is prime to 400, so the identifiers are a permutation of 0 to 399 that no distance order follows.
        let id = namespace.urn("Vehicle", format!("inside-{:03}", (k * 37) % INSIDE))?;
        let at = on_spiral(k);
        inside.push(PlacedVehicle {
            metres: sphere_distance(ORIGIN, at),
            id: id.clone(),
            at,
        });
        entities.push(
            Entity::builder()
                .id(id)
                .entity_type(vehicle_type.clone())
                .geo_property("location", point(at)?)
                .build()?,
        );
    }
    entities.extend(around_reference(namespace, vehicle_type)?);
    inside.sort_by(|left, right| left.metres.total_cmp(&right.metres));
    Ok(LensCircleFleet { entities, inside })
}

/// The longitude and latitude of the `k`-th Vehicle of the spiral inside the circle.
#[must_use]
pub fn on_spiral(k: u32) -> (f64, f64) {
    let reach = SPIRAL_M * ((f64::from(k) + 0.5) / f64::from(INSIDE)).sqrt();
    let bearing = (GOLDEN_ANGLE_DEGREES * f64::from(k)).to_radians();
    offset(CENTRE, reach * bearing.sin(), reach * bearing.cos())
}

/// The identifiers of `placed` in the order a page ordered by distance from the reference holds them: nearest first,
/// Vehicles at one distance by identifier.
#[must_use]
pub fn nearest_first(placed: impl IntoIterator<Item = PlacedVehicle>) -> Vec<EntityId> {
    let mut placed: Vec<PlacedVehicle> = placed.into_iter().collect();
    placed.sort_by(|left, right| {
        left.metres
            .total_cmp(&right.metres)
            .then_with(|| left.id.to_string().cmp(&right.id.to_string()))
    });
    placed.into_iter().map(|vehicle| vehicle.id).collect()
}

#[cfg(test)]
mod tests {
    use crate::{
        far_circle_fleet::{ORIGIN, sphere_distance},
        lens_circle_fleet::{CENTRE, INSIDE, RADIUS_M, on_spiral},
    };

    /// Every Vehicle of the spiral lies within the circle with room to spare, and none nearer the reference than 4 km.
    #[test]
    fn the_spiral_stays_inside_the_circle_and_away_from_the_reference() {
        for k in 0..INSIDE {
            let at = on_spiral(k);
            assert!(sphere_distance(CENTRE, at) < f64::from(RADIUS_M) - 40.0, "{k}: {at:?}");
            assert!(sphere_distance(ORIGIN, at) > 4_000.0, "{k}: {at:?}");
        }
    }

    /// No two Vehicles of the spiral lie within a millimetre of one distance from the reference, so the order the
    /// store measures is the order computed here.
    #[test]
    fn no_two_vehicles_of_the_spiral_share_a_distance_from_the_reference() {
        let mut distances: Vec<f64> = (0..INSIDE).map(|k| sphere_distance(ORIGIN, on_spiral(k))).collect();
        distances.sort_by(f64::total_cmp);
        assert!(distances.windows(2).all(|pair| pair[1] - pair[0] > 1e-3), "{distances:?}");
    }
}
