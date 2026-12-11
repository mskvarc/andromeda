//! JSON text read into a `sonic_rs::Value` that keeps the spelling of every number.
//!
//! A plain `sonic_rs::from_str::<Value>` reads `1.50` as the float 1.5 and `1E2` as 100.0, so a test whose subject is
//! the spelling of a number reads its expectation here, and the matchers that compare nodes compare the text.

use serde::Deserialize;
use sonic_rs::{Deserializer, Error, Object, Value};

/// The JSON `text` holds, with each number kept as written.
///
/// # Errors
///
/// Returns the reader's error when `text` is not exactly one JSON value.
pub fn written_value(text: &[u8]) -> Result<Value, Error> {
    let mut reader = Deserializer::from_slice(text).use_rawnumber();
    let value = Value::deserialize(&mut reader)?;
    reader.end()?;
    Ok(value)
}

/// The object holding `members`, each value kept as it is, so a number read by [`written_value`] keeps its spelling.
///
/// Building a value with `sonic_rs::json!` writes every interpolated value out and reads it back as a plain value,
/// which turns a spelling into the number it stands for.
#[must_use]
pub fn object_of<'a>(members: impl IntoIterator<Item = (&'a str, Value)>) -> Value {
    let mut object = Object::new();
    for (name, member) in members {
        object.insert(name, member);
    }
    Value::from(object)
}

#[cfg(test)]
mod tests {
    use crate::written_value::{object_of, written_value};
    use googletest::prelude::*;
    use sonic_rs::JsonValueTrait;

    #[gtest]
    fn a_number_keeps_the_spelling_it_was_written_in() -> Result<()> {
        let value = written_value(br#"{"a":1.50,"b":1E2,"c":-0,"d":18446744073709551616}"#)?;
        let spellings: Vec<String> = ["a", "b", "c", "d"]
            .iter()
            .filter_map(|name| value.get(name).and_then(JsonValueTrait::as_raw_number).map(|number| number.as_str().to_owned()))
            .collect();
        verify_that!(spellings, elements_are![eq("1.50"), eq("1E2"), eq("-0"), eq("18446744073709551616")])
    }

    #[gtest]
    fn an_object_of_members_keeps_the_spelling_of_a_member() -> Result<()> {
        let object = object_of([("@value", written_value(b"1.50")?), ("type", sonic_rs::Value::from("@json"))]);
        let spelling = object
            .get("@value")
            .and_then(JsonValueTrait::as_raw_number)
            .map(|number| number.as_str().to_owned());
        verify_that!(spelling, some(eq("1.50")))?;
        verify_that!(object.get("type").and_then(|member| member.as_str()), some(eq("@json")))
    }

    #[gtest]
    fn text_that_is_not_one_value_is_refused() -> Result<()> {
        verify_that!(written_value(b"1 2"), err(anything()))?;
        verify_that!(written_value(b"{"), err(anything()))
    }
}
