//! The peak memory of reading a request body whose reference geometry, the
//! `coordinates` of a `geoQ` or of an `ordering`, holds more positions than
//! the position limit the body is read within (clause 6.3.2).
//!
//! Read within the limit, the coordinates are recorded no further than it, as
//! JSON, and a string encoding them is counted from its text and not kept, so
//! the peak of reading a body four times as far past the limit is the peak of
//! reading one just past it. Read without the limit, the same body records
//! every position, which is what the limit keeps the peak from following. A
//! reference geometry within the limit costs within a quarter of what it costs
//! read without one.
//!
//! Each peak is that of the second read of a body; the first warms every
//! cache. The measurement counts the allocations of the calling thread alone,
//! so the other tests of the binary do not disturb it.

#![expect(
    clippy::expect_used,
    reason = "clippy reaches only `#[test]` functions in a member crate's integration test, and these helpers fail the test by panicking"
)]
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_model::{
    query::body::Query,
    request_body::{DecodeBounds, RequestBody, read_within_bounds},
    subscription_request::SubscriptionRequest,
};
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use andromeda_ngsi_ld_representation::compact_node::context_reading::ContextReading;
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

/// The coordinates of a `LineString` of `positions` positions, as JSON text.
fn line(positions: usize) -> String {
    let mut text = String::with_capacity(positions * 24);
    text.push('[');
    for index in 0..positions {
        if index > 0 {
            text.push(',');
        }
        let longitude = f64::from(u32::try_from(index % 3_600).expect("a small index")) * 0.1 - 180.0;
        let latitude = f64::from(u32::try_from(index % 1_800).expect("a small index")) * 0.1 - 90.0;
        write!(text, "[{longitude:.4},{latitude:.4}]").expect("a String takes any write");
    }
    text.push(']');
    text
}

/// A request body whose reference geometry holds `positions` positions.
type Body = fn(usize) -> String;

/// A Query whose `geoQ` coordinates are JSON.
fn geo_q_query(positions: usize) -> String {
    format!(
        r#"{{"type":"Query","geoQ":{{"georel":"intersects","geometry":"LineString","coordinates":{}}}}}"#,
        line(positions)
    )
}

/// A Query whose `geoQ` coordinates are encoded as a string (Table 5.2.13-1).
fn encoded_geo_q_query(positions: usize) -> String {
    let encoded = sonic_rs::to_string(&line(positions)).expect("a string encodes");
    format!(r#"{{"type":"Query","geoQ":{{"georel":"intersects","geometry":"LineString","coordinates":{encoded}}}}}"#)
}

/// A Query ordered by its distance from a reference geometry.
fn ordering_query(positions: usize) -> String {
    format!(
        r#"{{"type":"Query","ordering":{{"orderBy":["location;dist-asc"],"geometry":"LineString","coordinates":{}}}}}"#,
        line(positions)
    )
}

/// A Subscription whose `geoQ` coordinates are JSON.
fn geo_q_subscription(positions: usize) -> String {
    format!(
        r#"{{"type":"Subscription","entities":[{{"type":"Vehicle"}}],"geoQ":{{"georel":"intersects","geometry":"LineString","coordinates":{}}},"notification":{{"endpoint":{{"uri":"https://example.org/notify"}}}}}}"#,
        line(positions)
    )
}

/// The most bytes the calling thread held at once on the second of two
/// reads by `read`.
fn peak(read: impl Fn()) -> u64 {
    read();
    allocation_counter::measure(read).bytes_max
}

/// The peak of reading `text` as a `T` within [`bounds`].
fn bounded_peak<T: RequestBody>(text: &str) -> u64 {
    peak(|| drop(read_within_bounds::<T>(text.as_bytes(), ContextReading::keyword_spellings(), bounds()).expect("the body reads")))
}

/// The peak of reading `text` as a `T` without bounds.
fn whole_peak<T: RequestBody>(text: &str) -> u64 {
    peak(|| drop(T::from_request_text(text.as_bytes(), ContextReading::keyword_spellings()).expect("the body reads")))
}

/// Assert that reading `body` as a `T` past the limit peaks no higher four
/// times as far past it, far below the peak of reading it whole, and that a
/// reference geometry at the limit peaks within a quarter of reading it whole.
fn assert_flat_past_the_limit<T: RequestBody>(body: Body) {
    let near = bounded_peak::<T>(&body(2 * LIMIT));
    let far_text = body(8 * LIMIT);
    let far = bounded_peak::<T>(&far_text);
    let far_whole = whole_peak::<T>(&far_text);
    println!("past the limit: {near} bytes at twice it, {far} at eight times it, {far_whole} read whole");
    assert!(far <= near + near / 10 + 1_024, "the peak followed the geometry: {near} then {far}");
    assert!(far_whole >= 4 * far, "reading whole peaked at {far_whole} against {far} within the limit");

    let at_text = body(LIMIT);
    let at = bounded_peak::<T>(&at_text);
    let at_whole = whole_peak::<T>(&at_text);
    println!("at the limit: {at} bytes within it, {at_whole} read whole");
    assert!(at <= at_whole + at_whole / 4, "at the limit the bounded read peaked at {at} against {at_whole}");
}

#[test]
fn a_query_geo_q_past_the_limit_peaks_no_higher_however_far_past_it() {
    assert_flat_past_the_limit::<Query>(geo_q_query);
}

#[test]
fn a_query_geo_q_encoded_as_a_string_past_the_limit_peaks_no_higher_however_far_past_it() {
    assert_flat_past_the_limit::<Query>(encoded_geo_q_query);
}

#[test]
fn a_query_ordering_reference_past_the_limit_peaks_no_higher_however_far_past_it() {
    assert_flat_past_the_limit::<Query>(ordering_query);
}

#[test]
fn a_subscription_geo_q_past_the_limit_peaks_no_higher_however_far_past_it() {
    assert_flat_past_the_limit::<SubscriptionRequest>(geo_q_subscription);
}
