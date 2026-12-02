//! How much of its selection a page sorted by distance from an `orderFrom`
//! reference reads (clause 4.23.1).

use andromeda_ngsi_ld_geometry::distance_horizon::DistanceHorizon;

/// The part of the selection a page ordered by distance sorts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OrderingReach {
    /// Every Entity of the selection.
    Whole,
    /// The Entities whose `location` may lie within the horizon of the
    /// reference: a read found as many measured matches within it as the
    /// window needs.
    WithinHorizon(DistanceHorizon),
}

impl OrderingReach {
    /// The reach a read of the nearest matches gives a window needing `need`
    /// of them, which found `matched` measured matches, the farthest
    /// `farthest` metres from the reference: within that distance when they
    /// number `need`, the whole selection otherwise, where the window can
    /// reach past every measured match.
    #[must_use]
    pub fn read(need: u64, matched: i64, farthest: Option<f64>) -> OrderingReach {
        if u64::try_from(matched).is_ok_and(|matched| matched >= need) {
            farthest
                .and_then(|metres| DistanceHorizon::try_from(metres).ok())
                .map_or(OrderingReach::Whole, OrderingReach::WithinHorizon)
        } else {
            OrderingReach::Whole
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::ordering::ordering_reach::OrderingReach;
    use andromeda_ngsi_ld_geometry::distance_horizon::DistanceHorizon;
    use pretty_assertions::assert_eq;

    #[test]
    fn ordering_reach_is_whole_when_the_pre_read_falls_short() {
        assert_eq!(OrderingReach::read(21, 20, Some(790.0)), OrderingReach::Whole);
        assert_eq!(OrderingReach::read(21, 0, None), OrderingReach::Whole);
    }

    #[test]
    fn ordering_reach_is_the_farthest_match_when_the_pre_read_found_the_need() {
        assert_eq!(
            OrderingReach::read(21, 21, Some(812.0)),
            OrderingReach::WithinHorizon(DistanceHorizon::try_from(812.0).expect("a horizon"))
        );
        assert_eq!(
            OrderingReach::read(1, 1, Some(0.0)),
            OrderingReach::WithinHorizon(DistanceHorizon::try_from(0.0).expect("a horizon"))
        );
    }

    #[test]
    fn a_farthest_distance_that_is_no_horizon_reads_the_whole_selection() {
        assert_eq!(OrderingReach::read(21, 21, None), OrderingReach::Whole);
        assert_eq!(OrderingReach::read(21, 21, Some(f64::NAN)), OrderingReach::Whole);
    }
}
