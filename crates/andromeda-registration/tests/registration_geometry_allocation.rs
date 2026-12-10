//! The peak memory of reading a registration body whose `location`,
//! `observationSpace` or `operationSpace` holds more positions than the
//! position limit the body is read within (clause 6.3.2).
//!
//! Read within the limit, the geometry is recorded no further than it, so the
//! peak of reading a body four times as far past the limit is the peak of
//! reading one just past it. Read without the limit, the same body records
//! every position and builds the geometry, which is what the limit keeps the
//! peak from following. A geometry within the limit costs within a quarter of
//! what it costs read without one.
//!
//! Each peak is that of the second read of a body; the first warms every
//! cache. The measurement counts the allocations of the calling thread alone,
//! so the other tests of the binary do not disturb it.

#![expect(
    clippy::expect_used,
    reason = "clippy reaches only `#[test]` functions in a member crate's integration test, and these helpers fail the test by panicking"
)]
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_model::request_body::{DecodeBounds, RequestBody, read_within_bounds};
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use andromeda_ngsi_ld_representation::compact_node::context_reading::ContextReading;
use andromeda_registration::registration_body::RegistrationBody;
use std::{fmt::Write, num::NonZeroUsize};

/// The positions the bodies are read within.
const LIMIT: usize = 20_000;

/// The decode bounds of the bodies: [`LIMIT`] positions, and values enough
/// for every body.
const fn bounds() -> DecodeBounds {
    DecodeBounds::new(
        GeometryPositionLimit::new(NonZeroUsize::new(LIMIT).expect("a positive limit")),
        JsonValueLimit::new(NonZeroUsize::new(10_000_000).expect("a positive limit")),
    )
}

/// A registration body whose `member` is a `LineString` of `positions`
/// positions.
fn body(member: &str, positions: usize) -> String {
    let mut text = format!(
        r#"{{"type":"ContextSourceRegistration","endpoint":"https://source.example.org","information":[{{"entities":[{{"type":"https://example.org/Vehicle"}}]}}],"{member}":{{"type":"LineString","coordinates":["#
    );
    for index in 0..positions {
        if index > 0 {
            text.push(',');
        }
        let longitude = f64::from(u32::try_from(index % 3_600).expect("a small index")) * 0.1 - 180.0;
        let latitude = f64::from(u32::try_from(index % 1_800).expect("a small index")) * 0.1 - 90.0;
        write!(text, "[{longitude:.4},{latitude:.4}]").expect("a String takes any write");
    }
    text.push_str("]}}");
    text
}

/// The most bytes the calling thread held at once on the second of two
/// reads by `read`.
fn peak(read: impl Fn()) -> u64 {
    read();
    allocation_counter::measure(read).bytes_max
}

/// The peak of reading `text` within [`bounds`].
fn bounded_peak(text: &str) -> u64 {
    peak(|| drop(read_within_bounds::<RegistrationBody>(text.as_bytes(), ContextReading::keyword_spellings(), bounds()).expect("the body reads")))
}

/// The peak of reading `text` without bounds.
fn whole_peak(text: &str) -> u64 {
    peak(|| drop(RegistrationBody::from_request_text(text.as_bytes(), ContextReading::keyword_spellings()).expect("the body reads")))
}

#[test]
fn a_registration_geometry_past_the_limit_peaks_no_higher_however_far_past_it() {
    for member in ["location", "observationSpace", "operationSpace"] {
        let near = bounded_peak(&body(member, 2 * LIMIT));
        let far_text = body(member, 8 * LIMIT);
        let far = bounded_peak(&far_text);
        let far_whole = whole_peak(&far_text);
        println!("{member} past the limit: {near} bytes at twice it, {far} at eight times it, {far_whole} read whole");
        assert!(far <= near + near / 10 + 1_024, "{member}: the peak followed the geometry: {near} then {far}");
        assert!(
            far_whole >= 4 * far,
            "{member}: reading whole peaked at {far_whole} against {far} within the limit"
        );

        let at_text = body(member, LIMIT);
        let at = bounded_peak(&at_text);
        let at_whole = whole_peak(&at_text);
        println!("{member} at the limit: {at} bytes within it, {at_whole} read whole");
        assert!(
            at <= at_whole + at_whole / 4,
            "{member}: at the limit the bounded read peaked at {at} against {at_whole}"
        );
    }
}
