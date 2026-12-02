//! How many rectangles a [`crate::reach_region::ReachRegion`] holds, and how
//! a reference's pieces share them.
//!
//! A store tests every rectangle of a region as one more term of its box test
//! and an index as one more box query, so the count is bounded. A reference of
//! few pieces spends the spare rectangles on its longest segments, cut into
//! shorter pieces whose boxes hug a line far closer than one box around the
//! whole; a reference of more pieces than the bound merges neighbouring boxes
//! until it fits. A merged box holds both boxes it is made of, so merging only
//! ever widens what the region reaches.

use crate::great_circle_reach::REACH_TOLERANCE_DEGREES;
use geo::{Coord, Rect};

/// The most rectangles a region holds.
pub const COVER_RECTS_AT_MOST: usize = 32;

/// How many rectangles each of a reference's pieces is covered by, one entry
/// per piece: a piece whose length is `None`, a position or a polygon part,
/// takes one rectangle; a segment, whose length is given, is cut into at
/// least one.
///
/// While the rectangles number fewer than [`COVER_RECTS_AT_MOST`], the
/// segment whose pieces are longest is cut once more, so the bound is spent
/// where a box around a piece would be widest.
pub(crate) fn allotted(lengths: &[Option<f64>]) -> Vec<u32> {
    let mut pieces = vec![1_u32; lengths.len()];
    for _ in 0..COVER_RECTS_AT_MOST.saturating_sub(lengths.len()) {
        let longest = lengths
            .iter()
            .zip(&pieces)
            .enumerate()
            .filter_map(|(index, (length, pieces))| length.filter(|length| *length > 0.0).map(|length| (index, length / f64::from(*pieces))))
            .max_by(|(_, left), (_, right)| left.total_cmp(right))
            .map(|(index, _)| index);
        let Some(slot) = longest.and_then(|index| pieces.get_mut(index)) else {
            break;
        };
        *slot = slot.saturating_add(1);
    }
    pieces
}

/// `rects` merged until they number at most [`COVER_RECTS_AT_MOST`].
///
/// Neighbours in the reference's order are merged in pairs while the
/// rectangles number more than twice the bound, which keeps a long line's
/// boxes along it; past that, the two rectangles whose union grows least
/// over their own areas are merged, one pair at a time.
pub(crate) fn fitted(mut rects: Vec<Rect<f64>>) -> Vec<Rect<f64>> {
    while rects.len() > 2 * COVER_RECTS_AT_MOST {
        rects = rects.chunks(2).filter_map(|pair| pair.iter().copied().reduce(union)).collect();
    }
    while rects.len() > COVER_RECTS_AT_MOST {
        let Some((first, second)) = cheapest_merge(&rects) else {
            break;
        };
        let merged = union(rects.swap_remove(second), rects.swap_remove(first));
        rects.push(merged);
    }
    rects
}

/// The indices, the first below the second, of the two rectangles whose
/// union exceeds their own areas least.
fn cheapest_merge(rects: &[Rect<f64>]) -> Option<(usize, usize)> {
    let mut cheapest: Option<(f64, usize, usize)> = None;
    for (first, left) in rects.iter().enumerate() {
        for (offset, right) in rects.iter().skip(first + 1).enumerate() {
            let growth = area(&union(*left, *right)) - area(left) - area(right);
            if cheapest.is_none_or(|(least, _, _)| growth < least) {
                cheapest = Some((growth, first, first + 1 + offset));
            }
        }
    }
    cheapest.map(|(_, first, second)| (first, second))
}

/// The smallest rectangle holding both.
pub(crate) fn union(left: Rect<f64>, right: Rect<f64>) -> Rect<f64> {
    Rect::new(
        Coord {
            x: left.min().x.min(right.min().x),
            y: left.min().y.min(right.min().y),
        },
        Coord {
            x: left.max().x.max(right.max().x),
            y: left.max().y.max(right.max().y),
        },
    )
}

/// The area of a rectangle, in square degrees.
fn area(rect: &Rect<f64>) -> f64 {
    rect.width() * rect.height()
}

/// `rect` pushed out by [`REACH_TOLERANCE_DEGREES`] on every side, so a box
/// computed a rounding short of its piece still holds it.
pub(crate) fn padded(rect: Rect<f64>) -> Rect<f64> {
    Rect::new(
        Coord {
            x: rect.min().x - REACH_TOLERANCE_DEGREES,
            y: rect.min().y - REACH_TOLERANCE_DEGREES,
        },
        Coord {
            x: rect.max().x + REACH_TOLERANCE_DEGREES,
            y: rect.max().y + REACH_TOLERANCE_DEGREES,
        },
    )
}

#[cfg(test)]
mod tests {
    use crate::cover_budget::{COVER_RECTS_AT_MOST, allotted, fitted, union};
    use geo::Rect;
    use pretty_assertions::assert_eq;

    #[test]
    fn one_segment_takes_every_spare_rectangle() {
        assert_eq!(allotted(&[Some(1.0)]), vec![32]);
    }

    /// Three units of length against one beside a point: the 29 spare
    /// rectangles go to the segments about three to one, as their lengths do.
    #[test]
    fn segments_share_the_spare_rectangles_by_length() {
        let pieces = allotted(&[Some(3.0), None, Some(1.0)]);
        assert_eq!(pieces.iter().sum::<u32>(), 32);
        assert_eq!(pieces, vec![23, 1, 8]);
    }

    #[test]
    fn points_and_polygons_leave_less_to_share() {
        let mut lengths = vec![None; 30];
        lengths.extend([Some(1.0), Some(1.0)]);
        assert_eq!(allotted(&lengths).iter().filter(|pieces| **pieces > 1).count(), 0);
        assert_eq!(allotted(&vec![Some(1.0); 40]), vec![1; 40]);
        assert_eq!(allotted(&[Some(0.0), Some(0.0)]), vec![1, 1]);
    }

    #[test]
    fn many_rectangles_merge_into_the_budget_and_hold_every_original() {
        let rects: Vec<Rect<f64>> = (0..999_u32)
            .map(|step| {
                let at = f64::from(step) * 0.001;
                Rect::new((at, at), (at + 0.001, at + 0.001))
            })
            .collect();
        let fitted = fitted(rects.clone());
        assert!(fitted.len() <= COVER_RECTS_AT_MOST, "{}", fitted.len());
        for rect in &rects {
            assert!(fitted.iter().any(|held| union(*held, *rect) == *held), "{rect:?} escapes");
        }
    }
}
