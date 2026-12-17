//! Free-form text a resource member requires to be a non-empty string.

use derive_more::{AsRef, Display, Into};
use serde::{Deserialize, Serialize};
use std::str::FromStr;
use thiserror::Error;

/// A human-readable string that clause 5.2.9 restricts to "Non-empty string".
///
/// `registrationName` and `description` carry no structure beyond that
/// restriction, so the type guards exactly it: the text is free-form, but an
/// empty value is a request the broker must reject rather than store.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Display, AsRef, Into, Serialize, Deserialize)]
#[display("{_0}")]
#[as_ref(str)]
#[into(String)]
#[serde(try_from = "String", into = "String")]
pub struct NonEmptyText(String);

/// Why a string cannot be a [`NonEmptyText`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NonEmptyTextError {
    /// The string was empty.
    #[error("text must be a non-empty string")]
    Empty,
}

impl NonEmptyText {
    /// Validate that `text` is non-empty.
    ///
    /// # Errors
    ///
    /// Returns [`NonEmptyTextError::Empty`] for an empty string.
    pub fn new(text: impl Into<String>) -> Result<NonEmptyText, NonEmptyTextError> {
        let text = text.into();
        if text.is_empty() {
            return Err(NonEmptyTextError::Empty);
        }
        Ok(NonEmptyText(text))
    }

    /// The text as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for NonEmptyText {
    type Error = NonEmptyTextError;

    fn try_from(value: String) -> Result<NonEmptyText, NonEmptyTextError> {
        NonEmptyText::new(value)
    }
}

impl FromStr for NonEmptyText {
    type Err = NonEmptyTextError;

    fn from_str(value: &str) -> Result<NonEmptyText, NonEmptyTextError> {
        NonEmptyText::new(value)
    }
}

#[cfg(test)]
mod tests {
    use crate::non_empty_text::{NonEmptyText, NonEmptyTextError};
    use sonic_rs::error::Category;

    /// Table 5.2.9-1 says "Non-empty string" and nothing of whitespace, so a
    /// text of one space is held.
    #[test]
    fn a_non_empty_string_is_accepted_as_written() {
        for row in ["vehicle telemetry", " "] {
            pretty_assertions::assert_eq!(NonEmptyText::new(row).map(|text| text.as_str().to_owned()), Ok(row.to_owned()), "{row:?}");
        }
    }

    #[test]
    fn an_empty_string_is_refused_by_every_entry_point() {
        pretty_assertions::assert_eq!(NonEmptyText::new(""), Err(NonEmptyTextError::Empty));
        pretty_assertions::assert_eq!("".parse::<NonEmptyText>(), Err(NonEmptyTextError::Empty));
        pretty_assertions::assert_eq!(NonEmptyText::try_from(String::new()), Err(NonEmptyTextError::Empty));
    }

    #[test]
    fn an_empty_json_string_is_refused_and_a_non_empty_one_kept_verbatim() {
        let parsed: NonEmptyText = sonic_rs::from_str("\"a name\"").expect("non-empty parses");
        pretty_assertions::assert_eq!(sonic_rs::to_string(&parsed).expect("serialises"), "\"a name\"");
        let refused = sonic_rs::from_str::<NonEmptyText>("\"\"").expect_err("an empty text");
        pretty_assertions::assert_eq!(refused.classify(), Category::TypeUnmatched);
    }
}
