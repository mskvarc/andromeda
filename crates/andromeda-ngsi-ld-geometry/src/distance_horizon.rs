//! The distance from an `orderFrom` reference within which a read sorted by
//! distance (clause 4.23.1) finds every Entity its window needs.
//!
//! A horizon may be zero, unlike a clause 4.10 `near` distance: every Entity a
//! window needs can lie on the reference itself.

use thiserror::Error;

/// A value that is no distance horizon.
#[derive(Debug, Error, PartialEq)]
pub enum DistanceHorizonError {
    /// The value is negative, `NaN` or infinite.
    #[error("distance horizon {0} is not a finite non-negative number of metres")]
    NotFiniteNonNegative(f64),
}

/// A finite, non-negative distance in metres from a reference.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct DistanceHorizon(f64);

impl DistanceHorizon {
    /// The distance in metres. Always finite and at least zero.
    #[must_use]
    pub const fn metres(self) -> f64 {
        self.0
    }
}

impl TryFrom<f64> for DistanceHorizon {
    type Error = DistanceHorizonError;

    fn try_from(metres: f64) -> Result<DistanceHorizon, DistanceHorizonError> {
        if metres.is_finite() && metres >= 0.0 {
            Ok(DistanceHorizon(metres))
        } else {
            Err(DistanceHorizonError::NotFiniteNonNegative(metres))
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::distance_horizon::{DistanceHorizon, DistanceHorizonError};
    use pretty_assertions::assert_eq;

    #[test]
    fn zero_and_a_positive_distance_are_horizons() {
        assert_eq!(DistanceHorizon::try_from(0.0).map(DistanceHorizon::metres), Ok(0.0));
        assert_eq!(DistanceHorizon::try_from(812.5).map(DistanceHorizon::metres), Ok(812.5));
    }

    #[test]
    fn a_negative_or_non_finite_distance_is_no_horizon() {
        assert_eq!(DistanceHorizon::try_from(-0.5), Err(DistanceHorizonError::NotFiniteNonNegative(-0.5)));
        assert_eq!(
            DistanceHorizon::try_from(f64::INFINITY),
            Err(DistanceHorizonError::NotFiniteNonNegative(f64::INFINITY))
        );
        assert!(DistanceHorizon::try_from(f64::NAN).is_err());
    }
}
