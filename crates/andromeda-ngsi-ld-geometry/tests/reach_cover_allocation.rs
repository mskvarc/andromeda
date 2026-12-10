//! The memory of the reach an area relation has against a line that crosses
//! the globe back and forth, so that the rectangles its cover is fitted into
//! all overlap.
//!
//! The cover keeps each segment once for each rectangle one of its pieces lies
//! in, so what it keeps follows the segments of the line, however many of the
//! rectangles each segment crosses. Each figure is that of the second build of
//! the reach; the first warms every cache. The measurement counts the
//! allocations of the calling thread alone, so the other tests of the binary
//! do not disturb it.

#![expect(
    clippy::expect_used,
    reason = "clippy reaches only `#[test]` functions in a member crate's integration test, and these helpers fail the test by panicking"
)]
use andromeda_ngsi_ld_geometry::{
    geo_rel::GeoRel,
    geometry_type::GeometryType,
    planar::PlanarGeometry,
    query_coordinates::WrittenCoordinates,
    reach_region::ReachRegion,
};
use std::fmt::Write;

/// The positions of the line.
const POSITIONS: u32 = 100_000;

/// A line stepping a tenth of a degree in longitude and in latitude at once,
/// wrapping at the antimeridian and at the poles, so that every stretch of a
/// few thousand positions spans most of the globe.
fn globe_crossing_line() -> PlanarGeometry {
    let mut text = String::from("[");
    for step in 0..POSITIONS {
        if step > 0 {
            text.push(',');
        }
        let longitude = f64::from(step % 3_600) * 0.1 - 180.0;
        let latitude = f64::from(step % 1_800) * 0.1 - 90.0;
        write!(text, "[{longitude:.6},{latitude:.6}]").expect("a String takes any write");
    }
    text.push(']');
    WrittenCoordinates::from_text(&text)
        .expect("the coordinates are JSON")
        .read_as(GeometryType::LineString)
        .expect("the coordinates are a LineString")
        .planar()
}

#[test]
fn the_reach_of_a_line_crossing_the_globe_back_and_forth_keeps_each_segment_once() {
    let reference = globe_crossing_line();
    drop(ReachRegion::of(&GeoRel::Intersects, &reference));
    let mut region = None;
    let measured = allocation_counter::measure(|| region = Some(ReachRegion::of(&GeoRel::Intersects, &reference)));
    let segments = u64::from(POSITIONS - 1) * u64::try_from(size_of::<geo::Line<f64>>()).expect("a segment's size fits");
    let kept = u64::try_from(measured.bytes_current).expect("the reach holds what it allocated");
    println!("{segments} bytes of segments: the reach keeps {kept}, peaking at {}", measured.bytes_max);
    assert!(kept <= 2 * segments, "the reach keeps {kept} bytes for {segments} bytes of segments");
    assert!(
        measured.bytes_max <= 6 * segments,
        "building the reach peaked at {} for {segments} bytes of segments",
        measured.bytes_max
    );
}
