//! The longitude and latitude rectangle a stored reach spans, read by the
//! broker's own EWKB decoder, and how one rectangle bounds another.

use crate::fixtures::test_error::UpgradeTestError;
use andromeda_ngsi_ld_geometry::{form::GeometryForm, geometry::Geometry, linear_ring::LinearRing, position::Position};
use andromeda_postgresql_encoding::ewkb::Ewkb;

/// The longitude and latitude rectangle a geometry spans: west, south, east,
/// north.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Rectangle {
    /// The least longitude.
    pub(crate) west: f64,
    /// The least latitude.
    pub(crate) south: f64,
    /// The greatest longitude.
    pub(crate) east: f64,
    /// The greatest latitude.
    pub(crate) north: f64,
}

impl Rectangle {
    /// The rectangle the Polygon the EWKB `bytes` holds spans, read by the
    /// broker's own EWKB decoder, `None` for a geometry that is no Polygon.
    pub(crate) fn of_polygon(bytes: &[u8]) -> Result<Option<Rectangle>, UpgradeTestError> {
        let geometry = Geometry::try_from(&Ewkb::try_from(bytes)?)?;
        let GeometryForm::Polygon(rings) = geometry.form() else {
            return Ok(None);
        };
        let positions: Vec<&Position> = rings.rings().iter().flat_map(LinearRing::positions).collect();
        let extreme = |pick: fn(&Position) -> f64, better: fn(f64, f64) -> f64| positions.iter().copied().map(pick).reduce(better);
        let spanned = || {
            Some(Rectangle {
                west: extreme(Position::longitude, f64::min)?,
                south: extreme(Position::latitude, f64::min)?,
                east: extreme(Position::longitude, f64::max)?,
                north: extreme(Position::latitude, f64::max)?,
            })
        };
        Ok(spanned())
    }

    /// Whether the rectangle covers `other`, its edges included.
    pub(crate) fn covers(&self, other: &Rectangle) -> bool {
        self.west <= other.west && self.south <= other.south && self.east >= other.east && self.north >= other.north
    }

    /// Whether the rectangle covers `inner` and extends past it by no more
    /// than `margin` degrees on any side, or reaches the bound of an axis
    /// where `inner` lies within `margin` of it.
    pub(crate) fn widens_by_at_most(&self, inner: &Rectangle, margin: f64) -> bool {
        self.covers(inner)
            && self.west >= (inner.west - margin).max(-180.0)
            && self.south >= (inner.south - margin).max(-90.0)
            && self.east <= (inner.east + margin).min(180.0)
            && self.north <= (inner.north + margin).min(90.0)
    }
}
