//! What kind of failure a JSON reader met in a document that is no JSON, and
//! the refusal naming it.

use crate::refusal::EntityRefusal;
use sonic_rs::error::Category;
use strum::Display;

/// The kind of failure a JSON reader met, as a refusal names it.
#[derive(Clone, Copy, Debug, Display, PartialEq, Eq)]
pub enum SyntaxCategory {
    /// The text could not be read at all.
    #[strum(serialize = "input")]
    Input,
    /// The text is not JSON.
    #[strum(serialize = "syntax")]
    Syntax,
    /// The JSON is not shaped as the reader expected.
    #[strum(serialize = "data")]
    Data,
    /// The text ended before the JSON did.
    #[strum(serialize = "end-of-input")]
    EndOfInput,
}

impl From<Category> for SyntaxCategory {
    // Hand-written: the category is a foreign enum, and each of its kinds maps
    // to the one this crate names. A value of the wrong type and a missing one
    // are both JSON not shaped as expected. The enum is open to new kinds,
    // which are named as syntax.
    fn from(category: Category) -> SyntaxCategory {
        match category {
            Category::Io => SyntaxCategory::Input,
            Category::Syntax => SyntaxCategory::Syntax,
            Category::TypeUnmatched | Category::NotFound => SyntaxCategory::Data,
            Category::Eof => SyntaxCategory::EndOfInput,
            _other => SyntaxCategory::Syntax,
        }
    }
}

impl EntityRefusal {
    /// The refusal for a JSON text the reader could not read.
    #[must_use]
    pub fn syntax(error: &sonic_rs::Error) -> EntityRefusal {
        EntityRefusal::Syntax {
            category: SyntaxCategory::from(error.classify()),
            line: error.line(),
            column: error.column(),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::syntax_category::SyntaxCategory;

    #[test]
    fn a_truncated_document_is_named_as_ending_early() {
        let error = sonic_rs::from_str::<Vec<u8>>("[1, 2").expect_err("truncated");
        pretty_assertions::assert_eq!(SyntaxCategory::from(error.classify()).to_string(), "end-of-input");
    }
}
