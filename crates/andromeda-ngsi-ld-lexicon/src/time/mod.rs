//! Every conversion between text and an NGSI-LD time value, and the resolution the broker holds one at.
//!
//! ETSI GS CIM 009 v1.9.1 clause 4.6.3 defines three time value data types,
//! `DateTime`, `Date` and `Time`, and pins the string form of each completely:
//! every component present, the literal `Z` and no other zone expression, a
//! fraction of at most six digits, a comma accepted for the decimal point in
//! requests. The broker holds every one of them to those rules wherever it
//! reads one, a request body, a query parameter, a header, a stored document,
//! a peer's answer, and serves each in one spelling. Everything that turns
//! text into a time value, a time value into text, or a finer instant into a
//! microsecond one lives here, so no two paths can apply different rules.
//!
//! * [`lexical`] reads the three forms character by character, and
//!   [`lexical_pattern`] spells each as a regular expression for a store that
//!   cannot run it;
//! * [`date_time`], [`date`] and [`time_of_day`] build the value types on it;
//! * [`value`] names the three forms and holds a parsed value;
//! * [`rendering`] spells a held value back;
//! * [`spelled_date_time`] holds a `DateTime` a signature covers with the
//!   width it was written at, the one value served as written;
//! * [`resolution`] brings a broker-produced value to the microsecond;
//! * [`instant_serde`] and [`calendar_serde`] carry the rules into serde models;
//! * [`system_instant`] is an instant the broker stamps from its clock.

pub mod calendar_serde;
pub mod date;
pub mod date_time;
pub mod instant_serde;
pub mod instant_spelling;
pub mod lexical;
pub mod lexical_pattern;
pub mod rendering;
pub mod resolution;
pub mod spelled_date_time;
pub mod system_instant;
pub mod time_of_day;
pub mod value;
