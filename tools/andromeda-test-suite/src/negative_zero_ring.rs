//! The Polygon around the square from `[0,0]` to `[10,10]` whose ring opens on `[0,0]` and closes on `[-0,0.0]`, its
//! other vertices spelled `1E1`, `1.0E+1`, `1.0E1` and `1e1`, and the closed square it reads back as. IETF RFC 7946
//! section 3.1.6 requires the two ends of a linear ring to contain identical values and only recommends an identical
//! representation; `-0` and `0` are one value, so the ring is closed.

use crate::{
    attribute_matcher::{AttributeMatcher, any_attribute},
    geometry_matcher::{GeometryMatcher, geometry},
};
use googletest::prelude::*;
use ngsi_ld::model::{
    Number,
    geometry::{LinearRing, Polygon, Position, Shape},
};

/// The ring's positions as written, `[longitude, latitude]` each.
const WRITTEN: [[&str; 2]; 5] = [["0", "0"], ["1E1", "0"], ["1.0E+1", "1.0E1"], ["0", "1e1"], ["-0", "0.0"]];

/// The ring's positions as read back, `[longitude, latitude]` each, the last the first.
const READ: [[i32; 2]; 5] = [[0, 0], [10, 0], [10, 10], [0, 10], [0, 0]];

/// The Polygon of the ring as written.
///
/// # Errors
///
/// Fails when the client model refuses a spelling or the ring.
pub fn negative_zero_square() -> Result<Shape> {
    let positions = WRITTEN
        .iter()
        .map(|[longitude, latitude]| Ok(Position::try_from_numbers(longitude.parse::<Number>()?, latitude.parse::<Number>()?)?))
        .collect::<Result<Vec<Position>>>()?;
    Ok(Shape::Polygon(Polygon::try_new(vec![LinearRing::try_new(positions)?])?))
}

/// The closed square a geometry reads back as: one ring of the five positions [`READ`] lists.
#[must_use]
pub fn closed_square() -> GeometryMatcher {
    READ.iter().enumerate().fold(
        geometry().of_type("Polygon").length([], 1).length([0], 5),
        |matcher, (index, &[longitude, latitude])| {
            matcher
                .length([0, index], 2)
                .ordinate([0, index, 0], longitude)
                .ordinate([0, index, 1], latitude)
        },
    )
}

/// The closed square a `GeoProperty` instance's value reads back as: one ring of the five positions [`READ`] lists.
#[must_use]
pub fn closed_square_value() -> AttributeMatcher {
    READ.iter().enumerate().fold(
        any_attribute()
            .value_member(["type"], "Polygon")
            .length_at(["coordinates"], 1)
            .length_at(["coordinates", "0"], 5),
        |matcher, (index, &[longitude, latitude])| {
            let index = index.to_string();
            matcher
                .length_at(["coordinates", "0", &index], 2)
                .value_member(["coordinates", "0", &index, "0"], longitude)
                .value_member(["coordinates", "0", &index, "1"], latitude)
        },
    )
}

#[cfg(test)]
mod tests {
    use crate::negative_zero_ring::{closed_square, negative_zero_square};
    use googletest::prelude::*;
    use ngsi_ld::model::geometry::Geometry;

    #[gtest]
    fn the_ring_is_written_closing_on_a_negative_zero() -> Result<()> {
        expect_that!(
            negative_zero_square()?.to_string(),
            eq(r#"{"type":"Polygon","coordinates":[[[0,0],[1E1,0],[1.0E+1,1.0E1],[0,1e1],[-0,0.0]]]}"#)
        );
        Ok(())
    }

    #[gtest]
    fn the_written_ring_is_the_closed_square_by_value() -> Result<()> {
        expect_that!(Geometry::from(negative_zero_square()?), closed_square());
        Ok(())
    }
}
