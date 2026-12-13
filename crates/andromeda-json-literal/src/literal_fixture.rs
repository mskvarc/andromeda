//! A JSON literal of a chosen number of values, for the tests that count what
//! admitting, transcribing and reading one costs, and the documents a test
//! reads a value from through serde's buffer.
//!
//! The text nests four levels deep (an object of arrays of objects of arrays)
//! and holds numbers, integral and fractional, and strings in turn; every
//! fourth string is written with escapes (a quotation mark, a reverse solidus,
//! a tab and a `\u` escape), the spellings IETF RFC 8259 section 7 allows.

use std::fmt::{Error as FormatError, Write};

/// The values each innermost array holds.
const VALUES_PER_ARRAY: usize = 10;

/// The innermost arrays under each member of the outer object.
const ARRAYS_PER_MEMBER: usize = 10;

/// The JSON text nesting four levels deep that holds `values` values,
/// `values` a multiple of 100.
///
/// # Errors
///
/// Returns the formatter's failure, which writing into a `String` never
/// gives.
pub fn nested_json(values: usize) -> Result<String, FormatError> {
    let mut text = String::with_capacity(values * 24);
    text.push('{');
    let per_member = VALUES_PER_ARRAY * ARRAYS_PER_MEMBER;
    for member in 0..values / per_member {
        if member > 0 {
            text.push(',');
        }
        write!(text, r#""group{member}":["#)?;
        for array in 0..ARRAYS_PER_MEMBER {
            if array > 0 {
                text.push(',');
            }
            text.push_str(r#"{"readings":["#);
            for slot in 0..VALUES_PER_ARRAY {
                if slot > 0 {
                    text.push(',');
                }
                let value = member * per_member + array * VALUES_PER_ARRAY + slot;
                match value % 4 {
                    0 => write!(text, "{value}")?,
                    1 => write!(text, "{value}.25")?,
                    2 => write!(text, r#""reading {value}""#)?,
                    _ => write!(text, r#""say \"{value}\"\\\tcaf\u00e9""#)?,
                }
            }
            text.push_str("]}");
        }
        text.push(']');
    }
    text.push('}');
    Ok(text)
}

/// A value under the member `json` of an object.
#[derive(serde::Deserialize)]
pub struct JsonMember<T> {
    /// The value.
    pub json: T,
}

/// A value under the member `json` of an object whose members a flattened
/// struct reads, so serde's buffer, not the JSON reader, hands the value over
/// value by value.
#[derive(serde::Deserialize)]
pub struct Flattened<T> {
    /// The flattened members.
    #[serde(flatten)]
    pub inner: JsonMember<T>,
}
