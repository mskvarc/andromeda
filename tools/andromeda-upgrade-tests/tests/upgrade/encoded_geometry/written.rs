//! The `GeoProperty` values the rehearsals write as JSON strings (clause
//! 4.7.2), as a client wrote them, and the members a write keeps of them.

use sonic_rs::{Value, json};

/// The attribute the strings are written under.
pub(crate) const FOOTPRINT: &str = "https://example.org/footprint";

/// The attribute a string sub-attribute is written under.
pub(crate) const OUTLINE: &str = "https://example.org/outline";

/// A Polygon written with a valid `bbox`, a string `id` and the foreign member
/// `title`.
pub(crate) const MEMBERED_POLYGON: &str = r#"{"type":"Polygon","coordinates":[[[13.3,52.4],[13.5,52.4],[13.5,52.6],[13.3,52.6],[13.3,52.4]]],"bbox":[13.3,52.4,13.5,52.6],"title":"gate","id":"urn:ngsi-ld:Geometry:1"}"#;

/// The positions of [`MEMBERED_POLYGON`] written alone.
pub(crate) const POLYGON: &str = r#"{"type":"Polygon","coordinates":[[[13.3,52.4],[13.5,52.4],[13.5,52.6],[13.3,52.6],[13.3,52.4]]]}"#;

/// The `bbox` of [`MEMBERED_POLYGON`].
pub(crate) const POLYGON_BBOX: [f64; 4] = [13.3, 52.4, 13.5, 52.6];

/// The `id` of [`MEMBERED_POLYGON`].
pub(crate) const POLYGON_ID: &str = "urn:ngsi-ld:Geometry:1";

/// A Point written with a `bbox`, a string `id` and the foreign member
/// `title`.
pub(crate) const MEMBERED_POINT: &str = r#"{"type":"Point","coordinates":[1.5,2.5],"bbox":[1.5,2.5,1.5,2.5],"title":"post","id":"urn:ngsi-ld:Geometry:2"}"#;

/// The positions of [`MEMBERED_POINT`] written alone.
pub(crate) const POINT: &str = r#"{"type":"Point","coordinates":[1.5,2.5]}"#;

/// [`POINT`] as `ST_GeomFromText` reads it.
pub(crate) const POINT_WKT: &str = "POINT(1.5 2.5)";

/// The members a write keeps of [`MEMBERED_POLYGON`], as the stored document
/// holds them.
pub(crate) fn polygon_members() -> Value {
    json!({
        "@id": POLYGON_ID,
        "https://purl.org/geojson/vocab#bbox": [{"@list": [{"@value": 13.3}, {"@value": 52.4}, {"@value": 13.5}, {"@value": 52.6}]}]
    })
}

/// The members a write keeps of [`MEMBERED_POINT`], as the stored document
/// holds them.
pub(crate) fn point_members() -> Value {
    json!({
        "@id": "urn:ngsi-ld:Geometry:2",
        "https://purl.org/geojson/vocab#bbox": [{"@list": [{"@value": 1.5}, {"@value": 2.5}, {"@value": 1.5}, {"@value": 2.5}]}]
    })
}

/// `text` with every `#` written as a backslash, so a JSON escape the server's
/// JSON functions refuse is spelled in a test without its source holding the
/// escape.
pub(crate) fn escaped(text: &str) -> String {
    text.replace('#', "\\")
}

/// A `LineString` whose foreign member `note` takes its text past the bound of
/// `value_string`, so a release held it in `value_long_text`, and holds an
/// escape of a NUL character and of an unpaired low surrogate.
pub(crate) fn long_line() -> String {
    escaped(&format!(
        r#"{{"type":"LineString","coordinates":[[1,2],[3,4]],"note":"{}#u0000#udfff"}}"#,
        "x".repeat(3000)
    ))
}

/// The positions of [`long_line`] written alone.
pub(crate) const LINE: &str = r#"{"type":"LineString","coordinates":[[1,2],[3,4]]}"#;
