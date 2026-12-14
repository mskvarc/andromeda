//! The scalars a JSON literal holds at its top level, the values a clause 4.9
//! equality compares a scalar operand with.
//!
//! A literal is opaque data no datatype declares (JSON-LD 1.1 expansion
//! algorithm step 13.6), so each scalar is the plain JSON value it is: a
//! number at its exact value, a string, a boolean. A literal that is a scalar
//! holds itself; one that is an array holds each of its elements that is a
//! scalar and nothing nested deeper; `null` and an object hold none. The text
//! is read in place, a string lent where the text holds it.

use crate::{
    JsonLiteral,
    piece::{JsonKind, JsonPiece},
};
use andromeda_ngsi_ld_number::{JsonNumber, JsonNumberError, json_value::json_error_text::JsonErrorText};
use std::{borrow::Cow, str::FromStr};
use thiserror::Error;

/// One scalar a literal holds, its string lent by the literal's text unless
/// the text writes it with an escape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeldScalar<'a> {
    /// A number, at its exact value.
    Number(JsonNumber),
    /// A string, unescaped.
    String(Cow<'a, str>),
    /// A boolean.
    Boolean(bool),
}

/// A literal whose scalars do not read back, which an admitted literal never
/// is.
#[derive(Debug, Error)]
pub enum HeldScalarError {
    /// The literal's text stops being JSON.
    #[error("a JSON literal does not read as JSON: {}", JsonErrorText::new(.0))]
    Json(#[from] sonic_rs::Error),
    /// A number has no exact decimal value.
    #[error("a JSON literal holds a number with no exact decimal value: {0}")]
    Number(#[from] JsonNumberError),
}

impl JsonLiteral {
    /// The scalar the literal is; `None` when it is `null`, an array or an
    /// object.
    ///
    /// # Errors
    ///
    /// Returns [`HeldScalarError`] when the literal's text does not read back,
    /// which an admitted literal's never fails to.
    pub fn scalar(&self) -> Result<Option<HeldScalar<'_>>, HeldScalarError> {
        scalar(self.piece())
    }

    /// The scalars the literal holds: itself when it is a scalar, each
    /// element of the array it is that is a scalar, in order, and none when
    /// it is `null` or an object.
    ///
    /// # Errors
    ///
    /// Returns [`HeldScalarError`] when the literal's text does not read back,
    /// which an admitted literal's never fails to.
    pub fn held_scalars(&self) -> Result<Vec<HeldScalar<'_>>, HeldScalarError> {
        let piece = self.piece();
        match piece.kind() {
            JsonKind::Array => piece.array_elements()?.into_iter().filter_map(|element| scalar(element).transpose()).collect(),
            JsonKind::Null | JsonKind::Boolean | JsonKind::Number | JsonKind::String | JsonKind::Object => Ok(scalar(piece)?.into_iter().collect()),
        }
    }
}

/// The scalar `piece` is, a string lent where its text holds it.
fn scalar(piece: JsonPiece<'_>) -> Result<Option<HeldScalar<'_>>, HeldScalarError> {
    Ok(match piece.kind() {
        JsonKind::Number => Some(HeldScalar::Number(JsonNumber::from_str(piece.text().trim())?)),
        JsonKind::String => Some(HeldScalar::String(piece.string()?)),
        JsonKind::Boolean => piece.as_bool().map(HeldScalar::Boolean),
        JsonKind::Null | JsonKind::Array | JsonKind::Object => None,
    })
}

#[cfg(test)]
mod tests {
    use crate::{JsonLiteral, held_scalars::HeldScalar};
    use andromeda_ngsi_ld_number::JsonNumber;
    use pretty_assertions::assert_eq;
    use std::borrow::Cow;

    fn literal(text: &str) -> JsonLiteral {
        JsonLiteral::admit(text).expect("an admissible literal")
    }

    fn number(text: &str) -> HeldScalar<'static> {
        HeldScalar::Number(text.parse::<JsonNumber>().expect("a number"))
    }

    fn held(text: &str) -> Vec<HeldScalar<'static>> {
        literal(text)
            .held_scalars()
            .expect("the scalars read")
            .into_iter()
            .map(|held| match held {
                HeldScalar::String(text) => HeldScalar::String(Cow::Owned(text.into_owned())),
                HeldScalar::Number(number) => HeldScalar::Number(number),
                HeldScalar::Boolean(flag) => HeldScalar::Boolean(flag),
            })
            .collect()
    }

    #[test]
    fn a_scalar_literal_holds_itself() {
        assert_eq!(held("5"), vec![number("5")]);
        assert_eq!(held(r#""a""#), vec![HeldScalar::String("a".into())]);
        assert_eq!(held("false"), vec![HeldScalar::Boolean(false)]);
    }

    #[test]
    fn null_and_an_object_hold_no_scalar() {
        assert_eq!(held("null"), Vec::new());
        assert_eq!(held(r#"{"a":1}"#), Vec::new());
    }

    /// A nested array, an object and `null` are no scalar of the array.
    #[test]
    fn an_array_holds_each_scalar_element_and_nothing_nested() {
        assert_eq!(
            held(r#"[1,[2],{"a":3},true,"x",null,2.50]"#),
            vec![number("1"), HeldScalar::Boolean(true), HeldScalar::String("x".into()), number("2.5")]
        );
    }

    #[test]
    fn the_scalar_of_an_array_is_none() {
        assert_eq!(literal("[1]").scalar().expect("the literal reads"), None);
        assert_eq!(literal("7").scalar().expect("the literal reads"), Some(number("7")));
    }

    /// A string the text writes without an escape is lent by the text; one
    /// written with an escape is unescaped.
    #[test]
    fn a_string_is_lent_unless_written_with_an_escape() {
        let plain = literal(r#"["café"]"#);
        let scalars = plain.held_scalars().expect("the scalars read");
        assert!(matches!(scalars.as_slice(), [HeldScalar::String(Cow::Borrowed("café"))]), "{scalars:?}");
        let quoted = literal(&format!(r#""a{}"b""#, '\\'));
        assert_eq!(quoted.scalar().expect("the literal reads"), Some(HeldScalar::String("a\"b".into())));
    }
}
