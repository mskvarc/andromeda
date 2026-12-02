//! The buckets of `observedAt` a stream's geometries are summarised in,
//! stated once for the writes that grow them and the reads that take a
//! temporal geo-query's candidates and probe through them.
//!
//! A bucket is one fifteen-minute step of `observedAt` on the grid from the
//! Unix epoch, `[bucket_start, bucket_start + 15 minutes)`. Its row holds the
//! box of every geometry the stream recorded in it, each read by its
//! great-circle reach where it has one, as a stream extent reads it. While
//! those geometries share one box the bucket keeps that box exactly, so the
//! bucket of a static geometry meets only a box that reaches the geometry,
//! not every box that reaches its grid cell. Geometries with different boxes
//! grow the bucket by their box widened outwards to a grid of 0.01 degree,
//! and the sides the bucket already holds stay as they are: a moving geometry
//! that stays inside the cells it has crossed then rewrites no row. A row
//! without `observedAt` belongs to no bucket: clause 4.11 makes such a row
//! match no window on `observedAt`.
//!
//! Each side of a box is widened as `least(min, floor(min / g) * g)` and
//! `greatest(max, ceil(max / g) * g)`: the product of a float quotient can
//! land one unit in the last place inside the coordinate, and the box then
//! still holds it. A side is widened once. A grid line divided by the grid
//! can land just below its whole number of cells, so widening a widened side
//! again can move it a cell outwards.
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
use sea_query::{Expr, ExprTrait, Func, SimpleExpr};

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

/// Whether the geometries `geometry` yields over a group of rows share one
/// box: the least and the greatest of each side agree across the rows.
#[must_use]
pub fn one_box_of_rows(geometry: &SimpleExpr) -> SimpleExpr {
    let agrees = |side: fn(SimpleExpr) -> SimpleExpr| SimpleExpr::from(Func::min(side(geometry.clone()))).eq(Func::max(side(geometry.clone())));
    agrees(st_xmin).and(agrees(st_ymin)).and(agrees(st_xmax)).and(agrees(st_ymax))
}

/// The box a bucket takes from `bounds`, the box of its geometries: `bounds`
/// itself where `exact` holds, else `bounds` widened outwards to the grid.
///
/// Both arms read `bounds`, the widened one eight times, so a caller passes a
/// column rather than an expression PostgreSQL would compute each time.
#[must_use]
pub fn bucket_box(exact: SimpleExpr, bounds: SimpleExpr) -> SimpleExpr {
    // clone: one arm keeps the box as it is and the other widens it.
    Expr::case(exact, bounds.clone()).finally(widened_box(bounds)).into()
}

/// The box `bounds` spans, widened outwards to the grid.
///
/// Every corner reads `bounds` twice, so a caller passes a column rather than
/// an expression PostgreSQL would compute eight times.
fn widened_box(bounds: SimpleExpr) -> SimpleExpr {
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
    use crate::stream_bucket::{
        BUCKET_MINUTES,
        GRID_DEGREES,
        bucket_box,
        bucket_end,
        bucket_start,
        ends_after,
        one_box_of_rows,
        recorded_through,
        widened_box,
    };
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
    fn a_bucket_keeps_the_exact_box_while_its_geometries_share_one() {
        let statement = Query::select()
            .expr_as(one_box_of_rows(&column("geometry")), Alias::new("one_box"))
            .expr_as(bucket_box(column("one_box"), column("extent")), Alias::new("extent"))
            .to_owned();
        assert_statement_snapshot!("stream-bucket-a-bucket-keeps-the-exact-box-while-its-geometries-share-one", statement);
    }

    /// Whether the box `[min, max]` on each axis holds the point `(x, y)`.
    fn holds(min: (f64, f64), max: (f64, f64), (x, y): (f64, f64)) -> bool {
        min.0 <= x && x <= max.0 && min.1 <= y && y <= max.1
    }

    /// A Sensor's exact box holds only its own place, so a move to another
    /// place in the same cell grows its bucket; once widened, the bucket
    /// holds every place of the cell, so a later move inside it writes
    /// nothing.
    #[test]
    fn a_widened_bucket_holds_a_move_within_its_cell() {
        let first = (14.4003, 46.0007);
        let second = (14.4011, 46.0019);
        let later = (14.4092, 46.0088);
        assert!(!holds(first, first, second), "an exact box takes no other place");
        let min = (lower(first.0.min(second.0)), lower(first.1.min(second.1)));
        let max = (upper(first.0.max(second.0)), upper(first.1.max(second.1)));
        assert!(holds(min, max, later), "[{min:?}, {max:?}] holds {later:?}");
        assert!(!holds(min, max, (14.4103, 46.0088)), "the widened box ends on the cell's line");
    }

    /// The float4 interval a geometry's cached box rounds `coordinate`
    /// outwards to.
    fn float4_interval(coordinate: f64) -> (f64, f64) {
        let nearest: f32 = coordinate.to_string().parse().expect("a float4");
        let below = if f64::from(nearest) <= coordinate { nearest } else { nearest.next_down() };
        let above = if f64::from(nearest) >= coordinate { nearest } else { nearest.next_up() };
        (f64::from(below), f64::from(above))
    }

    /// One float4 step at longitude 17 is 1.9e-6 degree, so two positions
    /// 1.7e-6 degree apart there share one cached box, and `~` finds the
    /// exact box of the first holding the second. Read by its sides in
    /// double precision it does not, and the bucket grows by the second.
    #[test]
    fn an_exact_box_holds_a_position_by_its_sides_in_double_precision() {
        let first = (17.000_000_1, 48.1);
        let second = (17.000_001_8, 48.1);
        assert_eq!(float4_interval(first.0), float4_interval(second.0));
        assert!(!holds(first, first, second), "the exact box of the first position holds only it");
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
