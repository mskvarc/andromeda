//! The buckets of `observedAt` a stream's geometries are summarised in,
//! stated once for the writes that grow them and the reads that take a
//! temporal geo-query's candidates and probe through them.
//!
//! A bucket is one fifteen-minute step of `observedAt` on the grid from the
//! Unix epoch, `[bucket_start, bucket_start + 15 minutes)`. Its row holds the
//! box of every geometry the stream recorded in it, each read by its
//! great-circle reach where it has one, as a stream extent reads it, widened
//! outwards to a grid of 0.01 degree: a moving geometry that stays inside its
//! cell then rewrites no row. A row without `observedAt` belongs to no
//! bucket: clause 4.11 makes such a row match no window on `observedAt`.
//!
//! Each side of a box is widened as `least(min, floor(min / g) * g)` and
//! `greatest(max, ceil(max / g) * g)`: the product of a float quotient can
//! land one unit in the last place inside the coordinate, and the box then
//! still holds it.
//!
//! The row also holds `recorded_through`, the end of the bucket-long step of
//! the write clock holding the latest `recorded_at` among the rows that grew
//! it, which retention compares with the start of the oldest history chunk it
//! keeps. Fifteen minutes divides a day, so every chunk of the history, whose
//! interval is whole days, starts on a step of that grid.

use andromeda_postgresql_seaquery::{
    literal::decimal_literal,
    postgis_envelope::{envelope_of_corners, st_xmax, st_xmin, st_ymax, st_ymin},
    rounding::{ceil, floor},
    time_bin::{date_bin, epoch, minutes_interval},
};
use sea_query::{ExprTrait, Func, SimpleExpr};

/// How long one bucket of `observedAt` lasts, in minutes.
const BUCKET_MINUTES: u32 = 15;

/// The grid a bucket's box is widened outwards to, in degrees.
const GRID_DEGREES: f64 = 0.01;

/// The first instant of the bucket holding `instant`.
#[must_use]
pub fn bucket_start(instant: SimpleExpr) -> SimpleExpr {
    date_bin(minutes_interval(BUCKET_MINUTES), instant, epoch())
}

/// The first instant past the bucket starting at `bucket_start`.
#[must_use]
pub fn bucket_end(bucket_start: SimpleExpr) -> SimpleExpr {
    bucket_start.add(minutes_interval(BUCKET_MINUTES))
}

/// Whether the bucket starting at `bucket_start` ends after `instant`:
/// `bucket_start > instant - 15 minutes`, stated on the bucket's start so an
/// index on it answers the bound.
#[must_use]
pub fn ends_after(bucket_start: SimpleExpr, instant: SimpleExpr) -> SimpleExpr {
    bucket_start.gt(instant.sub(minutes_interval(BUCKET_MINUTES)))
}

/// The `recorded_through` of a bucket whose latest growing row was recorded
/// at `recorded_at`: the end of the bucket-long step of the write clock that
/// holds it.
#[must_use]
pub fn recorded_through(recorded_at: SimpleExpr) -> SimpleExpr {
    bucket_end(bucket_start(recorded_at))
}

/// The box `bounds` spans, widened outwards to the grid.
///
/// Every corner reads `bounds` twice, so a caller passes a column rather than
/// an expression PostgreSQL would compute eight times.
#[must_use]
pub fn widened_box(bounds: SimpleExpr) -> SimpleExpr {
    envelope_of_corners(
        lower_edge(st_xmin(bounds.clone())),
        lower_edge(st_ymin(bounds.clone())),
        upper_edge(st_xmax(bounds.clone())),
        upper_edge(st_ymax(bounds)),
    )
}

/// `least(c, floor(c / g) * g)`: the grid line at or below `coordinate`.
fn lower_edge(coordinate: SimpleExpr) -> SimpleExpr {
    // clone: the coordinate is kept beside the grid line its quotient rounds to.
    let line = floor(coordinate.clone().div(decimal_literal(GRID_DEGREES))).mul(decimal_literal(GRID_DEGREES));
    Func::least([coordinate, line]).into()
}

/// `greatest(c, ceil(c / g) * g)`: the grid line at or above `coordinate`.
fn upper_edge(coordinate: SimpleExpr) -> SimpleExpr {
    // clone: the coordinate is kept beside the grid line its quotient rounds to.
    let line = ceil(coordinate.clone().div(decimal_literal(GRID_DEGREES))).mul(decimal_literal(GRID_DEGREES));
    Func::greatest([coordinate, line]).into()
}

#[cfg(test)]
mod tests {
    use crate::stream_bucket::{BUCKET_MINUTES, GRID_DEGREES, bucket_end, bucket_start, ends_after, recorded_through, widened_box};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use pretty_assertions::assert_eq;
    use proptest::prelude::*;
    use sea_query::{Alias, Expr, Query, SimpleExpr};

    /// 2025-11-30T10:00:00Z in microseconds after the epoch: 1,764,496,800
    /// seconds, a whole number of 900-second buckets.
    const TEN_O_CLOCK: i64 = 1_764_496_800 * 1_000_000;

    /// The bucket length in microseconds, the unit PostgreSQL bins a
    /// `timestamptz` in.
    fn bucket_micros() -> i64 {
        i64::from(BUCKET_MINUTES) * 60 * 1_000_000
    }

    fn column(name: &str) -> SimpleExpr {
        Expr::col((Alias::new("b"), Alias::new(name)))
    }

    /// The bucket start of an instant `micros` after the epoch, as `date_bin`
    /// defines it: the latest point of the grid through the epoch at or
    /// before the instant, before the epoch included.
    fn binned(micros: i64) -> i64 {
        micros - micros.rem_euclid(bucket_micros())
    }

    /// The side of a box `least(c, floor(c / g) * g)` yields, in IEEE doubles
    /// as PostgreSQL's `double precision` computes it.
    fn lower(coordinate: f64) -> f64 {
        coordinate.min((coordinate / GRID_DEGREES).floor() * GRID_DEGREES)
    }

    /// The side of a box `greatest(c, ceil(c / g) * g)` yields.
    fn upper(coordinate: f64) -> f64 {
        coordinate.max((coordinate / GRID_DEGREES).ceil() * GRID_DEGREES)
    }

    #[test]
    fn the_bucket_rules_render_on_the_epoch_grid() {
        let statement = Query::select()
            .expr_as(bucket_start(column("observed_at")), Alias::new("bucket_start"))
            .expr_as(bucket_end(column("bucket_start")), Alias::new("bucket_end"))
            .expr_as(ends_after(column("bucket_start"), Expr::val("2026-11-30T10:00:00Z")), Alias::new("ends_after"))
            .expr_as(recorded_through(column("recorded_at")), Alias::new("recorded_through"))
            .to_owned();
        assert_statement_snapshot!("stream-bucket-the-bucket-rules-render-on-the-epoch-grid", statement);
    }

    #[test]
    fn the_widened_box_reads_each_side_against_the_grid_line_beyond_it() {
        let statement = Query::select().expr(widened_box(column("extent"))).to_owned();
        assert_statement_snapshot!("stream-bucket-the-widened-box-reads-each-side-against-the-grid-line-beyond-it", statement);
    }

    #[test]
    fn the_bucket_of_an_instant_starts_on_the_epoch_grid() {
        let quarter_to = TEN_O_CLOCK - bucket_micros();
        assert_eq!(binned(TEN_O_CLOCK - 1), quarter_to);
        assert_eq!(binned(TEN_O_CLOCK), TEN_O_CLOCK);
        assert_eq!(binned(TEN_O_CLOCK + 1), TEN_O_CLOCK);
        assert_eq!(
            binned(-1),
            -bucket_micros(),
            "an instant before the epoch bins down to the grid point before it"
        );
        for instant in [TEN_O_CLOCK - 1, TEN_O_CLOCK, TEN_O_CLOCK + 1] {
            let start = binned(instant);
            assert!(start <= instant && instant < start + bucket_micros(), "{instant} lies in its bucket");
        }
    }

    /// A bucket meets a window `[opening, closing)` when it ends after the
    /// opening and starts before the closing, so the bucket of every instant
    /// inside the window meets it, and a bucket wholly outside it does not.
    #[test]
    fn the_bucket_of_every_instant_in_a_window_meets_the_window() {
        let opening = TEN_O_CLOCK;
        let closing = opening + 3_600 * 1_000_000;
        let meets = |start: i64| start > opening - bucket_micros() && start < closing;
        for instant in [opening, opening + 1, closing - 1] {
            assert!(meets(binned(instant)), "{instant}");
        }
        assert!(!meets(binned(opening - 1)), "the bucket ending at the opening holds no instant of the window");
        assert!(!meets(binned(closing)), "the bucket starting at the closing holds no instant of the window");
    }

    /// A coordinate within `cells` grid cells of zero either way, often one
    /// on an exact grid line or on the range's edge.
    fn coordinate(cells: i32) -> impl Strategy<Value = f64> {
        let limit = f64::from(cells) * GRID_DEGREES;
        prop_oneof![
            -limit..=limit,
            (-cells..=cells).prop_map(|cell| f64::from(cell) * GRID_DEGREES),
            Just(-limit),
            Just(limit),
        ]
    }

    /// Two coordinates of the range, ordered as a box's sides are.
    fn sides(cells: i32) -> impl Strategy<Value = (f64, f64)> {
        (coordinate(cells), coordinate(cells)).prop_map(|(a, b)| (a.min(b), a.max(b)))
    }

    proptest! {
        /// 18,000 cells of 0.01 degree span 180 degrees of longitude either
        /// way, 9,000 span 90 degrees of latitude.
        #[test]
        fn the_widened_box_contains_the_box_and_reaches_at_most_one_cell_past_it((min_x, max_x) in sides(18_000), (min_y, max_y) in sides(9_000)) {
            for (min, max) in [(min_x, max_x), (min_y, max_y)] {
                prop_assert!(lower(min) <= min, "{min} widens to {}", lower(min));
                prop_assert!(upper(max) >= max, "{max} widens to {}", upper(max));
                prop_assert!(min - lower(min) <= GRID_DEGREES * (1.0 + 1e-9), "{min} widens to {}", lower(min));
                prop_assert!(upper(max) - max <= GRID_DEGREES * (1.0 + 1e-9), "{max} widens to {}", upper(max));
            }
        }
    }
}
