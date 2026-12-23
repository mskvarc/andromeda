//! The Scope history of a Room driven from one Scope into another, read hourly as [`SPEEDS`] has it, and the groups its
//! average speed falls in by the Scope in force (clause 4.18).
//!
//! [`SPEEDS`]: crate::zoned_rooms::SPEEDS

/// The Scope of the Room: `/a` from 08:00 and `/b` from 10:00.
pub const SCOPES: &str = r#""scope": [
    {"type": "Property", "value": "/a", "observedAt": "2026-11-06T08:00:00Z"},
    {"type": "Property", "value": "/b", "observedAt": "2026-11-06T10:00:00Z"}]"#;

/// The average speed under each Scope of [`SCOPES`], and before the Room was in any.
pub const BY_SCOPE: [(&str, f64); 3] = [("@none", 10.0), ("/a", 20.0), ("/b", 30.0)];
